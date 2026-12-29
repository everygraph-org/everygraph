// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The identifier dictionary of a graph: one [`Set`], or one for each type of its nodes
//! (`docs/spec/eg-ids.md`).

use std::borrow::Cow;
use std::fmt;
use std::io::Write;

use everygraph_core::le::{u32_at, u64_at};
use everygraph_core::{ByteSource, MemoryAccountant, NodeId, ReadError, Rounding, usize_of, widen};

use super::build::Working;
use super::kind::{IdColumnType, Key, KeyKind, OwnedKey};
use super::scratch::{Reservation, Scratch, read_range};
use super::set::{Set, longest};
use super::{DictionaryError, check_node_count};

/// The section that says which sets a dictionary of several has.
pub const SETS: &str = "ids.sets";

const MAGIC: &[u8; 8] = b"EGIDSETS";
const VERSION: u32 = 1;
const HEADER_BYTES: usize = 16;
/// A set in [`SETS`]: its first id, its number of ids, and its name after this length, with
/// zeros to the end.
const ROW_BYTES: usize = 8 + 8 + 8 + MAX_NAME;
/// The most bytes of the name of a type of node.
pub const MAX_NAME: usize = 64;
/// What the sets of an open dictionary are held as.
const HELD: &str = "identifier sets";

/// Whether `name` can name a type of node: letters, digits, `_` and `-` alone, so that it is a
/// word of a command line, and `type:identifier` has one meaning.
#[must_use]
pub fn is_type_name(name: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    (1..=MAX_NAME).contains(&name.len()) && name.bytes().all(allowed)
}

/// Whether `names` can name the types of two ends of the edges: each is a name
/// ([`is_type_name`]), and they are not one.
#[must_use]
pub fn are_types(names: &[impl AsRef<str>; 2]) -> bool {
    let [source, target] = names.each_ref().map(AsRef::as_ref);
    is_type_name(source) && is_type_name(target) && source != target
}

/// The identifiers of the nodes of one type, and which nodes these are.
#[derive(Debug)]
pub struct Named<'a, S> {
    /// The name of the type; empty where the graph has no types.
    name: String,
    /// The node of the set's first identifier. The others follow it.
    first: u32,
    set: Set<'a, S>,
}

impl<'a, S: ByteSource> Named<'a, S> {
    /// The name of the type; `None` where the graph has no types.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        Some(&*self.name).filter(|name| !name.is_empty())
    }

    /// The identifiers, whose ids are from 0.
    #[must_use]
    pub const fn set(&self) -> &Set<'a, S> {
        &self.set
    }

    /// The node of `key`, or `None` if none of this type has it.
    ///
    /// # Errors
    ///
    /// As [`Set::lookup`].
    pub fn lookup(&self, key: Key<'_>) -> Result<Option<NodeId>, DictionaryError> {
        Ok(self.set.lookup(key)?.map(|id| self.node(id)))
    }

    /// The node of `key`, which must be an identifier of this type.
    ///
    /// # Errors
    ///
    /// As [`Set::id_of_member`].
    #[inline]
    pub(crate) fn node_of_member(&self, key: Key<'_>) -> Result<Option<u32>, DictionaryError> {
        let id = self.set.id_of_member(key)?;
        Ok(id.map(|id| self.first + id.get()))
    }

    fn node(&self, id: NodeId) -> NodeId {
        NodeId::new(self.first + id.get())
    }
}

/// The nodes that an identifier names ([`Dictionary::find`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// None.
    Unknown,
    /// This one.
    Node(NodeId),
    /// One of each of these types, by their names.
    Several(Vec<String>),
}

/// A type of node of a graph file ([`Dictionary::types_of`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeType {
    /// Its name; `None` for the nodes of a graph without types.
    pub name: Option<String>,
    /// Its number of nodes.
    pub nodes: u32,
    /// What its identifiers are.
    pub kind: KeyKind,
}

/// The identifiers of the nodes of a graph, in both directions: one set, or one for each type of
/// node, whose nodes follow each other.
pub struct Dictionary<'a, S> {
    sets: Vec<Named<'a, S>>,
    /// The section that names the sets, where they have names.
    index: Option<S>,
    held: Option<Reservation<'a>>,
}

impl<S> fmt::Debug for Dictionary<'_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sets = self.sets.iter().map(|set| (&set.name, &set.set));
        f.debug_map().entries(sets).finish()
    }
}

/// The name of the section `name` of set `at` of several: `ids.1.keys` for `ids.keys`.
fn section_of(at: usize, name: &str) -> String {
    let part = name.strip_prefix("ids.").unwrap_or(name);
    format!("ids.{at}.{part}")
}

/// The section [`SETS`] of sets with these names and numbers of ids.
///
/// # Errors
///
/// [`DictionaryError::TooManyNodes`] when they have 2^32 ids or more together.
///
/// # Panics
///
/// A name is none ([`is_type_name`]).
pub(crate) fn index_of(sets: &[(&str, u32)]) -> Result<Vec<u8>, DictionaryError> {
    let count = u32::try_from(sets.len()).expect("few sets");
    let mut bytes = Vec::with_capacity(HEADER_BYTES + sets.len() * ROW_BYTES);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    let mut first = 0_u64;
    for &(name, ids) in sets {
        assert!(is_type_name(name), "{name:?} names no type");
        bytes.extend_from_slice(&first.to_le_bytes());
        bytes.extend_from_slice(&u64::from(ids).to_le_bytes());
        bytes.extend_from_slice(&widen(name.len()).to_le_bytes());
        let end = bytes.len() + MAX_NAME;
        bytes.extend_from_slice(name.as_bytes());
        bytes.resize(end, 0);
        first += u64::from(ids);
    }
    check_node_count(first)?;
    Ok(bytes)
}

/// A set in the section [`SETS`]: its name, its first id and its number of ids.
type Row = (String, u32, u32);

/// The sets that the section [`SETS`] has.
fn read_index(bytes: &[u8]) -> Result<Vec<Row>, DictionaryError> {
    let bad = |what| Err(DictionaryError::Corrupt(what));
    if bytes.len() < HEADER_BYTES || &bytes[..8] != MAGIC {
        return bad("ids.sets is no list of sets");
    }
    if u32_at(bytes, 8) != VERSION {
        return bad("unknown version of ids.sets");
    }
    let (rows, rest) = bytes[HEADER_BYTES..].as_chunks::<ROW_BYTES>();
    if !rest.is_empty() || rows.is_empty() || rows.len() != usize_of(u32_at(bytes, 12)) {
        return bad("ids.sets has the wrong size");
    }
    let mut sets: Vec<Row> = Vec::with_capacity(rows.len());
    let mut next = 0;
    for row in rows {
        let (first, ids, len) = (u64_at(row, 0), u64_at(row, 8), u64_at(row, 16));
        let (name, zeros) = match usize::try_from(len) {
            Ok(len) if len <= MAX_NAME => row[24..].split_at(len),
            _ => return bad("a set has a name of the wrong length"),
        };
        let name = std::str::from_utf8(name).unwrap_or_default();
        if !is_type_name(name) || zeros.iter().any(|&b| b != 0) {
            return bad("a set has no name of a type");
        }
        if sets.iter().any(|(other, ..)| other == name) {
            return bad("two sets have one name");
        }
        let (Ok(id), Ok(ids)) = (u32::try_from(first), u32::try_from(ids)) else {
            return bad("a set is past the last node");
        };
        if first != next {
            return bad("the ids of a set do not follow those of the one before");
        }
        next += u64::from(ids);
        check_node_count(next)?;
        sets.push((name.to_owned(), id, ids));
    }
    Ok(sets)
}

/// The rows of the section [`SETS`] that `section` gives; `None` where there is none.
fn sets_of<S: ByteSource>(
    accountant: &dyn MemoryAccountant,
    section: &mut dyn FnMut(&str) -> Result<Option<S>, ReadError>,
) -> Result<Option<(Vec<Row>, S)>, DictionaryError> {
    let Some(index) = section(SETS)? else {
        return Ok(None);
    };
    let _read = Reservation::new(accountant, HELD, index.len())?;
    let bytes = read_range(&index, 0, index.len())?;
    Ok(Some((read_index(&bytes)?, index)))
}

/// What the list of `sets` sets with names holds, beside the sets.
pub(crate) const fn held_by(sets: usize) -> u64 {
    // A set takes less than 512 bytes, whatever its source.
    widen(sets).saturating_mul(512 + widen(MAX_NAME))
}

impl<'a, S> From<Set<'a, S>> for Dictionary<'a, S> {
    /// That of a graph without types of node.
    fn from(set: Set<'a, S>) -> Self {
        Self {
            sets: vec![Named {
                name: String::new(),
                first: 0,
                set,
            }],
            index: None,
            held: None,
        }
    }
}

impl<'a, S: ByteSource> Dictionary<'a, S> {
    /// That of a graph whose types of node are `names`, each with its set of `sets`; or of one
    /// without types, with its only set. What names the sets goes to `scratch`.
    pub(crate) fn of_sets<Sc: Scratch<Source = S>>(
        names: &[String],
        mut sets: Vec<Set<'a, S>>,
        accountant: &'a dyn MemoryAccountant,
        scratch: &Sc,
    ) -> Result<Self, DictionaryError> {
        if names.is_empty() {
            return Ok(sets.pop().expect("one set").into());
        }
        let held = Reservation::new(accountant, HELD, held_by(names.len()))?;
        let lengths = names
            .iter()
            .zip(&sets)
            .map(|(name, set)| (&**name, set.len()));
        // One write of a few bytes: no buffer, which the budget would have to hold.
        let mut writer = scratch.create(SETS)?;
        writer.write_all(&index_of(&lengths.collect::<Vec<_>>())?)?;
        let index = scratch.seal(writer)?;
        let mut first = 0;
        let named = names.iter().zip(sets).map(|(name, set)| {
            let from = first;
            first += set.len();
            Named {
                name: name.clone(),
                first: from,
                set,
            }
        });
        Ok(Self {
            sets: named.collect(),
            index: Some(index),
            held: Some(held),
        })
    }

    /// Opens a dictionary from its sections, as listed by [`sections`](Self::sections).
    /// `section` gives the source of a section by name, or `None` if it is absent. What finds
    /// the keys is read into memory and reserved against `accountant` ([`Set::open`]); the
    /// other sections are read on demand.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::Corrupt`] if a section is missing, has the wrong size or an
    /// inconsistent content; budget and read errors.
    pub fn open(
        accountant: &'a dyn MemoryAccountant,
        mut section: impl FnMut(&str) -> Result<Option<S>, ReadError>,
    ) -> Result<Self, DictionaryError> {
        let Some((rows, index)) = sets_of(accountant, &mut section)? else {
            return Ok(Set::open(accountant, section)?.into());
        };
        let held = Reservation::new(accountant, HELD, held_by(rows.len()))?;
        let mut sets = Vec::with_capacity(rows.len());
        for (at, (name, first, ids)) in rows.into_iter().enumerate() {
            let set = Set::open(accountant, |part| section(&section_of(at, part)))?;
            if set.len() != ids {
                return Err(DictionaryError::Corrupt(
                    "a set has not the number of ids that ids.sets gives it",
                ));
            }
            sets.push(Named { name, first, set });
        }
        Ok(Self {
            sets,
            index: Some(index),
            held: Some(held),
        })
    }

    /// The types of node of the dictionary of these sections, from the headers of its sets
    /// alone: one without a name for a graph without types; none where no dictionary opens.
    ///
    /// # Errors
    ///
    /// Those of the reads.
    pub fn types_of(
        section: impl Fn(&str) -> Result<Option<S>, ReadError>,
    ) -> Result<Vec<NodeType>, ReadError> {
        let of = |name: Option<String>, (nodes, kind)| NodeType { name, nodes, kind };
        let Some(index) = section(SETS)? else {
            let header = Set::header_of(section)?;
            return Ok(header.into_iter().map(|header| of(None, header)).collect());
        };
        let index = match read_range(&index, 0, index.len()) {
            Ok(bytes) => read_index(&bytes).unwrap_or_default(),
            Err(DictionaryError::Read(e)) => return Err(e),
            Err(_) => Vec::new(),
        };
        let mut types = Vec::with_capacity(index.len());
        for (at, (name, ..)) in index.into_iter().enumerate() {
            match Set::header_of(|part| section(&section_of(at, part)))? {
                Some(header) => types.push(of(Some(name), header)),
                None => return Ok(Vec::new()),
            }
        }
        Ok(types)
    }

    /// The most bytes that opening the dictionary of these sections takes, and what it then
    /// holds, from the headers and the sizes of its sections alone; `None` where it has none
    /// that opens.
    pub fn opening(section: impl Fn(&str) -> Result<Option<S>, ReadError>) -> Option<(u64, u64)> {
        let Some(index) = section(SETS).ok()? else {
            return Set::opening(section);
        };
        let len = index.len();
        let sets = read_index(&read_range(&index, 0, len).ok()?).ok()?.len();
        let list = held_by(sets);
        let (mut most, mut held) = (len.max(list), list);
        for at in 0..sets {
            let (opening, kept) = Set::opening(|part| section(&section_of(at, part)))?;
            most = most.max(held + opening);
            held += kept;
        }
        Some((most, held))
    }

    /// The bytes that [`verify`](Self::verify) takes on one thread for a dictionary of these
    /// sections: a buffer of its longest key.
    pub fn checking(section: impl Fn(&str) -> Result<Option<S>, ReadError>) -> Option<u64> {
        let types = Self::types_of(section).ok()?;
        types.iter().map(|of| widen(longest(of.kind))).max()
    }

    /// The sets, in the order of their nodes.
    #[must_use]
    pub fn sets(&self) -> &[Named<'a, S>] {
        &self.sets
    }

    /// Whether the graph has types of node.
    #[must_use]
    pub fn has_types(&self) -> bool {
        self.index.is_some()
    }

    /// The names of the types of node, in the order of their nodes; none for a graph without.
    pub fn types(&self) -> impl Iterator<Item = &str> {
        self.sets.iter().filter_map(Named::name)
    }

    /// The sets of the source and of the target of an edge, in a graph whose ends are of two
    /// types, or of none.
    pub(crate) fn ends(&self) -> [&Named<'a, S>; 2] {
        [&self.sets[0], self.sets.get(1).unwrap_or(&self.sets[0])]
    }

    /// The set of the type `name`.
    #[must_use]
    pub fn of_type(&self, name: &str) -> Option<&Named<'a, S>> {
        self.sets.iter().find(|set| set.name() == Some(name))
    }

    /// Number of nodes.
    #[must_use]
    pub fn len(&self) -> u32 {
        self.sets.iter().map(|set| set.set.len()).sum()
    }

    /// Whether there are no nodes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What the identifiers are, where every set has the same.
    #[must_use]
    pub fn kind(&self) -> Option<KeyKind> {
        let kind = self.sets.first()?.set.kind();
        self.sets
            .iter()
            .all(|set| set.set.kind() == kind)
            .then_some(kind)
    }

    /// The type of a column of all the identifiers: that of the input columns, the widest where
    /// all are of integers with a sign, or without; else [`IdColumnType::Utf8`].
    #[must_use]
    pub fn column(&self) -> IdColumnType {
        use IdColumnType::{Int, UInt, Utf8};
        let of_both = |one, other| match (one, other) {
            (Int { bits: a }, Int { bits: b }) => Int { bits: a.max(b) },
            (UInt { bits: a }, UInt { bits: b }) => UInt { bits: a.max(b) },
            (one, other) if one == other => one,
            _ => Utf8,
        };
        let columns = self.sets.iter().map(|set| set.set.column());
        columns.reduce(of_both).unwrap_or(Utf8)
    }

    /// The set that `id` is of, and its place in [`sets`](Self::sets).
    fn set_of(&self, id: NodeId) -> Result<(usize, &Named<'a, S>), DictionaryError> {
        // The last one that begins at or before it: an empty one begins where the next does.
        let after = self.sets.partition_point(|set| set.first <= id.get());
        let at = after.checked_sub(1).ok_or(DictionaryError::UnknownId(id))?;
        Ok((at, &self.sets[at]))
    }

    /// `id` in its set, and that set.
    fn within(&self, id: NodeId) -> Result<(&Named<'a, S>, NodeId), DictionaryError> {
        let (_, set) = self.set_of(id)?;
        let within = NodeId::new(id.get() - set.first);
        if within.get() >= set.set.len() {
            return Err(DictionaryError::UnknownId(id));
        }
        Ok((set, within))
    }

    /// The name of the type of node `id`; `None` for a graph without types.
    ///
    /// # Errors
    ///
    /// [`DictionaryError::UnknownId`] if `id` is not below [`len`](Self::len).
    pub fn type_of(&self, id: NodeId) -> Result<Option<&str>, DictionaryError> {
        Ok(self.within(id)?.0.name())
    }

    /// The identifier of node `id`, in the type of its input column.
    ///
    /// # Errors
    ///
    /// As [`Set::key`].
    pub fn key(&self, id: NodeId) -> Result<OwnedKey, DictionaryError> {
        let (set, id) = self.within(id)?;
        set.set.key(id)
    }

    /// The normalized bytes of the identifier of node `id`.
    ///
    /// # Errors
    ///
    /// As [`Set::normalized_key`].
    pub fn normalized_key(&self, id: NodeId, out: &mut Vec<u8>) -> Result<(), DictionaryError> {
        let (set, id) = self.within(id)?;
        set.set.normalized_key(id, out)
    }

    /// The nodes that `key` names: at most one of each type.
    ///
    /// # Errors
    ///
    /// As [`Set::lookup`].
    pub fn find(&self, key: Key<'_>) -> Result<Found, DictionaryError> {
        let (mut node, mut types) = (None, Vec::new());
        for set in &self.sets {
            if let Some(id) = set.lookup(key)? {
                node = Some(id);
                types.push(set.name.clone());
            }
        }
        Ok(match (node, types.len()) {
            (Some(node), 1) => Found::Node(node),
            (Some(_), _) => Found::Several(types),
            (None, _) => Found::Unknown,
        })
    }

    /// The nodes that `text` names on a command line and in a file of identifiers: in a graph
    /// with types, `type:identifier` where what is before the first `:` is one of them; else an
    /// identifier, of any type.
    ///
    /// # Errors
    ///
    /// As [`Set::lookup`].
    pub fn find_text(&self, text: &[u8]) -> Result<Found, DictionaryError> {
        let at = text
            .iter()
            .position(|&b| b == b':')
            .filter(|_| self.has_types());
        let of_type = at.and_then(|at| {
            let name = std::str::from_utf8(&text[..at]).ok()?;
            Some((self.of_type(name)?, &text[at + 1..]))
        });
        match of_type {
            Some((set, id)) => Ok(match set.lookup(Key::Bytes(id))? {
                Some(node) => Found::Node(node),
                None => Found::Unknown,
            }),
            None => self.find(Key::Bytes(text)),
        }
    }

    /// The sections to store, by name.
    pub fn sections(&self) -> impl Iterator<Item = (Cow<'static, str>, &S)> {
        let of_sets = self.sets.iter().enumerate().flat_map(|(at, set)| {
            set.set
                .sections()
                .map(move |(name, source)| match set.name() {
                    Some(_) => (section_of(at, name).into(), source),
                    None => (name.into(), source),
                })
        });
        let index = self.index.iter().map(|index| (SETS.into(), index));
        index.chain(of_sets)
    }

    /// Checks that ids and keys are a bijection in every set ([`Set::verify`]).
    ///
    /// # Errors
    ///
    /// As [`Set::verify`].
    pub fn verify(&self) -> Result<(), DictionaryError>
    where
        S: Sync,
    {
        self.sets.iter().try_for_each(|set| set.set.verify())
    }

    /// The position of node `id` in graph order ([`Set::graph_position`]).
    ///
    /// # Errors
    ///
    /// As [`Set::graph_position`].
    pub fn graph_position(&self, id: NodeId) -> Result<u32, DictionaryError> {
        let (set, id) = self.within(id)?;
        Ok(set.first + set.set.graph_position(id)?)
    }

    /// [`Set::mapped`] of every set.
    ///
    /// # Errors
    ///
    /// As [`Set::mapped`].
    #[cfg(feature = "native")]
    pub(crate) fn mapped(mut self) -> Result<Self, DictionaryError> {
        for set in &mut self.sets {
            set.set.map()?;
        }
        Ok(self)
    }

    /// Bytes reserved for what it holds: in memory, and in the page tables of what it maps.
    pub(crate) fn reserved_bytes(&self) -> u64 {
        let sets = self.sets.iter().map(|set| set.set.reserved_bytes());
        self.held.as_ref().map_or(0, Reservation::bytes) + sets.sum::<u64>()
    }

    /// Bytes held in memory for the look-ups.
    #[must_use]
    pub fn resident_bytes(&self) -> u64 {
        self.sets.iter().map(|set| set.set.resident_bytes()).sum()
    }

    /// What building it needed at the least ([`Set::working`]), the sets one after the other,
    /// each beside those before it.
    ///
    /// # Errors
    ///
    /// As [`Set::working`].
    pub(crate) fn working(&self, rounding: Rounding) -> Result<Working, DictionaryError> {
        let (mut most, mut before) = (Working::default(), 0);
        for set in &self.sets {
            most = most.or(set.set.working(rounding)?.beside(before));
            before += set.set.resident_bytes();
        }
        Ok(most)
    }
}
