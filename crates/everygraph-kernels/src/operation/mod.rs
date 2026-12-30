// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The declaration of an operation (ADR 0032): one [`Entry`] beside each
//! kernel, listed by its crate's `operations()`. `everygraph-engine` collects the
//! lists, dispatches and plans through them, and the command line and Python derive
//! their forms from them. One entry declares one algorithm.
//!
//! An entry says:
//!
//! - what the operation is: its name, its version, its [`Category`], its [`Param`]eters
//!   with their types and ranges, and its result columns ([`Schema`]);
//! - what it can do: its capability [`Capabilities`];
//! - what it reads of a graph besides its out-lists ([`Needs`]): a set of
//!   representations ([`Representation`]), each with how it is used ([`Usage`]), and
//!   those it declares itself ([`Derived`]). The engine builds what the file lacks;
//! - what it costs ([`Work`]): the bytes each [`Holder`] of its state needs at the least
//!   and can reach, per node, per entry and per worker, whether it works in less, and its
//!   [`Pass`]es over the lists. These are formulas over the graph's counts ([`Counts`]), never machine
//!   constants;
//! - whether its kernel counts before it takes the holders that are not exact, and says
//!   what it counted at a [`Checkpoint`];
//! - how it runs ([`Runs`]): a [`Kernel`] on any source of the framework, or a [`Query`] on
//!   the lists of the nodes it is given.
//!
//! The registry checks a call's values against the parameters' types and ranges before
//! anything plans or runs it ([`Entry::call`]). A kernel reads a value by an [`Arg`],
//! which is checked against the parameters when the crate compiles.
//!
//! The types of a call ([`Call`], [`KernelInput`]) are here too, and those of its result
//! ([`crate::result`]), so that every crate of algorithms declares its operations
//! without depending on the engine.

mod capabilities;
mod derived;
mod entry;
mod needs;
mod nodes;
mod param;
mod query;
mod run;
mod work;

pub use crate::result::{
    Column, ColumnSpec, Domain, EdgeColumn, Fact, FactSpec, FactType, First, Output,
    ResultColumnType, Schema, Word,
};

pub use capabilities::{Capabilities, Category, DETERMINISTIC, REGIMES, Regime, Stability};
pub use derived::{Building, BuiltValue, Derived, Lent, Own};
pub use entry::{Call, Entry, Returns, Runs, Shape};
pub use needs::{Needs, Representation, Unsupported, Usage};
pub use nodes::{NodeList, NodeSetBuilder};
pub use param::{
    Arg, ArgError, Args, Asked, Kind, Literal, Param, Range, Type, Value, Wants, Weight, kind,
};
pub use query::{
    Cut, Deadline, LIMIT, PairValues, Query, QueryInput, ROWS, Reached, Shown, TIMEOUT, Truncated,
};
pub use run::{
    Checkpoint, Counting, EntryValues, Holds, Kernel, KernelInput, KernelRunner, KernelSource,
};
pub use work::{Access, Bytes, Counts, Holder, Lists, Pass, SUM, Stage, Times, Work};
