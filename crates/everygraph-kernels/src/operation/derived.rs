// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A representation that an entry declares.

use std::any::Any;
use std::fmt;

use super::{Counts, Holder, KernelRunner, Needs, Pass};
#[cfg(doc)]
use super::{Entry, Kernel, KernelInput, Representation, Usage};

/// A representation of the graph that only its kernels understand, declared once beside
/// the entries that read it (ADR 0032, point 2): the oriented lists of triangles. An entry
/// names it in its needs ([`Needs::own`]), and its kernel takes it from its input
/// ([`KernelInput::own`]). The engine builds it in a stage of its own before the kernel
/// runs, and a session keeps it for later calls; what a kernel wants for one call alone is
/// a stage of its work.
///
/// Two declarations of one name are one representation. The registry checks what a
/// declaration says (`everygraph-engine`'s tests): its name is its own, and it reads no
/// weights and no other representation that an entry declares.
#[derive(Clone, Copy)]
pub struct Derived {
    /// Its name.
    pub name: &'static str,
    /// The phase of its build, as progress shows it (`^[a-z]{1,11}$`).
    pub phase: &'static str,
    /// What its build does, as `explain` writes it.
    pub step: &'static str,
    /// What it holds once built, as a holder of a plan names it.
    pub holds: &'static str,
    /// The calls a session keeps it for, as `explain` writes them.
    pub reused_by: &'static str,
    /// The lists its build reads, as an entry says them: [`Usage::Needs`] of the in-lists
    /// or the projection of a directed graph, or the out-lists alone.
    pub needs: Needs,
    /// The counted work of its build, on the lists it reads.
    pub work: fn(&Counts) -> Building,
    /// Its build: a [`Kernel`] of no parameter, on the input a kernel with its needs gets.
    pub build: &'static dyn KernelRunner<BuiltValue>,
}

/// The counted work of the build of a [`Derived`] representation: one stage of a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Building {
    /// What the build holds, the representation included.
    pub holders: Vec<Holder>,
    /// The readers each worker holds on each list it reads.
    pub readers: u64,
    /// Its passes over the lists it reads, in order.
    pub passes: Vec<Pass>,
    /// What the representation holds once built.
    pub held: Holder,
}

/// A built representation: its value, and the bytes it holds of the budget it was built
/// in.
pub type BuiltValue = (Box<dyn Any + Send + Sync>, u64);

/// A representation that an entry declares, with its value, as a kernel is given it
/// ([`KernelInput::own`]).
pub type Own<'p> = (&'static Derived, &'p (dyn Any + Send + Sync));

impl PartialEq for Derived {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Derived {}

impl fmt::Debug for Derived {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Derived({})", self.name)
    }
}
