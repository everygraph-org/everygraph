// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A representation that an entry declares.

use std::any::Any;
use std::fmt;
use std::ops::Deref;
use std::sync::{Mutex, PoisonError};

use super::{Counts, Holder, KernelRunner, Needs, Pass};
#[cfg(doc)]
use super::{Entry, Kernel, KernelInput, Representation, Usage};

/// A representation of the graph that only its kernels understand, declared once beside
/// the entries that read it (ADR 0032, point 2): the oriented lists of triangles. An entry
/// names it in its needs ([`Needs::own`]), and its kernel takes it from its input
/// ([`KernelInput::own`]). The engine builds it in a stage of its own before the kernel
/// runs, and a session keeps it for later calls while it fits; what no other call reads is
/// a stage of a kernel's work.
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
    /// The bytes of the largest value that its bodies add up ([`Stage::adds`]).
    ///
    /// [`Stage::adds`]: super::Stage::adds
    pub adds: u64,
    /// What the representation holds once built.
    pub held: Holder,
}

/// A built representation: its value, and the bytes it holds of the budget it was built
/// in.
pub type BuiltValue = (Box<dyn Any + Send + Sync>, u64);

/// A representation that an entry declares, with its value, as a run gives it to a kernel
/// ([`KernelInput::own`]).
#[derive(Debug)]
pub struct Own<'p> {
    pub(super) declared: &'static Derived,
    value: Value<'p>,
}

#[derive(Debug)]
enum Value<'p> {
    Kept(&'p (dyn Any + Send + Sync)),
    Alone(Mutex<Option<Box<dyn Any + Send + Sync>>>),
}

impl<'p> Own<'p> {
    /// The `value` of `declared` that a session keeps.
    #[must_use]
    pub fn kept(declared: &'static Derived, value: &'p (dyn Any + Send + Sync)) -> Self {
        let value = Value::Kept(value);
        Self { declared, value }
    }

    /// The `value` of `declared` built for the call alone: the kernel's, once.
    #[must_use]
    pub fn alone(declared: &'static Derived, value: Box<dyn Any + Send + Sync>) -> Self {
        let value = Value::Alone(Mutex::new(Some(value)));
        Self { declared, value }
    }

    /// The value as its build made it; `None` for another type, and for one of the call
    /// alone that its kernel took before.
    pub(super) fn lend<T: 'static>(&self) -> Option<Lent<'p, T>> {
        match &self.value {
            Value::Kept(value) => value.downcast_ref().map(Lent::Kept),
            Value::Alone(value) => {
                let taken = value.lock().unwrap_or_else(PoisonError::into_inner).take();
                taken?.downcast().ok().map(Lent::Alone)
            }
        }
    }
}

/// The value of a representation that an entry declares, as its kernel holds it. A kernel
/// drops it when it has read it: one built for the call alone is freed then.
#[derive(Debug)]
pub enum Lent<'p, T> {
    /// A session keeps it.
    Kept(&'p T),
    /// Of this call alone.
    Alone(Box<T>),
}

impl<'p, T> Lent<'p, T> {
    /// A part of it: `of` a kept value, or taken `from` one of this call alone, whose rest
    /// is freed.
    pub fn part<U>(self, of: fn(&T) -> &U, from: fn(T) -> U) -> Lent<'p, U> {
        match self {
            Self::Kept(value) => Lent::Kept(of(value)),
            Self::Alone(value) => Lent::Alone(Box::new(from(*value))),
        }
    }
}

impl<T> Deref for Lent<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        match self {
            Self::Kept(value) => value,
            Self::Alone(value) => value,
        }
    }
}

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
