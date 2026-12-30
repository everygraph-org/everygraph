// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The parameters of an operation, and the values of a call.

use std::fmt;
use std::marker::PhantomData;

use super::Shown;
use super::nodes::NodeList;

/// The value of a parameter.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// No value: an optional parameter left out.
    Unset,
    /// A flag.
    Bool(bool),
    /// A count.
    Count(u32),
    /// A signed 64-bit integer.
    Int(i64),
    /// A real number.
    Real(f64),
    /// A node, by its dense id.
    Node(u32),
    /// Nodes, by their dense ids.
    Nodes(NodeList),
    /// One of the parameter's choices.
    Choice(&'static str),
    /// A name chosen by the caller: a column of the edges.
    Text(String),
}

/// The type of a parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// [`Value::Bool`].
    Bool,
    /// [`Value::Count`].
    Count,
    /// [`Value::Int`].
    Int,
    /// [`Value::Real`].
    Real,
    /// [`Value::Node`].
    Node,
    /// [`Value::Nodes`].
    Nodes,
    /// [`Value::Choice`], one of these.
    Choice(&'static [&'static str]),
    /// [`Value::Text`]: the name of an edge property of the graph, whose values the call
    /// reads as one weight per entry ([`Representation::Property`]).
    ///
    /// [`Representation::Property`]: super::Representation::Property
    Property,
}

/// A value an entry declares: a default, a lighter value, the value a key leaves out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Literal {
    /// [`Value::Unset`].
    Unset,
    /// [`Value::Bool`].
    Bool(bool),
    /// [`Value::Count`].
    Count(u32),
    /// [`Value::Int`].
    Int(i64),
    /// [`Value::Real`].
    Real(f64),
    /// [`Value::Choice`].
    Choice(&'static str),
}

impl From<Literal> for Value {
    fn from(l: Literal) -> Self {
        match l {
            Literal::Unset => Self::Unset,
            Literal::Bool(b) => Self::Bool(b),
            Literal::Count(x) => Self::Count(x),
            Literal::Int(x) => Self::Int(x),
            Literal::Real(x) => Self::Real(x),
            Literal::Choice(c) => Self::Choice(c),
        }
    }
}

/// The values a number parameter takes, both ends included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Range {
    /// Of a [`Type::Count`] or a [`Type::Int`].
    Whole(i64, i64),
    /// Of a [`Type::Real`]; NaN is never in it.
    Real(f64, f64),
}

impl Range {
    /// Every whole number from `least`.
    #[must_use]
    pub const fn at_least(least: i64) -> Self {
        Self::Whole(least, i64::MAX)
    }

    /// Whether `value` is in it. A range has its parameter's type ([`Param::range`]),
    /// and a value of another type is refused before this check; `Unset` has no range.
    pub(super) fn holds(self, value: &Value) -> bool {
        match (self, value) {
            (Self::Whole(a, b), Value::Count(x)) => (a..=b).contains(&i64::from(*x)),
            (Self::Whole(a, b), Value::Int(x)) => (a..=b).contains(x),
            (Self::Real(a, b), Value::Real(x)) => (a..=b).contains(x),
            _ => true,
        }
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Whole(a, i64::MAX) => write!(f, "at least {a}"),
            Self::Whole(i64::MIN, b) => write!(f, "at most {b}"),
            Self::Whole(a, b) => write!(f, "between {a} and {b}"),
            Self::Real(a, b) if b == f64::INFINITY => write!(f, "at least {a}"),
            Self::Real(a, b) if a == f64::NEG_INFINITY => write!(f, "at most {b}"),
            Self::Real(a, b) => write!(f, "between {a} and {b}"),
        }
    }
}

/// A parameter of an operation. The constructors give the defaults: no lighter value, any
/// value of its type.
#[derive(Clone, Copy, Debug)]
pub struct Param {
    /// The name, as Python spells it (`docs/api-sketch.md` § 3.2).
    pub name: &'static str,
    /// Its type.
    pub ty: Type,
    /// The value when a call gives none; `None`: every call gives it.
    pub default: Option<Literal>,
    /// One line for help and docstrings.
    pub doc: &'static str,
    /// A value that needs less memory, and what it gives up: a refusal offers it when it
    /// fits (P-15). It is never chosen for the caller (ADR 0014).
    pub lighter: Option<(Literal, &'static str)>,
    /// The values it takes, when not every value of its type.
    pub range: Option<Range>,
    /// Whether it is the `weight` of a pair, which takes the name of a column of the edges
    /// too, as [`Value::Text`] ([`Param::weight`]).
    pub column: bool,
    /// Whether it bounds how an iteration settles ([`Param::contracts`]).
    pub contraction: bool,
}

impl Param {
    const fn new(
        name: &'static str,
        ty: Type,
        default: Option<Literal>,
        doc: &'static str,
    ) -> Self {
        Self {
            name,
            ty,
            default,
            doc,
            lighter: None,
            range: None,
            column: false,
            contraction: false,
        }
    }

    /// A flag, `default` when a call does not give it.
    #[must_use]
    pub const fn flag(name: &'static str, default: bool, doc: &'static str) -> Self {
        Self::new(name, Type::Bool, Some(Literal::Bool(default)), doc)
    }

    /// A count.
    #[must_use]
    pub const fn count(name: &'static str, default: u32, doc: &'static str) -> Self {
        Self::new(name, Type::Count, Some(Literal::Count(default)), doc)
    }

    /// A count that a call may leave unset.
    #[must_use]
    pub(crate) const fn maybe_count(name: &'static str, doc: &'static str) -> Self {
        Self::new(name, Type::Count, Some(Literal::Unset), doc)
    }

    /// A signed integer.
    #[must_use]
    pub const fn int(name: &'static str, default: i64, doc: &'static str) -> Self {
        Self::new(name, Type::Int, Some(Literal::Int(default)), doc)
    }

    /// A real number.
    #[must_use]
    pub const fn real(name: &'static str, default: f64, doc: &'static str) -> Self {
        Self::new(name, Type::Real, Some(Literal::Real(default)), doc)
    }

    /// A node that every call gives.
    #[must_use]
    pub const fn node(name: &'static str, doc: &'static str) -> Self {
        Self::new(name, Type::Node, None, doc)
    }

    /// One node or many, which every call gives: [`Value::Node`] or [`Value::Nodes`].
    #[must_use]
    pub const fn asked(name: &'static str, doc: &'static str) -> Self {
        Self::new(name, Type::Nodes, None, doc)
    }

    /// A count that every call gives.
    #[must_use]
    pub const fn required_count(name: &'static str, doc: &'static str) -> Self {
        Self::new(name, Type::Count, None, doc)
    }

    /// Nodes that a call may leave unset.
    #[must_use]
    pub const fn nodes(name: &'static str, doc: &'static str) -> Self {
        Self::new(name, Type::Nodes, Some(Literal::Unset), doc)
    }

    /// One of `choices`.
    #[must_use]
    pub const fn choice(
        name: &'static str,
        choices: &'static [&'static str],
        default: &'static str,
        doc: &'static str,
    ) -> Self {
        Self::new(
            name,
            Type::Choice(choices),
            Some(Literal::Choice(default)),
            doc,
        )
    }

    /// The parameter `weight`, of a pair (`docs/spec/graph-semantics.md` § 4.1): `pairs`,
    /// every pair weighs 1; `edges`, its number of edges; or the name
    /// of a numeric column of the edges, its sum over the pair. [`kind::Weight`] reads it.
    #[must_use]
    pub const fn weight(doc: &'static str) -> Self {
        Self {
            column: true,
            ..Self::choice("weight", &["pairs", "edges"], "pairs", doc)
        }
    }

    /// The parameter `weight` of an operation whose result has more with a column of the
    /// edges, and is the same for `pairs` as for `edges`: only `pairs`, and the column.
    #[must_use]
    pub const fn weight_column(doc: &'static str) -> Self {
        Self {
            ty: Type::Choice(&["pairs"]),
            ..Self::weight(doc)
        }
    }

    /// The value of this `weight` when a user gives none (`docs/api-sketch.md` § 2.4): the
    /// weight column that the graph `declared`; without one, the edges of a pair, where it
    /// takes them.
    #[must_use]
    pub fn weight_of(&self, declared: Option<&str>) -> Value {
        match (declared, self.ty) {
            (Some(name), _) => Value::Text(name.to_owned()),
            (None, Type::Choice(choices)) if choices.contains(&"edges") => Value::Choice("edges"),
            (None, _) => Value::Choice("pairs"),
        }
    }

    /// `value`, one that it takes, as the key of a stored result and a plan's document
    /// write it: a real number as Rust's `{}` does, a node by its number, nodes by their
    /// count and their digest, and a column in place of a choice as `column NAME`, so that a
    /// column named as a choice has a key of its own. `None` for one that is not set.
    #[must_use]
    pub fn text(&self, value: &Value) -> Option<String> {
        Some(match value {
            Value::Unset => return None,
            Value::Bool(b) => b.to_string(),
            Value::Count(x) | Value::Node(x) => x.to_string(),
            Value::Int(x) => x.to_string(),
            Value::Real(x) => x.to_string(),
            Value::Nodes(v) => digest(v),
            Value::Choice(c) => (*c).to_owned(),
            Value::Text(name) if self.column => format!("column {name}"),
            Value::Text(name) => name.clone(),
        })
    }

    /// An edge property, which a call may leave unset: every entry weighs 1.
    #[must_use]
    pub const fn property(name: &'static str, doc: &'static str) -> Self {
        Self::new(name, Type::Property, Some(Literal::Unset), doc)
    }

    /// The same, a real from 0 to 1 by which the operation's iteration contracts: with a value
    /// `d` below 1, on every graph and with every other parameter, the sum of the absolute
    /// changes of its values is at most 2 after the first iteration, and at most `d` times
    /// that of the iteration before after each other. So an iteration `k` with
    /// `2 d^(k - 1)` below the tolerance is enough; with 1 there may be none.
    #[must_use]
    pub const fn contracts(self) -> Self {
        Self {
            contraction: true,
            ..self
        }
    }

    /// The same, taking only the values of `range`.
    ///
    /// # Panics
    ///
    /// When `range` is of another type than the parameter, or its default is outside
    /// it: in a static, the crate does not compile.
    ///
    /// ```compile_fail
    /// use everygraph_kernels::operation::{Param, Range};
    /// static P: Param = Param::count("n", 1, "").range(Range::Real(0.0, 1.0));
    /// ```
    ///
    /// ```compile_fail
    /// use everygraph_kernels::operation::{Param, Range};
    /// static P: Param = Param::real("d", 1.5, "").range(Range::Real(0.0, 1.0));
    /// ```
    #[must_use]
    pub const fn range(self, range: Range) -> Self {
        let typed = matches!(
            (self.ty, range),
            (Type::Count | Type::Int, Range::Whole(..)) | (Type::Real, Range::Real(..))
        );
        assert!(typed, "a range of another type than its parameter");
        let inside = match (self.default, range) {
            (Some(Literal::Count(x)), Range::Whole(a, b)) => a <= x as i64 && x as i64 <= b,
            (Some(Literal::Int(x)), Range::Whole(a, b)) => a <= x && x <= b,
            (Some(Literal::Real(x)), Range::Real(a, b)) => a <= x && x <= b,
            _ => true,
        };
        assert!(inside, "a default outside its range");
        Self {
            range: Some(range),
            ..self
        }
    }

    /// The same, with a `value` that needs less memory and what it gives up.
    #[must_use]
    pub const fn lighter(self, value: Literal, why: &'static str) -> Self {
        Self {
            lighter: Some((value, why)),
            ..self
        }
    }

    /// Whether `value` is of its type, and one of its choices.
    pub(super) fn takes(&self, value: &Value) -> bool {
        match (self.ty, value) {
            (_, Value::Unset) => self.default == Some(Literal::Unset),
            (Type::Nodes, Value::Node(_)) => self.default.is_none(),
            (Type::Bool, Value::Bool(_))
            | (Type::Count, Value::Count(_))
            | (Type::Int, Value::Int(_))
            | (Type::Real, Value::Real(_))
            | (Type::Node, Value::Node(_))
            | (Type::Nodes, Value::Nodes(_))
            | (Type::Property, Value::Text(_)) => true,
            (Type::Choice(choices), Value::Choice(c)) => choices.contains(c),
            (Type::Choice(_), Value::Text(_)) => self.column,
            _ => false,
        }
    }
}

/// Why a call's parameters were not taken.
#[derive(Clone, Debug, PartialEq)]
pub enum ArgError {
    /// The operation has no parameter of this name.
    Unknown(String),
    /// The parameter has no default, and the call gave none.
    Missing(&'static str),
    /// The value is not of the parameter's type, or not one of its choices.
    Type(&'static str),
    /// The value is outside the parameter's range.
    Range {
        /// The parameter.
        name: &'static str,
        /// The value given.
        value: Value,
        /// Its range.
        range: Range,
    },
}

impl fmt::Display for ArgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(name) => write!(f, "no parameter {name}"),
            Self::Missing(name) => write!(f, "{name} is required"),
            Self::Type(name) => write!(f, "{name} has a value of another type"),
            Self::Range { name, value, range } => {
                let value = match value {
                    Value::Count(x) => x.to_string(),
                    Value::Int(x) => x.to_string(),
                    Value::Real(x) => x.to_string(),
                    other => format!("{other:?}"),
                };
                write!(f, "{name} must be {range}, not {value}")
            }
        }
    }
}

impl std::error::Error for ArgError {}

/// What a kernel reads a parameter as ([`Arg`]).
pub trait Kind {
    /// The type and the default the parameter must have.
    const WANTS: Wants;
    /// What the kernel gets.
    type Out<'a>;
    /// The value `value` of a parameter that [`WANTS`](Self::WANTS) says, as the kernel
    /// gets it; `None` for a value of another type, which [`Entry::call`] never keeps.
    ///
    /// [`Entry::call`]: super::Entry::call
    fn read(value: &Value) -> Option<Self::Out<'_>>;
}

/// The parameter a [`Kind`] reads: its type, whether a call may leave it unset, and
/// whether it takes the name of a column ([`Param::column`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wants {
    ty: Type,
    unset: bool,
    column: bool,
}

/// What a call weighs a pair by, as a [`Param::weight`] says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight<'a> {
    /// Every pair weighs 1.
    Pairs,
    /// Its number of edges.
    Edges,
    /// The sum of this column over its edges.
    Column(&'a str),
}

/// The nodes that a call asks about, as a [`Param::asked`] says them. An answer about many has
/// a column for them, also when they are one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked<'a> {
    /// One.
    One(u32),
    /// Many, in this order; [`Asked::UNKNOWN`] stands for one that the graph does not have.
    Many(&'a [u32]),
}

impl Asked<'_> {
    /// The id that no node has: a graph has at most `u32::MAX` nodes.
    pub const UNKNOWN: u32 = u32::MAX;

    /// The nodes that the graph has or does not have, in their order.
    #[must_use]
    pub fn nodes(&self) -> &[u32] {
        match self {
            Self::One(node) => std::slice::from_ref(node),
            Self::Many(nodes) => nodes,
        }
    }
}

/// The kinds of [`Arg`].
pub mod kind {
    use super::{Kind, Type, Value, Wants};

    /// The weight of a pair ([`Param::weight`](super::Param::weight)).
    #[derive(Clone, Copy, Debug)]
    pub struct Weight;

    impl Kind for Weight {
        const WANTS: Wants = Wants {
            ty: Type::Choice(&[]),
            unset: false,
            column: true,
        };
        type Out<'a> = super::Weight<'a>;
        fn read(value: &Value) -> Option<Self::Out<'_>> {
            match value {
                Value::Choice("pairs") => Some(super::Weight::Pairs),
                Value::Choice("edges") => Some(super::Weight::Edges),
                Value::Text(name) => Some(super::Weight::Column(name)),
                _ => None,
            }
        }
    }

    macro_rules! kind {
        ($(#[$doc:meta])* $name:ident, $ty:expr, $unset:expr, $out:ty, |$v:ident| $read:expr) => {
            $(#[$doc])*
            #[derive(Clone, Copy, Debug)]
            pub struct $name;

            impl Kind for $name {
                const WANTS: Wants = Wants { ty: $ty, unset: $unset, column: false };
                type Out<'a> = $out;
                fn read($v: &Value) -> Option<Self::Out<'_>> {
                    $read
                }
            }
        };
    }

    kind!(
        /// A flag.
        Flag,
        Type::Bool,
        false,
        bool,
        |v| if let Value::Bool(b) = v {
            Some(*b)
        } else {
            None
        }
    );
    kind!(
        /// A count that every call has.
        Count,
        Type::Count,
        false,
        u32,
        |v| if let Value::Count(x) = v {
            Some(*x)
        } else {
            None
        }
    );
    kind!(
        /// A count that a call may leave unset.
        MaybeCount,
        Type::Count,
        true,
        Option<u32>,
        |v| match v {
            Value::Count(x) => Some(Some(*x)),
            Value::Unset => Some(None),
            _ => None,
        }
    );
    kind!(
        /// A signed integer.
        Int,
        Type::Int,
        false,
        i64,
        |v| if let Value::Int(x) = v {
            Some(*x)
        } else {
            None
        }
    );
    kind!(
        /// A real number.
        Real,
        Type::Real,
        false,
        f64,
        |v| if let Value::Real(x) = v {
            Some(*x)
        } else {
            None
        }
    );
    kind!(
        /// A node that every call gives.
        Node,
        Type::Node,
        false,
        u32,
        |v| if let Value::Node(x) = v {
            Some(*x)
        } else {
            None
        }
    );
    kind!(
        /// Nodes that a call may leave unset.
        Nodes,
        Type::Nodes,
        true,
        Option<&'a [u32]>,
        |v| match v {
            Value::Nodes(x) => Some(Some(&**x)),
            Value::Unset => Some(None),
            _ => None,
        }
    );
    kind!(
        /// One node or many ([`Param::asked`](super::Param::asked)).
        Asked,
        Type::Nodes,
        false,
        super::Asked<'a>,
        |v| match v {
            Value::Node(x) => Some(super::Asked::One(*x)),
            Value::Nodes(x) => Some(super::Asked::Many(x)),
            _ => None,
        }
    );
    kind!(
        /// One of the choices.
        Choice,
        Type::Choice(&[]),
        false,
        &'static str,
        |v| if let Value::Choice(c) = v {
            Some(*c)
        } else {
            None
        }
    );
    kind!(
        /// An edge property that a call may leave unset.
        Property,
        Type::Property,
        true,
        Option<&'a str>,
        |v| match v {
            Value::Text(x) => Some(Some(x.as_str())),
            Value::Unset => Some(None),
            _ => None,
        }
    );
}

/// A parameter of an entry as its kernel reads it: its place in the entry's list. It is
/// made in a constant, so that a name the list does not have, or a parameter of another
/// type, fails to compile:
///
/// ```
/// use everygraph_kernels::operation::{Arg, Param, kind};
/// static PARAMS: [Param; 1] = [Param::real("damping", 0.85, "")];
/// const DAMPING: Arg<kind::Real> = Arg::new(&PARAMS, "damping");
/// ```
///
/// ```compile_fail
/// use everygraph_kernels::operation::{Arg, Param, kind};
/// static PARAMS: [Param; 1] = [Param::real("damping", 0.85, "")];
/// const DAMPING: Arg<kind::Real> = Arg::new(&PARAMS, "dampnig");
/// ```
///
/// ```compile_fail
/// use everygraph_kernels::operation::{Arg, Param, kind};
/// static PARAMS: [Param; 1] = [Param::real("damping", 0.85, "")];
/// const DAMPING: Arg<kind::Count> = Arg::new(&PARAMS, "damping");
/// ```
#[derive(Debug)]
pub struct Arg<K> {
    index: usize,
    kind: PhantomData<K>,
}

impl<K> Clone for Arg<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Arg<K> {}

impl<K: Kind> Arg<K> {
    /// The parameter `name` of `params`.
    ///
    /// # Panics
    ///
    /// When `params` has no parameter `name` that `K` reads: in a constant, the crate
    /// does not compile.
    #[must_use]
    pub const fn new(params: &[Param], name: &str) -> Self {
        let mut i = 0;
        while i < params.len() {
            if same(params[i].name, name) {
                assert!(wants(K::WANTS, &params[i]), "a parameter of another type");
                return Self {
                    index: i,
                    kind: PhantomData,
                };
            }
            i += 1;
        }
        panic!("no parameter of this name")
    }
}

pub(super) const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `p` is a parameter that `w` reads.
const fn wants(w: Wants, p: &Param) -> bool {
    let unset = matches!(p.default, Some(Literal::Unset));
    let ty = matches!(
        (w.ty, p.ty),
        (Type::Bool, Type::Bool)
            | (Type::Count, Type::Count)
            | (Type::Int, Type::Int)
            | (Type::Real, Type::Real)
            | (Type::Node, Type::Node)
            | (Type::Nodes, Type::Nodes)
            | (Type::Choice(_), Type::Choice(_))
            | (Type::Property, Type::Property)
    );
    ty && unset == w.unset && p.column == w.column
}

/// Nodes as a key holds them: their count, and the first 128 bits of the BLAKE3 hash of
/// their ids in order, each 4 bytes little-endian, in hexadecimal.
fn digest(nodes: &[u32]) -> String {
    let mut hasher = blake3::Hasher::new();
    for v in nodes {
        hasher.update(&v.to_le_bytes());
    }
    let hex = everygraph_core::hex(&hasher.finalize().as_bytes()[..16]);
    format!("{} nodes {hex}", nodes.len())
}

/// The parameters of a call, each with its value, in the order of the entry's list.
#[derive(Clone, Debug)]
pub struct Args {
    pub(super) params: &'static [Param],
    pub(super) values: Vec<Value>,
    /// The rows that the caller of a query shows.
    pub(super) shown: Option<Shown>,
}

impl Args {
    /// Those of no parameter: of the build of a representation that an entry declares.
    pub const NONE: Self = Self {
        params: &[],
        values: Vec::new(),
        shown: None,
    };

    /// The rows that the caller of a query shows, when it does not take them all.
    #[must_use]
    pub const fn shown(&self) -> Option<Shown> {
        self.shown
    }

    /// The value of `arg`.
    ///
    /// # Panics
    ///
    /// If `arg` is of another entry's list: its value may be of another type.
    #[must_use]
    pub fn get<K: Kind>(&self, arg: Arg<K>) -> K::Out<'_> {
        K::read(&self.values[arg.index]).expect("an argument of this entry")
    }

    /// The value of the parameter `name`, if the entry has one.
    #[must_use]
    pub fn value(&self, name: &str) -> Option<&Value> {
        let i = self.params.iter().position(|p| p.name == name)?;
        Some(&self.values[i])
    }

    /// The column of the edges that a parameter names: the one of
    /// [`Representation::Property`].
    ///
    /// [`Representation::Property`]: super::Representation::Property
    #[must_use]
    pub fn column(&self) -> Option<&str> {
        self.values.iter().find_map(|v| match v {
            Value::Text(name) => Some(name.as_str()),
            _ => None,
        })
    }

    /// Bytes that its lists of nodes hold of their budget.
    #[must_use]
    pub fn nodes_bytes(&self) -> u64 {
        let bytes = |v: &Value| match v {
            Value::Nodes(nodes) => nodes.bytes(),
            _ => 0,
        };
        self.values.iter().map(bytes).sum()
    }

    /// The nodes that it names, alone or in a list, in their order.
    pub fn given(&self) -> impl Iterator<Item = u32> + '_ {
        self.values
            .iter()
            .flat_map(|v| match v {
                Value::Node(node) => std::slice::from_ref(node),
                Value::Nodes(nodes) => nodes,
                _ => &[],
            })
            .copied()
    }

    /// Each parameter with its value.
    pub fn iter(&self) -> impl Iterator<Item = (&'static Param, &Value)> {
        self.params.iter().zip(&self.values)
    }
}
