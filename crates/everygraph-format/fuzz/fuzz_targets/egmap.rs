// SPDX-License-Identifier: Apache-2.0 OR MIT

#![no_main]
#![allow(
    clippy::disallowed_types,
    reason = "the harness the macro expands to reads its inputs from files"
)]

everygraph_fuzz_harness::fuzz_main!(
    everygraph_format_fuzz::egmap::TARGET,
    init: everygraph_format_fuzz::egmap::init()
);
