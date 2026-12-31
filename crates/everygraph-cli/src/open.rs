// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `everygraph open GRAPH` (`docs/api-sketch.md` § 5.1): the map of a graph, or a map file, for the
//! browser on this computer, until `Ctrl-C`. The server is `everygraph_host::serve`.
//!
//! What it says goes to standard error. With `--json` the address is a document on standard output,
//! and no browser is started.

use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use everygraph_format::container::ContainerError;
use everygraph_host::phases::map_of;
use everygraph_host::serve::{Server, browse};
use everygraph_host::{MapError, message};
use everygraph_io::{FileSource, MmapSource};
use everygraph_map::egmap::{EgmapError, MapReader};
use serde_json::json;

use crate::failure::{self, Failure};
use crate::{graph, output, stop};

const HELP: &str = "\
Show a map in your browser, from this computer only, until Ctrl-C.

Usage
  everygraph open GRAPH [--json]

GRAPH is a graph file that has a map (everygraph map GRAPH), or a map file.

The address has a secret, another one at each start: who has it can read the
map, and nobody else on this computer.

Options
  --json                print the address as JSON, and open no browser
  -h, --help            this text

Exit status: 0 stopped by Ctrl-C; 1 a file cannot be read, or the graph has no
map; 2 a usage error; 5 the map is damaged, or is of another version.
";

/// What the command was asked.
#[derive(Debug, clap::Args)]
#[command(override_help = HELP)]
pub(crate) struct Args {
    #[arg(value_name = "GRAPH")]
    file: PathBuf,
    #[arg(long)]
    json: bool,
}

/// How often it looks for a signal.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Runs the command; returns the exit status.
pub(crate) fn main(args: &Args) -> u8 {
    run(args).unwrap_or_else(|failure| failure.on_existing_file().report(args.json))
}

/// A map to show.
struct Found {
    file: File,
    path: PathBuf,
    /// Whether it is of its graph as that is now, where that is known.
    is_current: Option<bool>,
}

fn run(args: &Args) -> Result<u8, Failure> {
    let map = found(&args.file)?;
    let no_server = |e: &io::Error| {
        failure::internal(&format!(
            "Cannot serve on 127.0.0.1: {}.",
            failure::reason(e)
        ))
    };
    stop::handle().map_err(|e| failure::internal(&format!("Cannot handle signals: {e}.")))?;
    let server = Server::new(map.file).map_err(|e| no_server(&e))?;
    let (url, port) = (server.url(), server.port());
    // Its own address, for the other users of this computer can read the arguments of a browser.
    let once = server.url_once().map_err(|e| no_server(&e))?;
    let answers = move || server.run();
    let started = thread::Builder::new().name("server".into()).spawn(answers);
    started.map_err(|e| no_server(&e))?;
    let opened = (!args.json).then(|| once.is_some_and(|once| browse(&once)));
    let mut text = message::serving(&url, port, opened);
    if map.is_current == Some(false) {
        text.push_str(&message::older_map(&args.file.display().to_string()));
    }
    let style = crate::render::stderr();
    let mut said = io::stderr().lock();
    let _ = writeln!(said, "{text}{}", style.dim("Ctrl-C to stop."));
    drop(said);
    if args.json {
        output::document(&json!({
            "schema": 1,
            "operation": "open",
            "serving": url,
            "map": map.path,
            "current": map.is_current,
        }))?;
    }
    let reason = loop {
        match stop::requested() {
            Some(reason) => break reason,
            None => thread::sleep(LOOK_EVERY),
        }
    };
    let _ = writeln!(io::stderr(), "Stopped serving.");
    Ok(match reason {
        // It is how a person ends it, and no failure.
        stop::Reason::Interrupt => 0,
        stop::Reason::Terminate => reason.status(),
    })
}

/// The map that `path` is, or that of the graph that it is.
fn found(path: &Path) -> Result<Found, Failure> {
    let graph = match everygraph_host::map::<MmapSource>(path) {
        Err(MapError::Container(ContainerError::NotAContainer)) => {
            let (file, _) = read(path, None)?;
            return Ok(Found {
                file,
                path: path.to_path_buf(),
                is_current: None,
            });
        }
        graph => graph.map_err(|e| graph::unmapped(path, e))?.1,
    };
    let of = graph.graph_identity();
    let of = of.map_err(|e| graph::container_error(path, &e))?;
    let map = map_of(path);
    if !map.exists() {
        let [graph, map] = [path, &map].map(|path| path.display().to_string());
        return Err(Failure::of_class(message::no_map(&graph, &map)));
    }
    let (file, reader) = read(&map, Some(path))?;
    Ok(Found {
        file,
        is_current: reader.metadata().source.is_of(of.as_bytes()),
        path: map,
    })
}

/// The map file at `path`, that of `graph` where it is of one; held open, so that what is served is
/// what was read, whatever takes its name.
fn read(path: &Path, graph: Option<&Path>) -> Result<(File, MapReader<FileSource>), Failure> {
    let unread = |e: &io::Error| failure::io("read", path, e);
    let file = File::open(path).map_err(|e| unread(&e))?;
    let source = file.try_clone().and_then(FileSource::from_file);
    let map = MapReader::open(source.map_err(|e| unread(&e))?);
    let map = map.map_err(|e| {
        let graph = graph.map(|graph| graph.display().to_string());
        let name = path.display().to_string();
        match (message::map_not_read(&name, graph.as_deref(), &e), e) {
            (Some(message), _) => Failure::of_class(message),
            (None, EgmapError::Read(e)) => graph::read_error(path, &e),
            (None, e) => failure::internal(&format!("{name} cannot be read: {e}.")),
        }
    })?;
    Ok((file, map))
}
