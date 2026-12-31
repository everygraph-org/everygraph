// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Who reads the files of a map: they have what the graph has, and tell it to nobody else.

use std::fs::File;
use std::io;
use std::path::Path;

/// Makes the file `path` where it is not there, empty and for its user alone: what is written in it
/// is no longer than the work and has no reader.
pub(super) fn private(path: &Path) -> io::Result<()> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// Lets those read the file `map` who read the file `graph`, and nobody else. Windows gives a file the
/// readers of its directory.
pub(super) fn read_as(graph: &Path, map: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, chown};
        let graph = std::fs::metadata(graph)?;
        // Another group is not the one that reads the graph.
        let group = match chown(map, None, Some(graph.gid())) {
            Ok(()) => 0o070,
            Err(_) => 0,
        };
        let mode = graph.mode() & (0o707 | group);
        std::fs::set_permissions(map, std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (graph, map);
    Ok(())
}
