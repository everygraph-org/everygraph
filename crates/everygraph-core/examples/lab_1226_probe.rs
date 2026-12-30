// SPDX-License-Identifier: Apache-2.0 OR MIT

//! PROTOTYPE of #1226: what the memory of a term costs in a release build, as machine code.

use everygraph_core::{Memory, MemoryKind, stage};

stage! {
    /// Two passes.
    pub enum Pass { First = "first", Then = "then" }

    /// Two terms.
    enum Held(bytes: u64) {
        One = "one", Pass::First.. => stage::exactly(bytes);
        Two = "two", Pass::Then.. => stage::at_most(bytes);
    }
}

/// The memory of a term.
#[inline(never)]
pub fn probe_at(stage: &stage::Stage<Held>) -> &Memory {
    stage.at(Held::Two)
}

/// A pass begins.
#[inline(never)]
pub fn probe_enter(stage: &stage::Stage<Held>) {
    stage.enter(Pass::Then);
}

/// What a reservation with no term takes, for its size beside the two above.
#[inline(never)]
pub fn probe_reserve(memory: &Memory) -> bool {
    memory.reserve("one", MemoryKind::Anonymous, 8).is_ok()
}

fn main() {
    let stage = stage::Stage::open(Memory::unlimited());
    probe_enter(&stage);
    println!(
        "{} {}",
        Held::table(1).least(),
        probe_reserve(probe_at(&stage))
    );
}
