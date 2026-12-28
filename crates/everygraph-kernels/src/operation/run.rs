// SPDX-License-Identifier: Apache-2.0 OR MIT

//! How an operation runs.

use std::fmt;

use everygraph_core::{InsufficientBudget, Memory, NodeArray};

use super::{Args, Derived, Lent, Output, Own};
use crate::edge_map::{Compressed, EdgeMap, Error, Raw, Settings, Source, View, one_segment};
use crate::weights::{Extent, Weights};

/// The lists a kernel reads, by plans of one brand: the out-lists, and the in-lists of a
/// directed graph when the call reads them; with one weight per entry of each, when the
/// call reads [`Representation::Events`] or [`Representation::Property`], or a reader of
/// them, when it reads [`Representation::Values`]; the representations its entry declares;
/// the settings the plans were made with; and the checkpoint of the run.
///
/// [`Representation::Events`]: super::Representation::Events
/// [`Representation::Property`]: super::Representation::Property
/// [`Representation::Values`]: super::Representation::Values
#[derive(Clone, Copy, Debug)]
pub struct KernelInput<'p, 's, 'g, S: Source> {
    /// The out-lists; the lists of an undirected graph.
    pub out: &'p EdgeMap<'s, 'g, S>,
    /// The in-lists of a directed graph.
    pub inn: Option<&'p EdgeMap<'s, 'g, S>>,
    /// Whether the graph is directed.
    pub directed: bool,
    /// The weight of each entry of `out` and of `inn`: its events, or its value of the
    /// edge property the call names.
    pub weights: [Option<&'p NodeArray<f64>>; 2],
    /// The extents of the `weights` that are known: [`checked`](Self::checked) reads those
    /// of the others.
    pub extents: [Option<Extent>; 2],
    /// Whether the graph is known to have no loop: no node is in its own list. Said only to
    /// a kernel whose entry asks ([`Needs::loopless`]), which is faster for it and right
    /// without it.
    ///
    /// [`Needs::loopless`]: super::Needs::loopless
    pub loopless: bool,
    /// Where the kernel reads the value of each entry of `out` and of `inn`.
    pub values: [Option<&'p dyn EntryValues>; 2],
    /// The representations that the call's entry declares: [`own`](Self::own).
    pub own: &'p [Own<'p>],
    /// How the plans cut and read, for a kernel that makes plans of its own.
    pub settings: Settings,
    /// Where a kernel whose entry declares a checkpoint says what it counted.
    pub checkpoint: &'p dyn Checkpoint,
}

/// The values of the entries of a graph's lists in a column of the edges, one per entry in
/// node order.
pub trait EntryValues: Sync + fmt::Debug {
    /// Writes the values of the entries from `first` on to `out`.
    ///
    /// # Errors
    ///
    /// The column could not be read, or its reader does not fit in the budget.
    fn read(&self, first: u64, out: &mut [f64]) -> Result<(), Error>;
}

/// The checkpoint of a run (ADR 0031, step 1; `docs/ux-contract.md` P-22): the point
/// where a kernel has counted what its holders will hold, and holds only its exact
/// holders. A kernel whose entry declares one ([`Entry::checkpoint`]) calls
/// [`reached`](Self::reached) there, before it reserves a holder that is not exact. It
/// calls it again at each later count, for as long as the run asks for it.
/// Where the budget holds the entry's upper bound, the kernel may also hold there, inside
/// that bound, what its counting pass made for the pass after it.
///
/// [`Entry::checkpoint`]: super::Entry::checkpoint
pub trait Checkpoint: Sync + fmt::Debug {
    /// Says what the kernel `counted`. The engine plans the run again with it. Gives
    /// whether the run is decided again at the kernel's next count: its budget does not
    /// hold the most of what `counted` leaves open. Until then the kernel reserves no more
    /// than the least of it. Else it may reserve the most, and has nothing more to say.
    ///
    /// # Errors
    ///
    /// [`InsufficientBudget`] when the run does not go on with these holders: the kernel
    /// gives back what it holds and returns it, having reserved nothing more.
    fn reached(&self, counted: Counted<'_>) -> Result<bool, InsufficientBudget>;
}

/// What the kernel of a call counts at its [`Checkpoint`], in the words of its plan, its
/// refusals and its warnings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counting {
    /// What its first count is of: `the forward lists`, `the first quotient graph`.
    pub first: &'static str,
    /// What that count leaves open, up to a bound, for a later one: `the second`. `None` for
    /// a kernel that counts all at once.
    pub then: Option<&'static str>,
}

/// What a kernel counted at its [`Checkpoint`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counted<'a> {
    /// What each holder named here holds from here on.
    pub holders: &'a [(&'static str, Holds)],
    /// The lists it counted, for a kernel that counts all at once
    /// ([`Counting::first`]): a refusal there says them as the reason for what the run
    /// needs.
    pub lists: Option<ListCounts>,
}

/// The bytes that a holder holds from a count on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holds {
    /// At the least, and all that it holds until the next count.
    pub least: u64,
    /// At the most: `least` once nothing of it is left to count.
    pub most: u64,
}

impl Holds {
    /// Exactly `bytes`.
    #[must_use]
    pub const fn exactly(bytes: u64) -> Self {
        Self {
            least: bytes,
            most: bytes,
        }
    }
}

/// Lists a kernel counted: of how many nodes, holding how many entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListCounts {
    /// The nodes whose lists they are.
    pub nodes: u64,
    /// The entries the lists hold.
    pub entries: u64,
}

/// The checkpoint of a run that nothing plans: every count passes, and is the last.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Unplanned;

impl Checkpoint for Unplanned {
    fn reached(&self, _: Counted<'_>) -> Result<bool, InsufficientBudget> {
        Ok(false)
    }
}

impl<'p, 's, 'g, S: Source> KernelInput<'p, 's, 'g, S> {
    /// The out-lists `out` of a graph that is `directed` or not, alone, made with the
    /// default settings.
    #[must_use]
    pub fn out(out: &'p EdgeMap<'s, 'g, S>, directed: bool) -> Self {
        Self {
            out,
            inn: None,
            directed,
            weights: [None; 2],
            extents: [None; 2],
            loopless: false,
            values: [None; 2],
            own: &[],
            settings: Settings::default(),
            checkpoint: &Unplanned,
        }
    }

    /// The same, with `weights`, of which nothing is known.
    #[must_use]
    pub fn weighted(self, weights: [Option<&'p NodeArray<f64>>; 2]) -> Self {
        Self {
            weights,
            extents: [None; 2],
            ..self
        }
    }

    /// The same, with the `extents` of its weights.
    #[must_use]
    pub fn with_extents(self, extents: [Option<Extent>; 2]) -> Self {
        Self { extents, ..self }
    }

    /// The weights of the entries of `out`, or with `inn` of the in-lists: read here only
    /// if nothing is known of them.
    ///
    /// # Errors
    ///
    /// [`Error::Weight`] for a weight that is negative, NaN or infinite.
    pub fn checked(&self, inn: bool) -> Result<Option<Weights<'p>>, Error> {
        let at = usize::from(inn);
        let Some(weights) = self.weights[at] else {
            return Ok(None);
        };
        let values = one_segment(weights)?;
        match self.extents[at] {
            Some(extent) => Ok(Some(Weights::known(values, extent))),
            None => Weights::check(values).map(Some),
        }
    }

    /// The same, of a graph known to have no loop if `loopless`.
    #[must_use]
    pub fn with_loopless(self, loopless: bool) -> Self {
        Self { loopless, ..self }
    }

    /// The same, with `values`.
    #[must_use]
    pub fn valued(self, values: [Option<&'p dyn EntryValues>; 2]) -> Self {
        Self { values, ..self }
    }

    /// The same, with `own`, the representations that the call's entry declares.
    #[must_use]
    pub fn with_own(self, own: &'p [Own<'p>]) -> Self {
        Self { own, ..self }
    }

    /// The same, made with `settings`.
    #[must_use]
    pub fn with_settings(self, settings: Settings) -> Self {
        Self { settings, ..self }
    }

    /// The same, in a run whose checkpoint is `checkpoint`.
    #[must_use]
    pub fn with_checkpoint(self, checkpoint: &'p dyn Checkpoint) -> Self {
        Self { checkpoint, ..self }
    }

    /// The representation that `declaration` declares, as its build made it. A kernel takes
    /// it once, and drops what a stage of its work says that it no longer reads
    /// ([`Stage::left_of_own`]) before that stage.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] when the input has none, or one of another type (the needs of
    /// the call do not name it), or when the kernel took it before.
    ///
    /// [`Stage::left_of_own`]: super::Stage::left_of_own
    pub fn own<T: 'static>(&self, declaration: &Derived) -> Result<Lent<'p, T>, Error> {
        (self.own.iter())
            .find(|own| own.declared == declaration)
            .and_then(Own::lend)
            .ok_or(Error::Invalid("a representation the call did not name"))
    }
}

/// The call into a kernel, on any source, which gives a `T`: an operation's [`Output`], or
/// the value of a representation that an entry declares ([`Derived::build`]).
pub trait Kernel<T = Output>: Sync {
    /// Runs the kernel with `args` on `lanes` within `memory`. The engine has checked
    /// the call against its [`Needs`]: a directed graph's lanes hold the in-lists when
    /// it needs them, and a call that reads the projection gets it as the lists of an
    /// undirected graph.
    ///
    /// # Errors
    ///
    /// The kernel's.
    ///
    /// [`Needs`]: super::Needs
    fn run<S: Source>(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, S>,
        memory: &Memory,
    ) -> Result<T, Error>;
}

/// A [`Kernel`] for each source the engine reads, so that an entry holds its kernel as a
/// value. Every kernel has it.
pub trait KernelRunner<T = Output>: Sync {
    /// [`Kernel::run`] on raw arrays.
    ///
    /// # Errors
    ///
    /// The kernel's.
    fn raw(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Raw<'_>>,
        memory: &Memory,
    ) -> Result<T, Error>;

    /// [`Kernel::run`] on the compressed lists.
    ///
    /// # Errors
    ///
    /// The kernel's.
    fn compressed(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Compressed<'_>>,
        memory: &Memory,
    ) -> Result<T, Error>;

    /// [`Kernel::run`] on a view of raw arrays.
    ///
    /// # Errors
    ///
    /// The kernel's.
    fn raw_view(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, View<'_, Raw<'_>>>,
        memory: &Memory,
    ) -> Result<T, Error>;

    /// [`Kernel::run`] on a view of the compressed lists.
    ///
    /// # Errors
    ///
    /// The kernel's.
    fn compressed_view(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, View<'_, Compressed<'_>>>,
        memory: &Memory,
    ) -> Result<T, Error>;
}

impl<T, K: Kernel<T>> KernelRunner<T> for K {
    fn raw(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Raw<'_>>,
        memory: &Memory,
    ) -> Result<T, Error> {
        self.run(args, lanes, memory)
    }

    fn compressed(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Compressed<'_>>,
        memory: &Memory,
    ) -> Result<T, Error> {
        self.run(args, lanes, memory)
    }

    fn raw_view(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, View<'_, Raw<'_>>>,
        memory: &Memory,
    ) -> Result<T, Error> {
        self.run(args, lanes, memory)
    }

    fn compressed_view(
        &self,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, View<'_, Compressed<'_>>>,
        memory: &Memory,
    ) -> Result<T, Error> {
        self.run(args, lanes, memory)
    }
}

mod sealed {
    #[expect(
        unnameable_types,
        reason = "it seals `Lists`: no other crate implements it"
    )]
    pub trait Sealed {}
}

/// A source an entry's kernel runs on: one of the methods of [`KernelRunner`].
pub trait KernelSource: Source + Sized + sealed::Sealed {
    /// `kernel` on `lanes`.
    ///
    /// # Errors
    ///
    /// The kernel's.
    fn run<T>(
        kernel: &dyn KernelRunner<T>,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Self>,
        memory: &Memory,
    ) -> Result<T, Error>;
}

impl sealed::Sealed for Raw<'_> {}
impl sealed::Sealed for Compressed<'_> {}
impl sealed::Sealed for View<'_, Raw<'_>> {}
impl sealed::Sealed for View<'_, Compressed<'_>> {}

impl KernelSource for Raw<'_> {
    fn run<T>(
        kernel: &dyn KernelRunner<T>,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Self>,
        memory: &Memory,
    ) -> Result<T, Error> {
        kernel.raw(args, lanes, memory)
    }
}

impl KernelSource for Compressed<'_> {
    fn run<T>(
        kernel: &dyn KernelRunner<T>,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Self>,
        memory: &Memory,
    ) -> Result<T, Error> {
        kernel.compressed(args, lanes, memory)
    }
}

impl KernelSource for View<'_, Raw<'_>> {
    fn run<T>(
        kernel: &dyn KernelRunner<T>,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Self>,
        memory: &Memory,
    ) -> Result<T, Error> {
        kernel.raw_view(args, lanes, memory)
    }
}

impl KernelSource for View<'_, Compressed<'_>> {
    fn run<T>(
        kernel: &dyn KernelRunner<T>,
        args: &Args,
        lanes: &KernelInput<'_, '_, '_, Self>,
        memory: &Memory,
    ) -> Result<T, Error> {
        kernel.compressed_view(args, lanes, memory)
    }
}
