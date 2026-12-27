// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The map of a graph: where its regions and nodes are ([`layout`]), its file, the
//! `.egmap` tile format ([`egmap`], `docs/spec/egmap.md`), and what makes the one from the
//! other ([`builder`]). It must build for wasm32.

// `forbid`: the allocation and portability rules in `clippy.toml` cannot be allowed
// away.
#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

mod array;
pub mod builder;
pub mod egmap;
pub mod layout;
