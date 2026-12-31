// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Key typing: what the identifiers of a column look like, decided from a sample, and
//! the normalized bytes each key is stored, hashed and compared as.

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use everygraph_core::usize_of;

use super::DictionaryError;

/// Longest normalized key of a fixed-width kind, in bytes.
pub(crate) const MAX_FIXED_WIDTH: usize = 64;

/// Longest key, in bytes. A longer key is an invalid row: it is not added, and the
/// builder reports it (`Distinct::invalid`).
pub const MAX_KEY_BYTES: usize = 1 << 16;

/// The Arrow type of the input column the identifiers come from. Results carry
/// identifiers back in this type (`docs/api-sketch.md` § 2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IdColumnType {
    /// A signed integer column of `bits` bits (8, 16, 32 or 64).
    Int {
        /// Width of the column's integers.
        bits: u8,
    },
    /// An unsigned integer column of `bits` bits (8, 16, 32 or 64).
    UInt {
        /// Width of the column's integers.
        bits: u8,
    },
    /// A text column (`utf8`). Identifiers come back as text.
    Utf8,
    /// A binary column. Identifiers come back as bytes.
    Binary,
    /// A fixed-size binary column (Arrow `fixed_size_binary`) of `width` bytes, 1 to 64.
    FixedBinary {
        /// Length of every value.
        width: u8,
    },
}

impl IdColumnType {
    pub(crate) fn encode(self) -> [u8; 2] {
        match self {
            Self::Int { bits } => [1, bits],
            Self::UInt { bits } => [2, bits],
            Self::Utf8 => [3, 0],
            Self::Binary => [4, 0],
            Self::FixedBinary { width } => [5, width],
        }
    }

    pub(crate) fn decode(bytes: [u8; 2]) -> Option<Self> {
        let valid_bits = matches!(bytes[1], 8 | 16 | 32 | 64);
        match bytes {
            [1, bits] if valid_bits => Some(Self::Int { bits }),
            [2, bits] if valid_bits => Some(Self::UInt { bits }),
            [3, 0] => Some(Self::Utf8),
            [4, 0] => Some(Self::Binary),
            [5, width @ 1..=64] => Some(Self::FixedBinary { width }),
            _ => None,
        }
    }
}

/// One identifier as read from the input, or as given to a look-up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key<'a> {
    /// A signed integer.
    Int(i64),
    /// An unsigned integer.
    UInt(u64),
    /// Text (UTF-8) or binary bytes.
    Bytes(&'a [u8]),
}

/// The identifiers of consecutive rows, a column of an input.
#[derive(Clone, Copy, Debug)]
pub enum Keys<'a> {
    /// Signed integers.
    Int(&'a [i64]),
    /// Unsigned integers.
    UInt(&'a [u64]),
    /// Text (UTF-8) or binary bytes, end to end.
    Bytes {
        /// The bytes of the keys.
        bytes: &'a [u8],
        /// Where the first key starts in `bytes`.
        first: usize,
        /// Where each key ends in `bytes`, and the next one starts.
        ends: &'a [usize],
    },
    /// Keys that are values of a dictionary: what is found of one holds for each row that has
    /// it.
    Coded {
        /// The values, themselves not coded.
        values: &'a Keys<'a>,
        /// The position in `values` of the key of each row.
        codes: &'a [u32],
    },
}

impl<'a> Keys<'a> {
    /// Number of keys.
    #[must_use]
    pub fn len(self) -> usize {
        match self {
            Self::Int(keys) => keys.len(),
            Self::UInt(keys) => keys.len(),
            Self::Bytes { ends, .. } => ends.len(),
            Self::Coded { codes, .. } => codes.len(),
        }
    }

    /// Whether there are no keys.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The key of row `row`.
    ///
    /// # Panics
    ///
    /// There are no more than `row` rows.
    #[must_use]
    pub fn key(self, row: usize) -> Key<'a> {
        match self {
            Self::Int(keys) => Key::Int(keys[row]),
            Self::UInt(keys) => Key::UInt(keys[row]),
            Self::Bytes { bytes, first, ends } => {
                let start = if row == 0 { first } else { ends[row - 1] };
                Key::Bytes(&bytes[start..ends[row]])
            }
            Self::Coded { values, codes } => values.key(usize_of(codes[row])),
        }
    }

    /// The keys of `rows`.
    pub(crate) fn of(self, rows: Range<usize>) -> Self {
        match self {
            Self::Int(keys) => Self::Int(&keys[rows]),
            Self::UInt(keys) => Self::UInt(&keys[rows]),
            Self::Bytes { bytes, first, ends } => Self::Bytes {
                bytes,
                first: if rows.start == 0 {
                    first
                } else {
                    ends[rows.start - 1]
                },
                ends: &ends[rows],
            },
            Self::Coded { values, codes } => Self::Coded {
                values,
                codes: &codes[rows],
            },
        }
    }

    /// The values and the codes of keys that are [`Coded`](Self::Coded).
    pub(crate) fn coded(self) -> Option<(Self, &'a [u32])> {
        match self {
            Self::Coded { values, codes } => Some((*values, codes)),
            _ => None,
        }
    }

    /// Calls `f` with the number and the two keys of each row of two columns of one type. It
    /// is one loop for each type, so that what `f` does of a key, when it is inlined, is chosen
    /// once.
    #[inline]
    pub(crate) fn rows<E>(
        self,
        other: Self,
        mut f: impl FnMut(usize, Key<'a>, Key<'a>) -> Result<(), E>,
    ) -> Result<(), E> {
        assert_eq!(self.len(), other.len(), "two columns of the same rows");
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => (a.iter().zip(b).enumerate())
                .try_for_each(|(row, (&a, &b))| f(row, Key::Int(a), Key::Int(b))),
            (Self::UInt(a), Self::UInt(b)) => (a.iter().zip(b).enumerate())
                .try_for_each(|(row, (&a, &b))| f(row, Key::UInt(a), Key::UInt(b))),
            (a, b) => (0..a.len()).try_for_each(|row| f(row, a.key(row), b.key(row))),
        }
    }
}

impl<'a> From<&'a str> for Key<'a> {
    fn from(text: &'a str) -> Self {
        Self::Bytes(text.as_bytes())
    }
}

impl<'a> From<&'a [u8]> for Key<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self::Bytes(bytes)
    }
}

/// An identifier given back by the dictionary, in the type of the input column.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OwnedKey {
    /// From a signed integer column.
    Int(i64),
    /// From an unsigned integer column.
    UInt(u64),
    /// From a text column: hexadecimal and UUIDs in lowercase, hexadecimal with `0x`
    /// when the input had a prefix.
    Text(String),
    /// From a text column, one that is not UTF-8.
    NotUtf8(Vec<u8>),
    /// From a binary column.
    Bytes(Vec<u8>),
}

/// `name` as text: each byte that is not UTF-8 is written `\xff`. A backslash is itself, so it may be
/// the text of another name too.
#[must_use]
pub fn as_text(name: &[u8]) -> Cow<'_, str> {
    if let Ok(text) = std::str::from_utf8(name) {
        return text.into();
    }
    let mut text = String::with_capacity(name.len() + 3);
    for chunk in name.utf8_chunks() {
        text.push_str(chunk.valid());
        text.extend(chunk.invalid().iter().map(|byte| format!("\\x{byte:02x}")));
    }
    text.into()
}

/// `name` for a person to read: as [`as_text`], but each backslash before such an escape, or before
/// what reads as one, is written twice. So two names are never one.
#[must_use]
pub fn shown(name: &[u8]) -> String {
    let is_escape = |rest: &str| {
        matches!(
            rest.as_bytes(),
            [
                b'x',
                b'8'..=b'9' | b'a'..=b'f',
                b'0'..=b'9' | b'a'..=b'f',
                ..,
            ]
        )
    };
    let (mut text, mut backslashes) = (String::with_capacity(name.len() + 3), 0);
    for chunk in name.utf8_chunks() {
        let valid = chunk.valid();
        for (at, c) in valid.char_indices() {
            if is_escape(&valid[at..]) {
                text.push_str(&"\\".repeat(backslashes));
            }
            backslashes = if c == '\\' { backslashes + 1 } else { 0 };
            text.push(c);
        }
        for byte in chunk.invalid() {
            text.push_str(&"\\".repeat(backslashes));
            text.push_str(&format!("\\x{byte:02x}"));
            backslashes = 0;
        }
    }
    text
}

impl fmt::Display for OwnedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(v) => v.fmt(f),
            Self::UInt(v) => v.fmt(f),
            Self::Text(t) => t.fmt(f),
            Self::NotUtf8(name) => as_text(name).fmt(f),
            Self::Bytes(b) => {
                for byte in b {
                    write!(f, "{byte:02x}")?;
                }
                Ok(())
            }
        }
    }
}

/// How the identifiers of a column are represented: chosen by [`KeyKind::detect`] from
/// a sample and checked on every key while the dictionary is built. A key that does not fit
/// a kind that was given is an invalid row (`docs/spec/graph-semantics.md` § 2.3): it is left
/// out and reported. One that does not fit the kind of a sample makes it [`KeyKind::Bytes`],
/// for every key.
///
/// Every kind but [`KeyKind::Bytes`] stores its keys as fixed-width bytes, so the key
/// store needs no offsets. The normalized bytes compare in the order "by sorted key"
/// uses: numeric for integers, the order of the lowercase text for hexadecimal and
/// UUIDs, the order of the decoded bytes for base58, bytewise otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyKind {
    /// Integers, from an integer column or as canonical decimal text (`0`, `17`, never
    /// `017` or `+17`; negative, as `-17` but never `-0`, only for a signed column).
    /// Normalized: 8 bytes, big-endian, of the value for unsigned columns and text, of
    /// the value with its sign bit flipped for signed columns.
    Integers,
    /// Hexadecimal text with a fixed number of digits, matched in any case and given
    /// back in lowercase, with `0x` if the input used a prefix (`0x` or `0X`).
    /// Recognized only with a prefix or at least 16 digits, so that ordinary words
    /// (`cafe`) are not taken for numbers. Normalized: the digits as bytes,
    /// right-aligned (an odd count leaves the first nibble zero).
    Hex {
        /// Whether keys have a `0x`/`0X` prefix.
        prefixed: bool,
        /// Number of hexadecimal digits (1 to 128).
        digits: u8,
    },
    /// UUIDs in the canonical 8-4-4-4-12 form, any case; given back in lowercase.
    /// Normalized: the 16 bytes.
    Uuid,
    /// Base58 text (the Bitcoin alphabet) of 20 to 88 characters whose decoded bytes
    /// have one length. Case-sensitive. Normalized: the decoded bytes, each leading `1`
    /// a zero byte.
    Base58 {
        /// Length of the decoded bytes (1 to 64).
        width: u8,
    },
    /// The values of a fixed-size binary column, stored as they are.
    Fixed {
        /// Length of every key (1 to 64).
        width: u8,
    },
    /// Anything else: arbitrary text or bytes (at most [`MAX_KEY_BYTES`]), stored as
    /// they are with offsets.
    Bytes,
}

/// Number of keys [`KeyKind::detect`] looks at; more are ignored.
pub const SAMPLE_SIZE: usize = 4096;

const BASE58: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Longest base58 text whose decoded bytes can be `width` long: `width` times
/// log(256)/log(58) = 1.3657, rounded up (a leading zero byte takes one character).
const fn base58_max_len(width: usize) -> usize {
    (width * 13_658).div_ceil(10_000)
}

/// [`KeyKind::detect`] one key at a time, in memory that does not depend on the keys:
/// how many keys each kind accepts.
#[derive(Clone, Debug)]
pub(crate) struct Detector {
    column: IdColumnType,
    seen: usize,
    uuids: usize,
    /// Keys of each hexadecimal form, by prefix and digits.
    hex: [[usize; 129]; 2],
    /// Keys of each base58 form, by decoded width.
    base58: [usize; MAX_FIXED_WIDTH + 1],
}

impl Detector {
    pub(crate) const fn new(column: IdColumnType) -> Self {
        Self {
            column,
            seen: 0,
            uuids: 0,
            hex: [[0; 129]; 2],
            base58: [0; MAX_FIXED_WIDTH + 1],
        }
    }

    /// Whether it has seen [`SAMPLE_SIZE`] keys; it ignores more.
    pub(crate) const fn is_full(&self) -> bool {
        self.seen >= SAMPLE_SIZE
    }

    pub(crate) fn add(&mut self, key: Key<'_>) {
        if self.is_full() {
            return;
        }
        self.seen += 1;
        // Other column types have one kind.
        if self.column != IdColumnType::Utf8 {
            return;
        }
        self.uuids += usize::from(KeyKind::Uuid.accepts(self.column, key));
        let Key::Bytes(text) = key else { return };
        let (prefixed, body) = match text {
            [b'0', b'x' | b'X', rest @ ..] => (true, rest),
            _ => (false, text),
        };
        if let Ok(digits) = u8::try_from(body.len()) {
            let hex_like = (1..=128).contains(&digits)
                && (prefixed || digits >= 16)
                && body.iter().all(|&c| HEX_VALUE[usize::from(c)] != INVALID);
            if hex_like {
                self.hex[usize::from(prefixed)][usize::from(digits)] += 1;
                return;
            }
        }
        if (20..=base58_max_len(MAX_FIXED_WIDTH)).contains(&text.len()) {
            if let Some(width) = base58_decode(text).map(|d| d.len()) {
                if width <= MAX_FIXED_WIDTH && text.len() <= base58_max_len(width) {
                    self.base58[width] += 1;
                }
            }
        }
    }

    /// The kind of the keys seen ([`KeyKind::detect`]).
    pub(crate) fn kind(&self) -> KeyKind {
        match self.column {
            IdColumnType::Int { .. } | IdColumnType::UInt { .. } => return KeyKind::Integers,
            IdColumnType::FixedBinary { width } => return KeyKind::Fixed { width },
            IdColumnType::Binary => return KeyKind::Bytes,
            IdColumnType::Utf8 => {}
        }
        // Every key has the form.
        let is_all = |count: usize| count > 0 && count == self.seen;
        if is_all(self.uuids) {
            return KeyKind::Uuid;
        }
        for (prefixed, forms) in [false, true].into_iter().zip(&self.hex) {
            if let Some(digits) = forms.iter().position(|&count| is_all(count)) {
                let digits = u8::try_from(digits).expect("at most 128");
                return KeyKind::Hex { prefixed, digits };
            }
        }
        match self.base58.iter().position(|&count| is_all(count)) {
            Some(width) => KeyKind::Base58 {
                width: u8::try_from(width).expect("at most 64"),
            },
            None => KeyKind::Bytes,
        }
    }
}

/// The most bytes of the text of a hexadecimal or UUID identifier: 128 digits after `0x`.
pub(crate) const LONGEST_ADDRESS: usize = 130;

/// The forms, hexadecimal or UUID, that are in lowercase in a dictionary of text, among keys of
/// other forms: those that every key of a column of the input has. A key of such a form is an
/// address wherever it stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lowercase([Option<KeyKind>; 4]);

impl Lowercase {
    pub(crate) const BYTES: usize = 16;

    pub(crate) const fn is_empty(&self) -> bool {
        self.0[0].is_none()
    }

    /// `key`, in lowercase in `buf` where it has one of the forms.
    pub(crate) fn key<'k>(&self, key: Key<'k>, buf: &'k mut [u8; LONGEST_ADDRESS]) -> Key<'k> {
        let has = |form: KeyKind| form.accepts(IdColumnType::Utf8, key);
        match key {
            Key::Bytes(text) if self.0.into_iter().flatten().any(has) => {
                let buf = &mut buf[..text.len()];
                buf.copy_from_slice(text);
                buf.make_ascii_lowercase();
                Key::Bytes(buf)
            }
            _ => key,
        }
    }

    /// Each form as a kind of keys, then zeros.
    pub(crate) fn encode(&self) -> [u8; Self::BYTES] {
        let mut bytes = [0; Self::BYTES];
        for (to, form) in bytes.chunks_exact_mut(4).zip(self.0.iter().flatten()) {
            to.copy_from_slice(&form.encode());
        }
        bytes
    }

    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        let forms = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|form| **form != [0; 4]);
        let mut forms = forms.map(|form| KeyKind::decode(*form));
        let decoded = Self(std::array::from_fn(|_| forms.next().flatten()));
        let are_addresses = decoded.0.iter().flatten().all(|form| form.is_address());
        (are_addresses && decoded.encode() == *bytes).then_some(decoded)
    }
}

/// What the keys of each column of an input of text are, as they are met: the source, the
/// target, and the column of a table of nodes.
#[derive(Debug, Default)]
pub(super) struct Forms {
    /// The form of a first key of each: hexadecimal, a UUID, or none.
    first: [OnceLock<Option<KeyKind>>; 3],
    /// Whether another key has not that form.
    mixed: [AtomicBool; 3],
}

impl Forms {
    /// Those of columns whose keys are all taken for `kind`.
    pub(super) fn of(kind: KeyKind) -> Self {
        let forms = Self::default();
        if kind != KeyKind::Bytes {
            for first in &forms.first {
                first.get_or_init(|| Some(kind).filter(|kind| kind.is_address()));
            }
        }
        forms
    }

    /// The place of column `at` of a block that has `columns` of them.
    pub(super) const fn place(at: usize, columns: usize) -> usize {
        if columns == 1 { 2 } else { at }
    }

    /// Looks at `key`, of the column at `place`.
    pub(super) fn see(&self, place: usize, key: Key<'_>) {
        let form = self.first[place].get_or_init(|| {
            let kind = KeyKind::detect(IdColumnType::Utf8, [key]);
            Some(kind).filter(|kind| kind.is_address())
        });
        if form.is_some_and(|form| !form.accepts(IdColumnType::Utf8, key)) {
            self.mark_mixed(place);
        }
    }

    /// A key of the column at `place` has not the form of the first.
    pub(super) fn mark_mixed(&self, place: usize) {
        self.mixed[place].store(true, Ordering::Relaxed);
    }

    /// The forms that every key of a column has. They do not depend on the order in which the
    /// keys were met.
    pub(super) fn of_whole_columns(&self) -> Lowercase {
        let mut whole = Lowercase::default();
        for (first, mixed) in self.first.iter().zip(&self.mixed) {
            let form = first.get().copied().flatten();
            let form = form.filter(|_| !mixed.load(Ordering::Relaxed));
            if form.is_some()
                && !whole.0.contains(&form)
                && let Some(free) = whole.0.iter_mut().find(|free| free.is_none())
            {
                *free = form;
            }
        }
        whole
    }
}

impl KeyKind {
    /// Chooses the kind of a column from a sample of its keys: the first
    /// [`SAMPLE_SIZE`] keys of the input in input order, so that the choice is the same
    /// at any thread count. A kind is chosen when every key of the sample fits it, and text
    /// is never [`KeyKind::Integers`]: its keys stay as they are written.
    pub fn detect<'a>(column: IdColumnType, sample: impl IntoIterator<Item = Key<'a>>) -> Self {
        let mut detector = Detector::new(column);
        for key in sample.into_iter().take(SAMPLE_SIZE) {
            detector.add(key);
        }
        detector.kind()
    }

    /// Whether the keys are hexadecimal or UUIDs, which name the same in any case.
    pub(crate) const fn is_address(self) -> bool {
        matches!(self, Self::Hex { .. } | Self::Uuid)
    }

    /// Length of the normalized keys, or `None` for [`KeyKind::Bytes`].
    #[must_use]
    pub const fn width(self) -> Option<usize> {
        match self {
            Self::Integers => Some(8),
            Self::Hex { digits, .. } => Some((digits as usize).div_ceil(2)),
            Self::Uuid => Some(16),
            Self::Base58 { width } | Self::Fixed { width } => Some(width as usize),
            Self::Bytes => None,
        }
    }

    /// Whether `key` belongs to this kind.
    pub(crate) fn accepts(self, column: IdColumnType, key: Key<'_>) -> bool {
        let mut buf = [0_u8; MAX_FIXED_WIDTH];
        self.normalize(column, key, &mut buf).is_some()
    }

    /// The normalized bytes of `key`, or `None` if it does not belong to this kind.
    /// Fixed-width kinds write into `buf`; [`KeyKind::Bytes`] returns the key itself.
    pub(crate) fn normalize<'k>(
        self,
        column: IdColumnType,
        key: Key<'k>,
        buf: &'k mut [u8; MAX_FIXED_WIDTH],
    ) -> Option<&'k [u8]> {
        match self {
            Self::Integers => {
                let code = int_code(column, key)?;
                buf[..8].copy_from_slice(&code.to_be_bytes());
                Some(&buf[..8])
            }
            Self::Bytes => match key {
                Key::Bytes(b) if b.len() <= MAX_KEY_BYTES => Some(b),
                _ => None,
            },
            _ => {
                let Key::Bytes(text) = key else { return None };
                let width = self.width()?;
                let out = &mut buf[..width];
                let ok = match self {
                    Self::Hex { prefixed, digits } => parse_hex(text, prefixed, digits, out),
                    Self::Uuid => parse_uuid(text, out),
                    Self::Base58 { .. } => base58_decode_into(text, out),
                    Self::Fixed { .. } => {
                        let fits = text.len() == width;
                        if fits {
                            out.copy_from_slice(text);
                        }
                        fits
                    }
                    Self::Integers | Self::Bytes => unreachable!("handled above"),
                };
                ok.then_some(&buf[..width])
            }
        }
    }

    /// Writes the identifier whose normalized bytes are `bytes` as the column gives it.
    pub(crate) fn render(self, column: IdColumnType, bytes: &[u8]) -> OwnedKey {
        if let Self::Integers = self {
            let code = u64::from_be_bytes(bytes.try_into().expect("integer keys are 8 bytes"));
            return match column {
                IdColumnType::Int { .. } => {
                    OwnedKey::Int(i64::from_ne_bytes((code ^ SIGN).to_ne_bytes()))
                }
                IdColumnType::UInt { .. } => OwnedKey::UInt(code),
                _ => OwnedKey::Text(code.to_string()),
            };
        }
        let out = match self {
            Self::Hex { prefixed, digits } => {
                let mut out = Vec::with_capacity(bytes.len() * 2 + 2);
                if prefixed {
                    out.extend_from_slice(b"0x");
                }
                let skip = usize::from(digits % 2);
                for (i, nibble) in bytes.iter().flat_map(|b| [b >> 4, b & 15]).enumerate() {
                    if i >= skip {
                        out.push(HEX_DIGITS[usize::from(nibble)]);
                    }
                }
                out
            }
            Self::Uuid => {
                let mut out = Vec::with_capacity(bytes.len() * 2 + 4);
                write_uuid(bytes, &mut out);
                out
            }
            Self::Base58 { .. } => base58_encode(bytes),
            _ => bytes.to_vec(),
        };
        match column {
            IdColumnType::Utf8 => String::from_utf8(out)
                .map_or_else(|e| OwnedKey::NotUtf8(e.into_bytes()), OwnedKey::Text),
            _ => OwnedKey::Bytes(out),
        }
    }

    pub(crate) fn encode(self) -> [u8; 4] {
        match self {
            Self::Integers => [1, 0, 0, 0],
            Self::Hex { prefixed, digits } => [2, u8::from(prefixed), digits, 0],
            Self::Uuid => [3, 0, 0, 0],
            Self::Base58 { width } => [4, width, 0, 0],
            Self::Fixed { width } => [5, width, 0, 0],
            Self::Bytes => [6, 0, 0, 0],
        }
    }

    pub(crate) fn decode(bytes: [u8; 4]) -> Option<Self> {
        let kind = match bytes {
            [1, 0, 0, 0] => Self::Integers,
            [2, p @ (0 | 1), digits @ 1..=128, 0] => Self::Hex {
                prefixed: p == 1,
                digits,
            },
            [3, 0, 0, 0] => Self::Uuid,
            [4, width @ 1..=64, 0, 0] => Self::Base58 { width },
            [5, width @ 1..=64, 0, 0] => Self::Fixed { width },
            [6, 0, 0, 0] => Self::Bytes,
            _ => return None,
        };
        Some(kind)
    }

    /// Whether this kind of keys may be stored in `column`.
    pub(crate) fn fits_column(self, column: IdColumnType) -> bool {
        match (self, column) {
            (Self::Integers, column) => !matches!(
                column,
                IdColumnType::Binary | IdColumnType::FixedBinary { .. }
            ),
            (Self::Fixed { width }, IdColumnType::FixedBinary { width: w }) => width == w,
            (Self::Bytes, IdColumnType::Utf8 | IdColumnType::Binary) => true,
            (Self::Hex { .. } | Self::Uuid | Self::Base58 { .. }, IdColumnType::Utf8) => true,
            _ => false,
        }
    }
}

/// Refuses a column type or a kind that the dictionary's header cannot store (`ids`
/// module, "Header codes"). Above all a fixed width outside 1 to [`MAX_FIXED_WIDTH`]
/// bytes: the buffers of normalized keys could not hold it.
pub(crate) fn check_stored(
    column: IdColumnType,
    kind: Option<KeyKind>,
) -> Result<(), DictionaryError> {
    const WIDTH: &str = "a key width outside 1 to 64 bytes";
    let why = if IdColumnType::decode(column.encode()).is_some() {
        kind.filter(|k| KeyKind::decode(k.encode()).is_none())
            .map(|_| WIDTH)
    } else {
        match column {
            IdColumnType::FixedBinary { .. } => Some(WIDTH),
            IdColumnType::Int { .. } | IdColumnType::UInt { .. } => {
                Some("an integer column of other than 8, 16, 32 or 64 bits")
            }
            IdColumnType::Utf8 | IdColumnType::Binary => unreachable!("always stored"),
        }
    };
    why.map_or(Ok(()), |why| Err(DictionaryError::Unsupported(why)))
}

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
const SIGN: u64 = 1 << 63;

/// The base of dense integers: the code of the value 0 in the column's encoding.
pub(crate) const fn dense_base(column: IdColumnType) -> u64 {
    match column {
        IdColumnType::Int { .. } => SIGN,
        _ => 0,
    }
}

/// The bit of an integer key in a rank bitmap, if it lies in `0..2^32`: of `code`, its
/// [`int_code`].
pub(crate) fn dense_index(column: IdColumnType, code: u64) -> Option<u32> {
    u32::try_from(code.checked_sub(dense_base(column))?).ok()
}

/// The order-preserving 64-bit code of an integer key in `column`'s domain.
pub(crate) fn int_code(column: IdColumnType, key: Key<'_>) -> Option<u64> {
    let signed = matches!(column, IdColumnType::Int { .. });
    match key {
        Key::Int(v) if signed => Some(u64::from_ne_bytes(v.to_ne_bytes()) ^ SIGN),
        Key::Int(v) => u64::try_from(v).ok(),
        Key::UInt(v) if signed => i64::try_from(v)
            .ok()
            .map(|v| u64::from_ne_bytes(v.to_ne_bytes()) ^ SIGN),
        Key::UInt(v) => Some(v),
        Key::Bytes(text) => {
            let (negative, digits) = match text {
                [b'-', rest @ ..] if signed => (true, rest),
                _ => (false, text),
            };
            let canonical = match digits {
                [] => false,
                [b'0'] => !negative,
                [first, ..] => {
                    *first != b'0' && digits.len() <= 20 && digits.iter().all(u8::is_ascii_digit)
                }
            };
            if !canonical {
                return None;
            }
            let mut value: u64 = 0;
            for d in digits {
                value = value.checked_mul(10)?.checked_add(u64::from(d - b'0'))?;
            }
            if signed {
                let v = if negative {
                    0_i64.checked_sub_unsigned(value)?
                } else {
                    i64::try_from(value).ok()?
                };
                Some(u64::from_ne_bytes(v.to_ne_bytes()) ^ SIGN)
            } else {
                Some(value)
            }
        }
    }
}

/// The value of each byte as a hexadecimal digit, or `INVALID`.
const HEX_VALUE: [u8; 256] = {
    const fn digit(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => INVALID,
        }
    }
    let mut t = [INVALID; 256];
    let mut c: u8 = 0;
    loop {
        t[c as usize] = digit(c);
        if c == u8::MAX {
            break;
        }
        c += 1;
    }
    t
};
const INVALID: u8 = 0xFF;

fn hex_value(c: u8) -> Option<u8> {
    let v = HEX_VALUE[usize::from(c)];
    (v != INVALID).then_some(v)
}

/// Parses `digits` hexadecimal digits, after a `0x`/`0X` prefix if `prefixed`, into
/// `out`, right-aligned (an odd count leaves the first nibble 0).
fn parse_hex(text: &[u8], prefixed: bool, digits: u8, out: &mut [u8]) -> bool {
    let body = match (prefixed, text) {
        (false, t) => t,
        (true, [b'0', b'x' | b'X', rest @ ..]) => rest,
        (true, _) => return false,
    };
    if body.len() != usize::from(digits) {
        return false;
    }
    // An odd count has a lone first digit, in the low nibble of the first byte.
    let (lone, pairs) = body.split_at(usize::from(digits % 2));
    let mut bad = 0_u8;
    let mut at = 0;
    if let [c] = lone {
        let v = HEX_VALUE[usize::from(*c)];
        bad |= v;
        out[0] = v;
        at = 1;
    }
    for (pair, byte) in pairs.chunks_exact(2).zip(&mut out[at..]) {
        let (h, l) = (
            HEX_VALUE[usize::from(pair[0])],
            HEX_VALUE[usize::from(pair[1])],
        );
        // A valid digit is below 16; INVALID sets the high bit.
        bad |= h | l;
        *byte = (h << 4) | (l & 0x0F);
    }
    bad < 0x10
}

/// The characters of a UUID.
pub(crate) const UUID_TEXT: usize = 36;

/// Appends the UUID of the 16 `bytes` to `out`, as [`UUID_TEXT`] characters.
pub(crate) fn write_uuid(bytes: &[u8], out: &mut Vec<u8>) {
    for (i, b) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push(b'-');
        }
        out.push(HEX_DIGITS[usize::from(b >> 4)]);
        out.push(HEX_DIGITS[usize::from(b & 15)]);
    }
}

fn parse_uuid(text: &[u8], out: &mut [u8]) -> bool {
    if text.len() != UUID_TEXT {
        return false;
    }
    let mut nibbles = 0;
    for (i, &c) in text.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if c != b'-' {
                return false;
            }
            continue;
        }
        let Some(v) = hex_value(c) else { return false };
        out[nibbles / 2] = if nibbles % 2 == 0 {
            v << 4
        } else {
            out[nibbles / 2] | v
        };
        nibbles += 1;
    }
    true
}

fn base58_digit(c: u8) -> Option<u32> {
    BASE58
        .iter()
        .position(|&a| a == c)
        .and_then(|p| u32::try_from(p).ok())
}

/// Decodes base58 text (Bitcoin alphabet; each leading `1` is a zero byte). Quadratic
/// in the length: callers bound the length first.
fn base58_decode(text: &[u8]) -> Option<Vec<u8>> {
    let zeros = text.iter().take_while(|&&c| c == b'1').count();
    // Little-endian base-256 digits of the number.
    let mut num: Vec<u8> = Vec::with_capacity(text.len());
    for &c in &text[zeros..] {
        let mut carry = base58_digit(c)?;
        for byte in &mut num {
            carry += u32::from(*byte) * 58;
            *byte = u8::try_from(carry & 0xFF).expect("masked");
            carry >>= 8;
        }
        while carry > 0 {
            num.push(u8::try_from(carry & 0xFF).expect("masked"));
            carry >>= 8;
        }
    }
    let mut out = vec![0_u8; zeros];
    out.extend(num.iter().rev());
    Some(out)
}

fn base58_decode_into(text: &[u8], out: &mut [u8]) -> bool {
    // Longer text cannot decode to `out.len()` bytes: refused before the quadratic
    // decoding.
    if text.len() > base58_max_len(out.len()) {
        return false;
    }
    match base58_decode(text) {
        Some(d) if d.len() == out.len() => {
            out.copy_from_slice(&d);
            true
        }
        _ => false,
    }
}

pub(crate) fn base58_encode(bytes: &[u8]) -> Vec<u8> {
    let zeros = bytes.iter().take_while(|&&b| b == 0).count();
    // Little-endian base-58 digits.
    let mut digits: Vec<u8> = Vec::with_capacity(bytes.len() * 2);
    for &b in &bytes[zeros..] {
        let mut carry = u32::from(b);
        for d in &mut digits {
            carry += u32::from(*d) << 8;
            *d = u8::try_from(carry % 58).expect("below 58");
            carry /= 58;
        }
        while carry > 0 {
            digits.push(u8::try_from(carry % 58).expect("below 58"));
            carry /= 58;
        }
    }
    let mut out = vec![b'1'; zeros];
    out.extend(digits.iter().rev().map(|&d| BASE58[usize::from(d)]));
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn detect_text(keys: &[&str]) -> KeyKind {
        KeyKind::detect(IdColumnType::Utf8, keys.iter().map(|k| Key::from(*k)))
    }

    fn round_trip(kind: KeyKind, column: IdColumnType, key: Key<'_>) -> OwnedKey {
        let mut buf = [0; MAX_FIXED_WIDTH];
        let bytes = kind
            .normalize(column, key, &mut buf)
            .expect("accepted")
            .to_vec();
        kind.render(column, &bytes)
    }

    /// Each name has its own text for a person, also beside what an escape looks like: of all the names
    /// of up to seven of these bytes, no two are one. A backslash that reads as none is itself.
    #[test]
    fn two_names_are_never_shown_as_one() {
        let mut names: Vec<Vec<u8>> = vec![Vec::new()];
        let mut from = 0;
        for _ in 0..7 {
            let longest = names.len();
            for at in from..longest {
                for byte in *b"\\xf8" {
                    names.push([&names[at][..], &[byte]].concat());
                }
                names.push([&names[at][..], b"\xf8"].concat());
            }
            from = longest;
        }
        let shown_as: std::collections::HashSet<String> = names.iter().map(|n| shown(n)).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(shown_as.len(), names.len());
        for (name, text) in [
            (&b"al\xff"[..], r"al\xff"),
            (br"al\xff", r"al\\xff"),
            (b"\xff\xfexff", r"\xff\xfexff"),
            (b"a\\\xff", r"a\\\xff"),
            (br"\\srv\x", r"\\srv\x"),
            (br"C:\temp\xfiles", r"C:\temp\xfiles"),
            (br"\x41 \xFF \x7f", r"\x41 \xFF \x7f"),
            ("\u{e9}".as_bytes(), "\u{e9}"),
        ] {
            assert_eq!(shown(name), text);
        }
    }

    const ADDRESS: &str = "0x28C6c06298d514Db089934071355E5743bf21d60";

    /// The forms in lowercase are read back as they were written, and bytes that no writer
    /// writes are refused: an unknown kind, one that is no address, a gap.
    #[test]
    fn the_forms_in_lowercase_encode_and_decode() {
        let hex = |digits| KeyKind::Hex {
            prefixed: true,
            digits,
        };
        let forms = [hex(40), KeyKind::Uuid, hex(64)].map(Some);
        for forms in [&[][..], &forms[..1], &forms[..]] {
            let mut lowercase = Lowercase::default();
            lowercase.0[..forms.len()].copy_from_slice(forms);
            assert_eq!(Lowercase::decode(&lowercase.encode()), Some(lowercase));
        }
        let of = |form: [u8; 4], at: usize| {
            let mut bytes = [0; Lowercase::BYTES];
            bytes[at..at + 4].copy_from_slice(&form);
            Lowercase::decode(&bytes)
        };
        assert!(of(KeyKind::Uuid.encode(), 0).is_some());
        assert_eq!(of(KeyKind::Uuid.encode(), 4), None);
        assert_eq!(of(KeyKind::Bytes.encode(), 0), None);
        assert_eq!(of([9, 0, 0, 0], 0), None);
    }

    #[test]
    fn kinds_are_recognized_from_a_sample() {
        let hex40 = KeyKind::Hex {
            prefixed: true,
            digits: 40,
        };
        assert_eq!(detect_text(&["0", "17", "4294967296"]), KeyKind::Bytes);
        assert_eq!(
            detect_text(&[ADDRESS, "0x0000000000000000000000000000000000000000"]),
            hex40
        );
        assert_eq!(
            detect_text(&["deadbeefdeadbeef"]),
            KeyKind::Hex {
                prefixed: false,
                digits: 16
            }
        );
        assert_eq!(detect_text(&["cafe", "face"]), KeyKind::Bytes);
        assert_eq!(
            detect_text(&["550e8400-e29b-41d4-A716-446655440000"]),
            KeyKind::Uuid
        );
        assert_eq!(
            detect_text(&[
                "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa",
                "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy"
            ]),
            KeyKind::Base58 { width: 25 }
        );
        assert_eq!(detect_text(&["alice", "bob"]), KeyKind::Bytes);
        assert_eq!(detect_text(&[]), KeyKind::Bytes);
        // Constant length is not a kind for text: a later longer name would be refused.
        assert_eq!(detect_text(&["alice", "carol"]), KeyKind::Bytes);
        // `0x` alone is not hexadecimal.
        assert_eq!(detect_text(&["0x", "0x"]), KeyKind::Bytes);
        assert_eq!(
            KeyKind::detect(
                IdColumnType::FixedBinary { width: 3 },
                [Key::Bytes(&[1, 2, 3])]
            ),
            KeyKind::Fixed { width: 3 }
        );
        assert_eq!(
            KeyKind::detect(IdColumnType::Binary, [Key::Bytes(&[1, 2, 3])]),
            KeyKind::Bytes
        );
        let int = IdColumnType::Int { bits: 64 };
        assert_eq!(KeyKind::detect(int, [Key::Int(-1)]), KeyKind::Integers);
    }

    /// One key of another form leaves the column as it is written; `0x` and `0X` are one form.
    #[test]
    fn a_kind_is_that_of_every_key_of_the_sample() {
        let mut keys: Vec<String> = (0..1000_u64)
            .map(|i| format!("{}{i:040x}", if i % 2 == 0 { "0x" } else { "0X" }))
            .collect();
        let of =
            |keys: &[String]| detect_text(&keys.iter().map(String::as_str).collect::<Vec<_>>());
        let kind = KeyKind::Hex {
            prefixed: true,
            digits: 40,
        };
        assert_eq!(of(&keys), kind);
        for other in ["0x", "", "zz"] {
            keys[500] = other.into();
            assert_eq!(of(&keys), KeyKind::Bytes, "{other:?}");
            assert!(!kind.accepts(IdColumnType::Utf8, Key::from(other)));
        }
    }

    #[test]
    fn hexadecimal_comes_back_lowercase_with_0x_and_matches_any_case() {
        let kind = KeyKind::Hex {
            prefixed: true,
            digits: 40,
        };
        let lower = ADDRESS.to_ascii_lowercase();
        assert_eq!(
            round_trip(kind, IdColumnType::Utf8, Key::from(ADDRESS)),
            OwnedKey::Text(lower.clone())
        );
        let upper_x = format!("0X{}", &ADDRESS[2..]);
        assert_eq!(
            round_trip(kind, IdColumnType::Utf8, Key::from(upper_x.as_str())),
            OwnedKey::Text(lower.clone())
        );
        let none = KeyKind::Hex {
            prefixed: false,
            digits: 3,
        };
        assert_eq!(
            round_trip(none, IdColumnType::Utf8, Key::from("aBc")),
            OwnedKey::Text("abc".into())
        );
        assert!(!kind.accepts(IdColumnType::Utf8, Key::from(&ADDRESS[2..])));
        assert!(!kind.accepts(IdColumnType::Utf8, Key::from("0x28c6…1d60")));
        // A non-digit anywhere, in the lone first digit of an odd count, or in either
        // half of a pair, is refused.
        for at in [2, 3, 20, 41] {
            let mut bad = lower.clone().into_bytes();
            for c in [b'g', b'G', b' ', b'/', b':', b'@', b'`', 0xC3] {
                bad[at] = c;
                assert!(
                    !kind.accepts(IdColumnType::Utf8, Key::Bytes(&bad)),
                    "{at} {c}"
                );
            }
        }
        assert!(!none.accepts(IdColumnType::Utf8, Key::from("gbc")));
        assert!(!none.accepts(IdColumnType::Utf8, Key::from("abg")));
    }

    #[test]
    fn integers_come_back_in_the_column_type() {
        let i64c = IdColumnType::Int { bits: 64 };
        let kind = KeyKind::Integers;
        for v in [i64::MIN, -1, 0, 1, i64::MAX] {
            assert_eq!(round_trip(kind, i64c, Key::Int(v)), OwnedKey::Int(v));
            assert_eq!(
                round_trip(kind, i64c, Key::from(v.to_string().as_str())),
                OwnedKey::Int(v)
            );
        }
        let u = IdColumnType::UInt { bits: 32 };
        assert_eq!(
            round_trip(kind, u, Key::UInt(u64::MAX)),
            OwnedKey::UInt(u64::MAX)
        );
        assert!(!kind.accepts(u, Key::Int(-1)));
        assert_eq!(
            round_trip(kind, IdColumnType::Utf8, Key::from("18446744073709551615")),
            OwnedKey::Text("18446744073709551615".into())
        );
        assert!(!kind.accepts(IdColumnType::Utf8, Key::from("18446744073709551616")));
        assert!(!kind.accepts(IdColumnType::Utf8, Key::from("-1")));
        assert!(!kind.accepts(i64c, Key::from("-0")));
        assert_eq!(dense_index(i64c, SIGN + 5), Some(5));
        assert_eq!(dense_index(i64c, SIGN - 1), None);
    }

    #[test]
    fn uuids_and_base58_round_trip() {
        assert_eq!(
            round_trip(
                KeyKind::Uuid,
                IdColumnType::Utf8,
                Key::from("550E8400-e29b-41d4-a716-446655440000")
            ),
            OwnedKey::Text("550e8400-e29b-41d4-a716-446655440000".into())
        );
        let b58 = KeyKind::Base58 { width: 25 };
        let addr = "1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfNa";
        assert_eq!(
            round_trip(b58, IdColumnType::Utf8, Key::from(addr)),
            OwnedKey::Text(addr.into())
        );
        assert!(!b58.accepts(
            IdColumnType::Utf8,
            Key::from("1A1zP1eP5QGefi2DMPTfTL5SLmv7DivfN0")
        ));
    }

    /// A long key is refused by its length, before the quadratic decoding.
    #[test]
    fn long_base58_text_is_refused_before_decoding() {
        let b58 = KeyKind::Base58 { width: 25 };
        let long = "2".repeat(200_000);
        assert!(!b58.accepts(IdColumnType::Utf8, Key::from(long.as_str())));
        assert_eq!(base58_max_len(25), 35);
        assert_eq!(base58_max_len(64), 88);
        // The bound is exact enough to accept the longest real encodings.
        for width in 1..=64 {
            let max = base58_encode(&vec![0xFF; width]).len();
            assert!(max <= base58_max_len(width), "{width}");
            assert!(base58_encode(&vec![0; width]).len() <= base58_max_len(width));
        }
        let huge = vec![b'a'; MAX_KEY_BYTES + 1];
        assert!(!KeyKind::Bytes.accepts(IdColumnType::Utf8, Key::Bytes(&huge)));
        assert!(KeyKind::Bytes.accepts(IdColumnType::Utf8, Key::Bytes(&huge[1..])));
    }

    #[test]
    fn kinds_encode_and_decode() {
        for kind in [
            KeyKind::Integers,
            KeyKind::Hex {
                prefixed: true,
                digits: 7,
            },
            KeyKind::Uuid,
            KeyKind::Base58 { width: 25 },
            KeyKind::Fixed { width: 64 },
            KeyKind::Bytes,
        ] {
            assert_eq!(KeyKind::decode(kind.encode()), Some(kind));
        }
        assert_eq!(KeyKind::decode([9, 0, 0, 0]), None);
        assert_eq!(KeyKind::decode([2, 1, 0, 0]), None);
        for column in [
            IdColumnType::Int { bits: 8 },
            IdColumnType::UInt { bits: 64 },
            IdColumnType::Utf8,
            IdColumnType::Binary,
            IdColumnType::FixedBinary { width: 20 },
        ] {
            assert_eq!(IdColumnType::decode(column.encode()), Some(column));
        }
        assert_eq!(IdColumnType::decode([1, 7]), None);
        assert_eq!(IdColumnType::decode([5, 0]), None);
    }

    proptest! {
        #![proptest_config(everygraph_oracle::strategies::config(256))]
        /// Sorted order of normalized bytes is numeric order for integers.
        #[test]
        fn integer_codes_preserve_order(a in any::<i64>(), b in any::<i64>()) {
            let c = IdColumnType::Int { bits: 64 };
            let (x, y) = (int_code(c, Key::Int(a)).unwrap(), int_code(c, Key::Int(b)).unwrap());
            prop_assert_eq!(a.cmp(&b), x.cmp(&y));
        }

        #[test]
        fn base58_is_a_bijection(bytes in proptest::collection::vec(any::<u8>(), 0..40)) {
            prop_assert_eq!(base58_decode(&base58_encode(&bytes)), Some(bytes));
        }

        #[test]
        fn hex_round_trips_and_ignores_case(bytes in proptest::collection::vec(any::<u8>(), 1..32), upper in any::<bool>()) {
            let mut text = String::from("0x");
            for b in &bytes { text.push_str(&format!("{b:02x}")); }
            let digits = u8::try_from(bytes.len() * 2).unwrap();
            let kind = KeyKind::Hex { prefixed: true, digits };
            let input = if upper { text.to_ascii_uppercase() } else { text.clone() };
            prop_assert_eq!(round_trip(kind, IdColumnType::Utf8, Key::from(input.as_str())), OwnedKey::Text(text));
        }
    }
}
