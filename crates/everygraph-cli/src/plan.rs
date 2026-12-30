// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The plan of an ingest (`docs/ux-contract.md` § 3): what was understood of the input,
//! the machine, the budget, the regime and the estimates, as text (§ 3.4) and as the
//! plan document (§ 3.6). The plan, its regime and its document are the engine's
//! (`everygraph_engine::planner::build`), through the build's own holders.

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use everygraph_core::Storage;
use everygraph_engine::planner::{self, BuildPlan, BuildSite, Origin, Request};
use everygraph_host::budget;
use everygraph_host::build::{self, Prepared};
use everygraph_host::disks::Disks;
use everygraph_host::message::{PythonCall, Warning};
use everygraph_host::render::{Event, Input, Surface, render};
use everygraph_ingest::build::Sample;
use everygraph_ingest::native::Spec;
use serde_json::Value;

use crate::failure::Failure;
use crate::ingest::Args;
use crate::render::{Style, WIDTH};

/// What `args` asks of the plan of their ingest on `machine`, and the limit of the process:
/// the budget asked for, or the default now, or none where the system reports no memory
/// figure (P-11), for the build then takes what it is found to need.
///
/// # Errors
///
/// A budget above the machine's memory in all is a usage error (P-16).
pub(crate) fn request(args: &Args, machine: &planner::Machine) -> Result<(Request, u64), Failure> {
    let asked = args.common.memory.as_ref();
    let threads = args.on.threads.unwrap_or(machine.cores).get();
    let given = crate::machine::within(asked, machine.memory.as_ref(), threads)?;
    let process = budget::given_or_default(given, machine.memory.as_ref(), threads);
    let request = Request {
        memory: given.zip(asked.map(|given| given.origin)),
        threads: args.on.threads.map(|t| (t, Origin::Argument)),
        ..Request::default()
    };
    Ok((request, process.unwrap_or(budget::NO_LIMIT)))
}

/// The plan of the build of `input`, sampled as `sample`, as `request` asks.
fn planned(
    args: &Args,
    input: &Prepared,
    sample: Sample,
    machine: &planner::Machine,
    request: &Request,
) -> Result<BuildPlan, Failure> {
    build::plan(sample, input.options(NonZeroUsize::MIN), machine, request)
        .map_err(|r| crate::ingest::refused(args, &r))
}

/// The plan of one ingest.
pub(crate) struct IngestPlan {
    pub(crate) build: BuildPlan,
    request: Request,
    machine: planner::Machine,
    /// The build's sample, and whether its count of rows is exact.
    sample: (Sample, bool),
    scratch_root: PathBuf,
    scratch: Option<Storage>,
    output: PathBuf,
    output_disk: Option<Storage>,
}

impl IngestPlan {
    /// The plan of the ingest of `input` as `args` and `request` ask on `machine`, on its
    /// `sample`, writing `output`, with scratch in `scratch_root`.
    pub(crate) fn new(
        args: &Args,
        input: &Prepared,
        machine: &planner::Machine,
        request: Request,
        sample: (Sample, bool),
        (output, scratch_root): (&Path, &Path),
    ) -> Result<Self, Failure> {
        let on = everygraph_host::build::with_scratch(sample.0.clone(), scratch_root);
        let build = planned(args, input, on, machine, &request)?;
        Ok(Self {
            build,
            request,
            machine: *machine,
            sample,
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

    /// The memory budget it starts with.
    pub(crate) fn budget(&self) -> u64 {
        self.build.budget()
    }

    /// Whether the plan block is printed without being asked (P-3), as for every
    /// operation (`everygraph_host::render::long`).
    pub(crate) fn long(&self, args: &Args, input: &Prepared) -> bool {
        everygraph_host::render::long(&self.document(args, input))
    }

    /// The machine's memory in all, if known.
    pub(crate) fn machine_memory(&self) -> Option<u64> {
        self.machine.memory.map(|m| m.total())
    }

    /// The refusal of a budget below the least the build needs, for `args`.
    pub(crate) fn refusal(&self, args: &Args) -> Failure {
        let refusal = self.build.refusal().expect("a plan that does not fit");
        crate::ingest::refused(args, refusal)
    }

    /// Whether `disks` have room for the files of the job `spec`: the refusal where they do not,
    /// what it warns of where they may not.
    pub(crate) fn check(
        &self,
        disks: &Disks<'_>,
        args: &Args,
        spec: &Spec,
    ) -> Result<Vec<Warning>, Failure> {
        let python = args.asked().again();
        (disks.check(
            &self.build.room_on_disk(),
            spec,
            PythonCall::Written(&python),
        ))
        .map_err(|message| Failure::of_class(*message))
    }

    /// The headline, the summary and, with `block`, the plan block (§ 3.4).
    pub(crate) fn text(&self, args: &Args, input: &Prepared, style: Style, block: bool) -> String {
        let rows = (self.sample.0.rows, self.sample.1);
        let summary = Input::of(&args.asked(), input, rows);
        let document = self.document(args, input);
        let warning = input.reading.warning();
        let mut events: Vec<_> = warning.iter().map(Event::Warning).collect();
        events.push(Event::Input(&summary));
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
    pub(crate) fn document(&self, args: &Args, input: &Prepared) -> Value {
        let call = crate::ingest::call(args);
        let site = BuildSite {
            python: &call.python,
            command: &call.command,
            input: &args.input,
            input_bytes: input.edge_bytes(),
            parquet_files: input.reader.parquet_files(),
            nodes: args.nodes.as_deref(),
            layout: input.reader.layout(),
            // A dry run opens no job: what a stopped run kept is told when it runs.
            kept: &[],
            directed_from: input.from,
            scratch: &self.scratch_root,
            scratch_from: if args.temp_dir.is_some() {
                Origin::Argument
            } else {
                Origin::Default
            },
            scratch_storage: self.scratch,
            output: Some(&self.output),
            output_storage: self.output_disk,
            one_disk: everygraph_io::same_disk(&self.scratch_root, build::directory(&self.output)),
        };
        everygraph_host::document::build(&self.build, &site, &input.reading, &args.asked().again())
    }
}

/// The last lines of a dry run (§ 3.4): the notice, and the way to `run_it` where the plan
/// fits, else its refusal follows. Of a compressed input the plan is a `guess`, which says so.
pub(crate) fn dry_run_end(run_it: Option<&str>, guess: bool) -> String {
    let mut text = String::from("Dry run: nothing was written.\n");
    if let Some(run_it) = run_it {
        if guess {
            text.push_str(
                "  only a guess: the run decompresses the input first, and may then need more\n  \
                 memory. It says how much, and keeps the decompressed text\n",
            );
        }
        text.push_str(&format!("  to run it: {run_it}\n"));
    }
    text
}
