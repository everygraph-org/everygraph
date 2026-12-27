// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of an ingest (`docs/ux-contract.md` § 3): what was understood of the input,
//! the machine, the budget, the regime and the estimates, as text (§ 3.4) and as the
//! plan document (§ 3.6). The plan, its regime and its document are the engine's
//! (`everygraph_engine::planner::build`), through the build's own holders.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use everygraph_core::{ByteSource, Memory, Storage};
use everygraph_engine::planner::{self, BuildPlan, BuildSite, Origin, Request};
use everygraph_host::build::{self, Prepared};
use everygraph_host::message::PythonCall;
use everygraph_host::render::{Event, Input, Surface, render};
use everygraph_ingest::build::{DirectedFrom, GraphOptions, Sample};
use everygraph_ingest::text::TextReader;
use serde_json::Value;

use crate::failure::{self, Failure};
use crate::ingest::Args;
use crate::render::{Style, WIDTH};

/// The budget of a build where the system reports no memory figure and none is given.
/// The engine's default there is the least the build needs before its cut, which is not
/// a budget it is known to work in: the cut can refuse it.
const NO_FIGURE_BUDGET: u64 = 8_000_000_000;

/// What `args` asks of the plan of their ingest on `machine`, and the budget the plan
/// takes for it.
///
/// # Errors
///
/// A budget above the machine's memory in all is a usage error (P-16).
pub(crate) fn request(args: &Args, machine: &planner::Machine) -> Result<(Request, u64), Failure> {
    let asked = args.common.memory.as_ref();
    let threads = args.common.threads.unwrap_or(machine.cores).get();
    let taken = crate::machine::within(asked, machine.memory.as_ref(), threads)?;
    let given = taken.zip(asked.map(|given| given.origin));
    let (memory, budget) = match (given, machine.memory) {
        (Some(given), _) => (Some(given), given.0),
        (None, None) => (Some((NO_FIGURE_BUDGET, Origin::Default)), NO_FIGURE_BUDGET),
        (None, Some(memory)) => (None, memory.default_budget(threads)),
    };
    let request = Request {
        memory,
        threads: args.common.threads.map(|t| (t, Origin::Argument)),
        ..Request::default()
    };
    Ok((request, budget))
}

/// The plan of the build of `input`, sampled as `sample`, as `request` asks.
fn planned(
    args: &Args,
    input: &Prepared,
    sample: Sample,
    machine: &planner::Machine,
    request: &Request,
) -> Result<BuildPlan, Failure> {
    build::plan(sample, input.options(NonZeroUsize::MIN), machine, request).map_err(|r| {
        let python = args.asked().again();
        failure::refused(&r, PythonCall::Read(&python), &args.input)
    })
}

/// The plan of one ingest.
pub(crate) struct IngestPlan {
    pub(crate) build: BuildPlan,
    request: Request,
    machine: planner::Machine,
    /// The build's sample, and whether its count of rows is exact.
    sample: (Sample, bool),
    directed: (bool, DirectedFrom),
    scratch_root: PathBuf,
    scratch: Option<Storage>,
    output: PathBuf,
    output_disk: Option<Storage>,
}

impl IngestPlan {
    /// The plan of the ingest of `input` as `args` and `request` ask on `machine`, on its
    /// sample, taken within `memory`, writing `output`, with scratch in `scratch_root`.
    pub(crate) fn new(
        args: &Args,
        input: &Prepared,
        machine: &planner::Machine,
        (request, budget): (Request, u64),
        memory: &Memory,
        (output, scratch_root): (&Path, &Path),
    ) -> Result<Self, Failure> {
        let limits = (budget, machine.memory.map(|m| m.total()));
        let sample = (input.sample(memory)).map_err(|e| failure::text(&args.asked(), limits, e))?;
        let on = everygraph_host::build::with_scratch(sample.0, scratch_root);
        let build = planned(args, input, on, machine, &request)?;
        Ok(Self {
            build,
            request,
            machine: *machine,
            sample,
            directed: (input.graph.directed, input.from),
            scratch: everygraph_io::storage(scratch_root),
            scratch_root: scratch_root.to_path_buf(),
            output_disk: everygraph_io::storage(build::directory(output)),
            output: output.to_path_buf(),
        })
    }

    /// The plan of the same ingest again, once `input` reads the plain copy of a compressed
    /// input, on the `sample` of that.
    pub(crate) fn again(
        &self,
        args: &Args,
        input: &Prepared,
        sample: Sample,
    ) -> Result<BuildPlan, Failure> {
        planned(args, input, sample, &self.machine, &self.request)
    }

    /// Whether the budget holds what the build needs before it can know the nodes.
    pub(crate) fn fits(&self) -> bool {
        self.build.fits()
    }

    /// The memory budget.
    pub(crate) fn budget(&self) -> u64 {
        self.build.budget()
    }

    /// Whether the plan block is printed without being asked (P-3), as for every
    /// operation (`everygraph_host::render::long`).
    pub(crate) fn long(&self, args: &Args, reader: &TextReader<impl ByteSource + Sync>) -> bool {
        everygraph_host::render::long(&self.document(args, reader))
    }

    /// The machine's memory in all, if known.
    pub(crate) fn machine_memory(&self) -> Option<u64> {
        self.machine.memory.map(|m| m.total())
    }

    /// The refusal of a budget below the least the build needs, for `args`.
    pub(crate) fn refusal(&self, args: &Args, root: &Path) -> Failure {
        let refusal = self.build.refusal().expect("a plan that does not fit");
        crate::ingest::refused(args, refusal, root)
    }

    /// The headline, the summary and, with `block`, the plan block (§ 3.4).
    pub(crate) fn text(
        &self,
        args: &Args,
        reader: &TextReader<impl ByteSource + Sync>,
        style: Style,
        block: bool,
    ) -> String {
        let name = args
            .input
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let graph = GraphOptions {
            directed: self.directed.0,
            self_loops: args.self_loops,
            duplicates: args.duplicates,
        };
        let bytes = reader.source().len();
        let layout = (&args.asked().text, reader.layout());
        let rows = (self.sample.0.rows, self.sample.1);
        let input = Input::of(name, bytes, layout, rows, &graph, self.directed.1);
        let document = self.document(args, reader);
        let mut events = vec![Event::Input(&input)];
        if block {
            events.push(Event::Plan {
                document: &document,
                long: true,
            });
        }
        render(&events, Surface::Command, style, WIDTH)
    }

    /// The plan document (§ 3.6): the engine's, with the input, the scratch and the
    /// output of `args`, and its words.
    pub(crate) fn document(
        &self,
        args: &Args,
        reader: &TextReader<impl ByteSource + Sync>,
    ) -> Value {
        let call = crate::ingest::call(args);
        let site = BuildSite {
            python: &call.python,
            command: &call.command,
            input: &args.input,
            input_bytes: reader.source().len(),
            layout: reader.layout(),
            // A dry run opens no job: what a stopped run kept is told when it runs.
            kept: &[],
            directed_from: self.directed.1,
            scratch: &self.scratch_root,
            scratch_from: if args.temp_dir.is_some() {
                Origin::Argument
            } else {
                Origin::Default
            },
            scratch_storage: self.scratch,
            output: Some(&self.output),
            output_storage: self.output_disk,
        };
        everygraph_host::document::build(&self.build, &site, &args.asked().again())
    }
}

/// The last lines of a dry run (§ 3.4): the notice, and the way to run it only when the
/// plan `fits`; a plan that does not fit is followed by its refusal instead.
pub(crate) fn dry_run_end(fits: bool, run_it: &str) -> String {
    let mut text = String::from("Dry run: nothing was written.\n");
    if fits {
        text.push_str(&format!("  to run it: {run_it}\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    /// Where the system reports no memory figure, `ingest` takes its own budget, not the
    /// least before its cut, which the cut can refuse; with a figure, the machine's
    /// default (P-11).
    #[test]
    fn with_no_memory_figure_ingest_takes_its_own_budget() {
        use std::ffi::OsString;
        use std::path::Path;

        use everygraph_core::{Memory, SystemMemory};
        use everygraph_host::build;

        use super::{IngestPlan, request};
        use crate::args::{Command, parse};

        let text: Vec<u8> = (0..3_000_u64)
            .flat_map(|i| format!("{i} {}\n", i + 1).into_bytes())
            .collect();
        let dir = crate::table::tests::Scratch::new("ingest-plan");
        let path = dir.join("e.txt");
        std::fs::write(&path, text).unwrap();
        let words: Vec<OsString> = ["ingest", "e.txt"].iter().map(OsString::from).collect();
        let Ok(Ok(Command::Ingest(args))) = parse(&words) else {
            panic!("ingest parses");
        };
        let memory = Memory::unlimited();
        let asked = build::Asked {
            path,
            ..args.asked()
        };
        let input = build::prepare(&asked, &memory).unwrap();
        let mut machine = everygraph_host::machine(None);
        let plan = |machine: &_| {
            let to = (Path::new("e.eg"), Path::new("."));
            let asked = request(&args, machine).unwrap();
            IngestPlan::new(&args, &input, machine, asked, &memory, to).unwrap()
        };
        machine.memory = None;
        let unknown = plan(&machine);
        assert!(unknown.fits());
        assert_eq!(unknown.budget(), super::NO_FIGURE_BUDGET);
        let memory = SystemMemory::new(64 << 30, 32 << 30, None, None);
        machine.memory = Some(memory);
        let known = plan(&machine);
        assert_eq!(known.budget(), memory.default_budget(machine.cores.get()));
    }
}
