// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The key a result is found by (`docs/spec/eg-container.md` § 6).

use std::collections::BTreeMap;

use super::GraphIdentity;
use crate::container::stored::{Descriptor, Domain, FACTS, Role, SCHEMA};
use crate::container::{ContainerError, Provenance};

/// The parameters every result key holds (spec § 6).
const RESERVED: [&str; 3] = ["deterministic", "graph", "version"];
/// Settings that cannot change a result, and so never enter its key
/// (`docs/api-sketch.md` § 2.8).
const NOT_IN_KEY: [&str; 4] = ["memory", "progress", "temp_dir", "threads"];

/// What a stored result is found by: the graph it was computed on, the operation and
/// its version, whether the run was deterministic, and every parameter that can change
/// the result (`docs/api-sketch.md` § 2.8). The memory budget, the thread count and
/// anything else that cannot change the result are not part of it.
///
/// A result of a newer version of the operation, or a `fast` run, is a different key,
/// so it is never served for a request it does not answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultKey {
    pub(super) graph: GraphIdentity,
    pub(super) operation: String,
    pub(super) parameters: BTreeMap<String, String>,
}

impl ResultKey {
    /// The key of `operation` (such as `"pagerank"`) at algorithm version `version`,
    /// run deterministically or not, on the graph `graph`. Add the parameters with
    /// [`with`](Self::with).
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] for an empty operation or one with a `/`,
    /// which the section name could not hold as one part.
    pub fn new(
        graph: GraphIdentity,
        operation: &str,
        version: u32,
        deterministic: bool,
    ) -> Result<Self, ContainerError> {
        if operation.is_empty() || operation.contains('/') {
            return Err(ContainerError::InvalidResult(
                "an operation name is not empty and holds no '/'",
            ));
        }
        let parameters = [
            ("deterministic", deterministic.to_string()),
            ("graph", graph.to_string()),
            ("version", version.to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        Ok(Self {
            graph,
            operation: operation.to_owned(),
            parameters,
        })
    }

    /// Adds parameter `name` with `value`, written as spec § 6 says (counts and seeds
    /// in decimal, floating-point values as Rust's `{}` writes them).
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] for `deterministic`, `graph` and `version`,
    /// which [`new`](Self::new) sets; for a name under `schema.`, which
    /// [`describe`](Self::describe) sets, or under `run.`, which holds the facts of a
    /// run; and for `memory`, `threads`, `temp_dir` and `progress`, which cannot change a
    /// result.
    pub fn with(mut self, name: &str, value: &str) -> Result<Self, ContainerError> {
        if name.starts_with(SCHEMA) || name.starts_with(FACTS) {
            return Err(ContainerError::InvalidResult(
                "schema. is the descriptor's and run. the facts', not a key's parameter",
            ));
        }
        if RESERVED.contains(&name) {
            return Err(ContainerError::InvalidResult(
                "deterministic, graph and version are set by ResultKey::new",
            ));
        }
        if NOT_IN_KEY.contains(&name) {
            return Err(ContainerError::InvalidResult(
                "memory, threads, temp_dir and progress cannot change a result",
            ));
        }
        self.parameters.insert(name.to_owned(), value.to_owned());
        Ok(self)
    }

    /// The same key, for a result of `domain` whose columns have these names and roles
    /// (spec § 6, "The stored form of a result").
    ///
    /// # Errors
    ///
    /// [`ContainerError::InvalidResult`] when the key has a descriptor already, for two
    /// columns of one name, and as [`Descriptor::of`].
    pub fn describe<'c>(
        mut self,
        domain: Domain,
        columns: impl IntoIterator<Item = (&'c str, Role)>,
    ) -> Result<Self, ContainerError> {
        if self.parameters.keys().any(|k| k.starts_with(SCHEMA)) {
            return Err(ContainerError::InvalidResult("a key described twice"));
        }
        let columns = columns
            .into_iter()
            .map(|(name, role)| (name.to_owned(), role));
        let mut columns: Vec<(String, Role)> = columns.collect();
        columns.sort_by(|a, b| a.0.cmp(&b.0));
        if columns.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err(ContainerError::InvalidResult("two columns of one name"));
        }
        Descriptor { domain, columns }.write(&mut self.parameters);
        Descriptor::of(&self.parameters)?;
        Ok(self)
    }

    /// Its descriptor, `None` for a key of a result with parts (spec § 6).
    ///
    /// # Errors
    ///
    /// As [`Descriptor::of`].
    pub(crate) fn descriptor(&self) -> Result<Option<Descriptor>, ContainerError> {
        Descriptor::of(&self.parameters)
    }

    /// The graph the result is of.
    #[must_use]
    pub const fn graph(&self) -> GraphIdentity {
        self.graph
    }

    /// The operation.
    #[must_use]
    pub fn operation(&self) -> &str {
        &self.operation
    }

    /// Every parameter, those [`new`](Self::new) sets included, as the provenance
    /// record holds them.
    #[must_use]
    pub const fn parameters(&self) -> &BTreeMap<String, String> {
        &self.parameters
    }

    /// The name of the result's section (spec § 6): `results/<operation>/<32
    /// hexadecimal digits of the key's hash>`. Its provenance record is that name and
    /// `.provenance`.
    ///
    /// # Errors
    ///
    /// [`ContainerError::TooLarge`] for a key whose record would exceed 16 MiB.
    pub fn section_name(&self) -> Result<String, ContainerError> {
        let key = Provenance {
            operation: self.operation.clone(),
            parameters: self.parameters.clone(),
            ..Provenance::default()
        }
        .encode()?;
        let hash = blake3::hash(&key);
        let digits = everygraph_core::hex(&hash.as_bytes()[..16]);
        Ok(format!("results/{}/{digits}", self.operation))
    }

    /// Whether `record` is a record of this key: the facts of its run aside, its
    /// operation and parameters are the key's.
    pub(crate) fn matches(&self, record: &Provenance) -> bool {
        record.operation == self.operation
            && record
                .parameters
                .iter()
                .filter(|(k, _)| !k.starts_with(FACTS))
                .eq(self.parameters.iter())
    }
}
