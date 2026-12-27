// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Standard output, which every command writes here (`docs/ux-contract.md` § 2.1): a write
//! that fails, or a flush, is a failure of the command, and a reader that closed the pipe
//! is not. The lints of the workspace refuse `print!`, which panics on both.

use std::io::{self, Write};
use std::path::Path;

use serde_json::Value;

use crate::failure::{self, Failure};

/// Prints `text`, all of it by the time this returns.
///
/// # Errors
///
/// Standard output cannot be written; a closed pipe is not an error.
pub(crate) fn print(text: &str) -> Result<(), Failure> {
    let mut out = io::stdout().lock();
    Pipe::new(&mut out).send(|out| {
        out.write_all(text.as_bytes())?;
        out.flush()
    })
}

/// Prints `document` on a line, as [`print()`] does.
///
/// # Errors
///
/// Those of [`print()`].
pub(crate) fn document(document: &Value) -> Result<(), Failure> {
    print(&format!("{document}\n"))
}

/// Standard output as rows are written to it. A reader that closes the pipe asked for
/// no more rows: the rest is dropped and the end is quiet (`design/DECISIONS.md`, "A
/// closed pipe").
pub(crate) struct Pipe<'w, W> {
    out: &'w mut W,
    pub(crate) closed: bool,
}

impl<'w, W: Write> Pipe<'w, W> {
    pub(crate) fn new(out: &'w mut W) -> Self {
        Self { out, closed: false }
    }

    /// Writes with `write`, unless the reader closed the pipe.
    pub(crate) fn send(
        &mut self,
        write: impl FnOnce(&mut W) -> io::Result<()>,
    ) -> Result<(), Failure> {
        if self.closed {
            return Ok(());
        }
        match write(self.out) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
                self.closed = true;
                Ok(())
            }
            other => other.map_err(|e| {
                let way = "check that the place it goes to can be written and has room";
                failure::io("write", Path::new("standard output"), &e)
                    .ways(vec![(way.to_owned(), String::new())])
            }),
        }
    }
}
