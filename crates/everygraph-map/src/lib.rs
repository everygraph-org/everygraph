// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The map of a graph: where its regions and nodes are ([`layout`]), and its file, the
//! `.egmap` tile format ([`egmap`], `docs/spec/egmap.md`). It must build for wasm32.

// `forbid`: the allocation and portability rules in `clippy.toml` cannot be allowed
// away.
#![forbid(
    unsafe_code,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros
)]

pub mod egmap;
pub mod layout;
