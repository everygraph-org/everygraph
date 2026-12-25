// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The entry of an operation, its result, and its calls.

use std::fmt;

use everygraph_core::Memory;

use super::param::same;
use super::{
    ArgError, Args, Capabilities, Category, Counts, DETERMINISTIC, KernelInput, KernelRunner,
    KernelSource, Key, Needs, Output, Own, Param, Representation, Schema, Type, Unsupported, Value,
    Work,
};
use crate::edge_map::Error;

/// The graph a call's result and needs depend on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    /// Whether the graph is directed.
    pub directed: bool,
    /// Whether the run reads its in-lists.
    pub in_lists: bool,
}

/// The result of an entry's calls.
#[derive(Clone, Copy, Debug)]
pub enum Returns {
    /// The same for every call.
    Fixed(Schema),
    /// By the call and the graph.
    Of(fn(&Args, Shape) -> Schema),
}
/// An operation, declared once beside its kernel (ADR 0032). [`Entry::new`] gives the
/// defaults: version 1, no parameter, experimental, the out-lists alone.
#[derive(Clone, Copy)]
pub struct Entry {
    /// The name (`docs/api-sketch.md` § 3.2): `g.NAME()`, `everygraph run NAME`.
    pub name: &'static str,
    /// The flag that selects this entry among the entries of its name, `None` for the
    /// entry a call without it reaches: `components(strong=True)` is the entry of strong
    /// components. The flag enters the key of its results.
    pub flag: Option<&'static str>,
    /// The version of its algorithm: a stored result of another version is not served.
    pub version: u32,
    /// One line for help and docstrings.
    pub doc: &'static str,
    /// What it computes.
    pub category: Category,
    /// Its parameters, in the order a key and a plan list them.
    pub params: &'static [Param],
    /// What it can do.
    pub sheet: Capabilities,
    /// Its result.
    pub returns: Returns,
    /// What it reads of a graph that is directed or not; the reason it cannot run on it.
    pub needs: fn(&Args, bool) -> Result<Needs, Unsupported>,
    /// Its counted work on a graph of these counts.
    pub work: fn(&Args, &Counts) -> Work,
    /// The lists its kernel counts before its [`Checkpoint`], in words for `explain` and
    /// for a refusal there (`the forward lists`); `None` when it has none. Such a kernel
    /// counts first, holding only its exact holders, and says what the others will hold
    /// before it reserves them. A call of such an entry is admitted when its least
    /// memory fits, and decided at the checkpoint.
    ///
    /// [`Checkpoint`]: super::Checkpoint
    pub checkpoint: Option<&'static str>,
    /// Its [`Type::Nodes`] parameter that selects the rows of its result: the rows of
    /// those nodes, in that order. It does not change what the kernel computes, so it
    /// is not in the key of a stored result.
    pub rows: Option<&'static str>,
    /// The column that ranks the rows a person asks to see first, the largest first;
    /// `None`: the last one that is not of nodes.
    pub ranked_by: Option<&'static str>,
    /// Its kernel.
    pub kernel: &'static dyn KernelRunner,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("name", &self.name)
            .field("flag", &self.flag)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl Entry {
    /// The operation `name` of `category`, described by `doc`, whose calls return what
    /// `returns` says, counted by `work` and run by `kernel`.
    #[must_use]
    pub const fn new(
        name: &'static str,
        category: Category,
        doc: &'static str,
        returns: Returns,
        work: fn(&Args, &Counts) -> Work,
        kernel: &'static dyn KernelRunner,
    ) -> Self {
        Self {
            name,
            flag: None,
            version: 1,
            doc,
            category,
            params: &[],
            sheet: Capabilities::EXPERIMENTAL,
            returns,
            needs: |_, _| Ok(Needs::OUT),
            work,
            checkpoint: None,
            rows: None,
            ranked_by: None,
            kernel,
        }
    }

    /// The same, its first rows ranked by `column`.
    #[must_use]
    pub const fn ranked_by(self, column: &'static str) -> Self {
        Self {
            ranked_by: Some(column),
            ..self
        }
    }

    /// The same, with `params`.
    #[must_use]
    pub const fn params(self, params: &'static [Param]) -> Self {
        Self { params, ..self }
    }

    /// The same, with `sheet`.
    #[must_use]
    pub const fn sheet(self, sheet: Capabilities) -> Self {
        Self { sheet, ..self }
    }

    /// The same, selected by `flag` among the entries of its name.
    #[must_use]
    pub const fn flag(self, flag: &'static str) -> Self {
        Self {
            flag: Some(flag),
            ..self
        }
    }

    /// The same, reading what `needs` says.
    #[must_use]
    pub const fn needs(self, needs: fn(&Args, bool) -> Result<Needs, Unsupported>) -> Self {
        Self { needs, ..self }
    }

    /// The same, whose result's rows its parameter `param`, of [`Type::Nodes`],
    /// selects.
    ///
    /// # Panics
    ///
    /// When it has no such parameter: in a static, the crate does not compile.
    #[must_use]
    pub const fn rows(self, param: &'static str) -> Self {
        let mut i = 0;
        while i < self.params.len() {
            let p = &self.params[i];
            if same(p.name, param) && matches!(p.ty, Type::Nodes) {
                return Self {
                    rows: Some(param),
                    ..self
                };
            }
            i += 1;
        }
        panic!("the rows of a parameter it does not have");
    }

    /// The same, whose kernel has a [`Checkpoint`] and counts the lists `counts` before
    /// it.
    ///
    /// [`Checkpoint`]: super::Checkpoint
    #[must_use]
    pub const fn checkpoint(self, counts: &'static str) -> Self {
        Self {
            checkpoint: Some(counts),
            ..self
        }
    }

    /// A call of this operation with the values `given` by name, the others at their
    /// defaults: each value of its parameter's type, and one of its choices or in its
    /// range.
    ///
    /// # Errors
    ///
    /// [`ArgError`] for a name it does not have, a value of another type or choice or
    /// outside its range, or a parameter without a default that is not given.
    pub fn call<'n>(
        &'static self,
        given: impl IntoIterator<Item = (&'n str, Value)>,
    ) -> Result<Call, ArgError> {
        let mut values: Vec<Option<Value>> = self
            .params
            .iter()
            .map(|p| p.default.map(Value::from))
            .collect();
        for (name, value) in given {
            let i = self
                .params
                .iter()
                .position(|p| p.name == name)
                .ok_or_else(|| ArgError::Unknown(name.to_owned()))?;
            let p = &self.params[i];
            if !p.takes(&value) {
                return Err(ArgError::Type(p.name));
            }
            if let Some(range) = p.range.filter(|r| !r.holds(&value)) {
                return Err(ArgError::Range {
                    name: p.name,
                    value,
                    range,
                });
            }
            values[i] = Some(value);
        }
        let values = values
            .into_iter()
            .zip(self.params)
            .map(|(v, p)| v.ok_or(ArgError::Missing(p.name)))
            .collect::<Result<_, _>>()?;
        Ok(Call {
            entry: self,
            args: Args {
                params: self.params,
                values,
            },
        })
    }

    /// Its calls with every choice of every choice parameter and both values of every
    /// flag, the other parameters at their defaults, and a parameter without a default at
    /// the node `node`: what the determinism grid and the bound checks run.
    #[must_use]
    pub fn variants(&'static self, node: u32) -> Vec<Call> {
        let mut calls: Vec<Vec<(&str, Value)>> = vec![Vec::new()];
        for p in self.params {
            let values: Vec<Value> = match p.ty {
                Type::Choice(choices) => choices.iter().map(|c| Value::Choice(c)).collect(),
                Type::Bool => vec![Value::Bool(false), Value::Bool(true)],
                Type::Node if p.default.is_none() => vec![Value::Node(node)],
                _ => continue,
            };
            calls = calls
                .into_iter()
                .flat_map(|given| {
                    values.iter().map(move |v| {
                        let mut given = given.clone();
                        given.push((p.name, v.clone()));
                        given
                    })
                })
                .collect();
        }
        calls
            .into_iter()
            .filter_map(|given| self.call(given).ok())
            .collect()
    }
}

/// An operation with the value of each of its parameters, each checked.
#[derive(Clone, Debug)]
pub struct Call {
    entry: &'static Entry,
    args: Args,
}

impl Call {
    /// The operation.
    #[must_use]
    pub fn entry(&self) -> &'static Entry {
        self.entry
    }

    /// Its name.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.entry.name
    }

    /// The values of its parameters.
    #[must_use]
    pub fn args(&self) -> &Args {
        &self.args
    }

    /// The same call with `name` set to `value`.
    ///
    /// # Errors
    ///
    /// As [`Entry::call`].
    pub fn with(&self, name: &str, value: Value) -> Result<Self, ArgError> {
        let given = self
            .args
            .iter()
            .filter(|(p, _)| p.name != name)
            .map(|(p, v)| (p.name, v.clone()));
        self.entry.call(given.chain([(name, value)]))
    }

    /// Every parameter that enters the key of a stored result, with its value as the key
    /// holds it (`docs/spec/eg-container.md` § 6): the entry's flag first, then its
    /// parameters but the one that selects its rows ([`Entry::rows`]); a real number as
    /// Rust's `{}` writes it, a node by its number, nodes by their count and their
    /// digest, a column that a parameter takes in place of a choice as `column NAME`, so
    /// that a column named as a choice has a key of its own.
    #[must_use]
    pub fn parameters(&self) -> Vec<(&'static str, String)> {
        self.written(|p, v| !matches!(p.key, Key::Unless(at) if Value::from(at) == *v))
    }

    /// [`parameters`](Self::parameters), with those that have the value which a key leaves
    /// out.
    #[must_use]
    pub fn all_parameters(&self) -> Vec<(&'static str, String)> {
        self.written(|_, _| true)
    }

    fn written(&self, with: impl Fn(&Param, &Value) -> bool) -> Vec<(&'static str, String)> {
        let flag = self.entry.flag.map(|f| (f, true.to_string()));
        let params = self
            .args
            .iter()
            .filter(|(p, v)| with(p, v))
            .filter(|(p, _)| self.entry.rows != Some(p.name))
            .filter_map(|(p, v)| {
                let text = match v {
                    Value::Unset => return None,
                    Value::Bool(b) => b.to_string(),
                    Value::Count(x) | Value::Node(x) => x.to_string(),
                    Value::Int(x) => x.to_string(),
                    Value::Real(x) => x.to_string(),
                    Value::Nodes(v) => digest(v),
                    Value::Choice(c) => (*c).to_owned(),
                    Value::Text(name) if p.column => format!("{COLUMN}{name}"),
                    Value::Text(name) => name.clone(),
                };
                Some((p.name, text))
            });
        flag.into_iter().chain(params).collect()
    }

    /// Its result on a graph of `shape`.
    #[must_use]
    pub fn result(&self, shape: Shape) -> Schema {
        match self.entry.returns {
            Returns::Fixed(schema) => schema,
            Returns::Of(result) => result(&self.args, shape),
        }
    }

    /// What it reads of a graph that is `directed` or not; the reason it cannot run on
    /// one.
    ///
    /// # Errors
    ///
    /// The reason.
    pub fn needs(&self, directed: bool) -> Result<Needs, Unsupported> {
        (self.entry.needs)(&self.args, directed)
    }

    /// What its result says that a pair weighs (`docs/spec/graph-semantics.md` § 4.1): the
    /// name of a column, `edges` for its number of edges, or `None` when every pair weighs
    /// 1.
    #[must_use]
    pub fn weight(&self) -> Option<&str> {
        let counts = |directed| {
            let needs = self.needs(directed);
            needs.is_ok_and(|n| n.reads(Representation::Events))
        };
        let edges = (counts(false) || counts(true)).then_some("edges");
        self.args.column().or(edges)
    }

    /// Whether it gives the same bits at any thread count, chunking and source: its
    /// entry does, and it does not set [`DETERMINISTIC`] to false.
    #[must_use]
    pub fn deterministic(&self) -> bool {
        self.entry.sheet.deterministic
            && self.args.value(DETERMINISTIC) != Some(&Value::Bool(false))
    }

    /// Its counted work on a graph of `counts`.
    #[must_use]
    pub fn work(&self, counts: &Counts) -> Work {
        (self.entry.work)(&self.args, counts)
    }

    /// Runs its kernel on `lanes`, as [`Kernel::run`]. The representations that its entry
    /// declares are built from them first, for this call alone.
    ///
    /// # Errors
    ///
    /// The kernel's and the builds'.
    ///
    /// [`Kernel::run`]: super::Kernel::run
    pub fn run<S: KernelSource>(
        &self,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<Output, Error> {
        let needs = self.needs(lanes.directed).unwrap_or(Needs::OUT);
        let mut own = Vec::new();
        for &d in needs.declared() {
            let (value, _) = S::run(d.build, &Args::NONE, lanes, memory)?;
            own.push(Own::alone(d, value));
        }
        let lanes = KernelInput {
            own: &own,
            ..*lanes
        };
        S::run(self.entry.kernel, &self.args, &lanes, memory)
    }
}

/// What stands before the name of a column in a key, where the parameter also takes
/// choices.
const COLUMN: &str = "column ";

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
