// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The graph identity and the column digests as the graph's records give them, and the
//! inputs that make a result stale (`docs/spec/eg-container.md` § 6).

use std::collections::BTreeSet;
use std::fmt;

use everygraph_core::ReadError;

use crate::container::{ContainerError, Entry, GRAPH_ADJACENCY, Input, Kind, Provenance, RESULTS};
use crate::identity::{counts_section, is_summed, sections_hash};

/// The parameter of a provenance record that holds a graph identity: in the graph's
/// record, the identity of the graph the file holds; in a result's, the identity of
/// the graph it was computed on (spec § 6).
pub(super) const GRAPH: &str = "graph";
/// The section whose provenance record holds the graph identity.
const GRAPH_INDEX: &str = "adjacency.out.index";
/// The parameter of the graph's record that names the sections the identity was
/// computed from ([`sections_hash`]).
const GRAPH_SECTIONS: &str = "graph.sections";
/// The algorithm a result's record gives an input that is a property column it read:
/// the input's digest is then the column's [`ColumnDigest`] (spec § 6).
pub(crate) const COLUMN_INPUT: &str = "eg-column";
/// The algorithm a result's record gives an input that is a section of the file (a
/// result it read), by its section hash.
pub const SECTION_INPUT: &str = "eg-section";

macro_rules! digest {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        pub struct $name([u8; 32]);

        impl $name {
            /// The digest whose bytes are `bytes`.
            #[must_use]
            pub const fn from_bytes(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            /// The 32 bytes.
            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; 32] {
                &self.0
            }

            /// The digest written as 64 lowercase hexadecimal digits, as a provenance
            /// record holds it; `None` for any other text.
            #[must_use]
            pub(crate) fn parse(text: &str) -> Option<Self> {
                let digit = |c: u8| match c {
                    b'0'..=b'9' => Some(c - b'0'),
                    b'a'..=b'f' => Some(c - b'a' + 10),
                    _ => None,
                };
                let text = text.as_bytes();
                if text.len() != 64 {
                    return None;
                }
                let mut out = [0u8; 32];
                for (b, pair) in out.iter_mut().zip(text.chunks_exact(2)) {
                    *b = digit(pair[0])? << 4 | digit(pair[1])?;
                }
                Some(Self(out))
            }
        }

        /// 64 lowercase hexadecimal digits, as a provenance record writes it.
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({self})", stringify!($name))
            }
        }
    };
}

digest!(
    /// What a result was computed on: a digest of the logical graph, over its node
    /// count, whether it is directed, and the lists of its out-adjacency with the
    /// multiplicity of each pair (spec § 6). The build computes it
    /// ([`identity::compute`](crate::identity::compute)) and writes it into the graph's
    /// provenance record, where readers find it. A re-encoding of the same graph keeps
    /// it; the dictionary, the property columns and the in-adjacency do not enter it.
    GraphIdentity
);

digest!(
    /// A digest of the values of one property column, independent of how they are
    /// encoded (spec § 6, "Column digests"). A result names the digest of each column it
    /// read, so that it is served only while that column holds the same values.
    ColumnDigest
);

impl GraphIdentity {
    /// The identity of a file that holds no graph: that of the graph of no node,
    /// undirected.
    #[must_use]
    pub fn of_no_graph() -> Self {
        crate::identity::graph_identity(0, false, 0, 0, &[])
    }
}

impl ColumnDigest {
    /// The input a result's record names for column section `column`
    /// (`<scope>/arrow/<name>`) with this digest.
    #[must_use]
    pub fn input(self, column: &str) -> Input {
        Input {
            name: column.to_owned(),
            bytes: 0,
            modified: None,
            algorithm: COLUMN_INPUT.to_owned(),
            digest: self.0.to_vec(),
        }
    }

    /// The parameter of a provenance record that holds the digest of column section
    /// `column`: `digest.` and the section's name. Its value is the digest, a space and
    /// the hash of the section it was computed from (spec § 6).
    #[must_use]
    pub fn parameter(column: &str) -> String {
        format!("digest.{column}")
    }
}

/// The identity of the graph whose out-adjacency `get` finds, as its record gives it,
/// while the record was made for the sections the file holds (spec § 6); `read`
/// decodes a record.
pub(super) fn recorded_identity<'e>(
    get: impl Fn(&str) -> Option<&'e Entry>,
    read: impl FnOnce(&str) -> Result<Provenance, ContainerError>,
) -> Result<GraphIdentity, ContainerError> {
    let Some(index) = get(GRAPH_INDEX) else {
        return Ok(GraphIdentity::of_no_graph());
    };
    let data = get(&format!("{GRAPH_ADJACENCY}.data")).ok_or(ContainerError::NoIdentity)?;
    let record = index
        .provenance
        .as_deref()
        .ok_or(ContainerError::NoIdentity)?;
    let parameters = read(record)?.parameters;
    let summed = is_summed(&parameters);
    let counts = get(&counts_section(GRAPH_ADJACENCY, summed));
    let made_for = parameters.get(GRAPH_SECTIONS).and_then(|v| parse_hex(v));
    // Without its counts, a summed graph has the sections of the same pairs met once.
    if (summed && counts.is_none()) || made_for != Some(sections_hash(index, data, counts)) {
        return Err(ContainerError::NoIdentity);
    }
    parameters
        .get(GRAPH)
        .and_then(|v| GraphIdentity::parse(v))
        .ok_or(ContainerError::NoIdentity)
}

/// The digest of column section `column`, whose entry is `entry`, as its record gives
/// it; `None` when there is no such column, its record gives no digest, or the digest
/// was computed from other bytes than the section holds (spec § 6).
pub(super) fn recorded_digest(
    entry: Option<&Entry>,
    column: &str,
    read: impl FnOnce(&str) -> Result<Provenance, ContainerError>,
) -> Result<Option<ColumnDigest>, ContainerError> {
    let Some((entry, record)) = entry
        .filter(|e| e.kind == Kind::COLUMN)
        .and_then(|e| Some((e, e.provenance.as_deref()?)))
    else {
        return Ok(None);
    };
    let parameters = read(record)?.parameters;
    let Some((digest, made_for)) = parameters
        .get(&ColumnDigest::parameter(column))
        .and_then(|v| v.split_once(' '))
    else {
        return Ok(None);
    };
    if parse_hex(made_for) != Some(entry.hash) {
        return Ok(None);
    }
    Ok(ColumnDigest::parse(digest))
}

/// 64 lowercase hexadecimal digits as 32 bytes.
fn parse_hex(text: &str) -> Option<[u8; 32]> {
    ColumnDigest::parse(text).map(|d| d.0)
}

/// The inputs of `record`, and of every result it read, recursively, that the file no
/// longer holds as they were (spec § 6, "Lineage"): a column whose digest changed, that
/// is gone, or whose record cannot be read; a section of the file whose bytes changed,
/// that is gone, or a result whose record cannot be read. An input that names a file
/// outside (`blake3`) is not checked. Each record is read once.
pub(super) fn changed_inputs<'e>(
    record: &Provenance,
    get: impl Fn(&str) -> Option<&'e Entry>,
    read: impl Fn(&str) -> Result<Provenance, ContainerError>,
) -> Result<Vec<String>, ContainerError> {
    // A record that cannot be read vouches for nothing; a source that fails is an error.
    let readable = |r: Result<Provenance, ContainerError>| match r {
        Err(e @ ContainerError::Read(ReadError::Backend(_))) => Err(e),
        other => Ok(other.ok()),
    };
    let mut changed = Vec::new();
    let mut seen = BTreeSet::new();
    let mut below: Vec<Provenance> = Vec::new();
    let mut next = Some(record.clone());
    while let Some(record) = next.take().or_else(|| below.pop()) {
        for input in &record.inputs {
            let same = match input.algorithm.as_str() {
                COLUMN_INPUT => match recorded_digest(get(&input.name), &input.name, &read) {
                    Err(e @ ContainerError::Read(ReadError::Backend(_))) => return Err(e),
                    digest => digest
                        .ok()
                        .flatten()
                        .is_some_and(|d| d.0[..] == input.digest[..]),
                },
                SECTION_INPUT => match get(&input.name) {
                    Some(e) => {
                        // A section of a result it read, whatever its kind: the result's
                        // inputs are checked too.
                        let result =
                            |r: &&str| r.starts_with(RESULTS) && r.ends_with(".provenance");
                        let mut whole = true;
                        if let Some(r) = e.provenance.as_deref().filter(result)
                            && seen.insert(r.to_owned())
                        {
                            match readable(read(r))? {
                                Some(p) => below.push(p),
                                None => whole = false,
                            }
                        }
                        whole && e.hash[..] == input.digest[..]
                    }
                    None => false,
                },
                _ => continue,
            };
            if !same && !changed.contains(&input.name) {
                changed.push(input.name.clone());
            }
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_are_written_as_64_lowercase_digits_and_read_back() {
        let id = GraphIdentity([0xAB; 32]);
        assert_eq!(id.to_string(), "ab".repeat(32));
        let bytes: [u8; 32] = std::array::from_fn(|i| u8::try_from(i * 7).unwrap());
        let d = ColumnDigest(bytes);
        assert_eq!(ColumnDigest::parse(&d.to_string()), Some(d));
        for bad in [
            "AB".repeat(32),
            "ab".repeat(31),
            "ag".repeat(32),
            "ab".repeat(33),
        ] {
            assert_eq!(ColumnDigest::parse(&bad), None, "{bad}");
        }
    }
}
