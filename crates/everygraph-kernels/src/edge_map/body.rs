// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a body receives and returns.

use std::fmt;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicBool, Ordering};

use everygraph_core::par;

use super::node::as_nodes;
use super::{EdgeMap, Error, Node, Source, Traversed, ix};

/// The filter that passes every node.
#[must_use]
pub fn all(_: Node<'_>) -> bool {
    true
}

/// What the body of a scan or a frontier driver returns: `()`, or [`ControlFlow<Error>`]
/// for a body that can fail, as one that reads other lists through [`ListAccess::get`]. A body
/// that breaks with an error stops the pass: the driver calls no more bodies, and
/// returns the error (of several that broke at once, one of them).
pub trait Flow {
    /// Whether the body can break: a body that returns `()` costs no check.
    const FALLIBLE: bool;
    /// The error the body broke with.
    fn error(self) -> Option<Error>;
}

impl Flow for () {
    const FALLIBLE: bool = false;
    #[inline]
    fn error(self) -> Option<Error> {
        None
    }
}

impl Flow for ControlFlow<Error> {
    const FALLIBLE: bool = true;
    #[inline]
    fn error(self) -> Option<Error> {
        self.break_value()
    }
}

/// Whether a body of one driver call broke ([`Flow`]): set once, read before each body.
#[derive(Default)]
pub(super) struct Stop(AtomicBool);

impl Stop {
    /// Whether bodies of a [`Flow`] `F` should no longer be called.
    #[inline]
    pub(super) fn stopped<F: Flow>(&self) -> bool {
        F::FALLIBLE && self.0.load(Ordering::Relaxed)
    }

    /// Keeps the error of `flow`, if it broke, in `failed`, and stops the call.
    #[inline]
    pub(super) fn check<F: Flow>(&self, flow: F, failed: &mut Option<Error>) {
        if let Some(e) = flow.error() {
            self.0.store(true, Ordering::Relaxed);
            failed.get_or_insert(e);
        }
    }
}

/// One node and its list, as a body receives them.
#[derive(Clone, Copy, Debug)]
pub struct Row<'r, 'g> {
    /// The node.
    pub node: Node<'g>,
    /// Its list.
    pub list: &'r [Node<'g>],
    /// The entries before the list, in node order.
    pub first_entry: u64,
}

impl Row<'_, '_> {
    /// The positions of the list's entries in a per-entry column (one value per entry,
    /// in node order): `&weights[row.entries()]` are the weights of the list.
    ///
    /// # Panics
    ///
    /// If the positions do not fit in memory on this target.
    #[must_use]
    pub fn entries(&self) -> Range<usize> {
        let first = ix(self.first_entry);
        first..first + self.list.len()
    }
}

/// What a body has besides its row: the kernel's per-worker scratch, and random access
/// to other lists. The two are separate fields, so a body can use both at once.
#[derive(Debug)]
pub struct Worker<'w, 'g, S: Source, W> {
    /// The scratch of this worker, made by the `init` of [`EdgeMap::scan_with`] or
    /// [`EdgeMap::frontier_with`] and kept from task to task of one call.
    pub scratch: &'w mut W,
    /// Random access to the lists of other nodes.
    pub lists: ListAccess<'w, 'g, S>,
}

/// Random access to lists from inside a body: [`Worker::lists`].
pub struct ListAccess<'w, 'g, S: Source> {
    pub(super) reader: &'w mut Option<S::Reader>,
    /// What this task read, added to the plan's counters when the task ends: one shared
    /// counter per read would be taken by every worker at once.
    pub(super) work: &'w mut Traversed,
    pub(super) plan: &'w EdgeMap<'w, 'g, S>,
}

impl<S: Source> fmt::Debug for ListAccess<'_, '_, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lists").finish_non_exhaustive()
    }
}

impl<'g, S: Source> ListAccess<'_, 'g, S> {
    /// The row of `v`, by random access, while the body's own row stays valid. It is
    /// decoded or read into a second reader of this worker.
    ///
    /// # Errors
    ///
    /// The list could not be read or is corrupt, or the reader does not fit in the
    /// budget.
    pub fn get(&mut self, v: Node<'g>) -> Result<Row<'_, 'g>, Error> {
        let plan = self.plan;
        let reader = match self.reader {
            Some(r) => r,
            None => self.reader.insert(plan.new_reader()?),
        };
        let (first_entry, list) = plan.source.list(reader, v.get())?;
        self.work.lists += 1;
        self.work.entries += list.len() as u64;
        // What a body does with the lists that it reads itself is not bounded by its row.
        par::worked(list.len() as u64);
        // SAFETY: the source returns lists of its nodes only (`Source`'s contract).
        let list = unsafe { as_nodes(list) };
        Ok(Row {
            node: v,
            list,
            first_entry,
        })
    }
}
