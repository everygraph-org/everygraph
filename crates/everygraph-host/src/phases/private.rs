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

/// Lets those read the file `map` who read the file `graph`, and nobody else, as far as the file
/// system has readers of a file. Windows gives a file those of its directory.
pub(super) fn read_as(graph: &Path, map: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, chown};
        let graph = std::fs::metadata(graph)?;
        let has_group = chown(map, None, Some(graph.gid())).is_ok();
        let mode = std::fs::Permissions::from_mode(mode(graph.mode(), has_group));
        // Where that is refused, the map is as private as it was made.
        let _ = std::fs::set_permissions(map, mode);
    }
    #[cfg(not(unix))]
    let _ = (graph, map);
    Ok(())
}

/// The mode of a map whose graph has the mode `graph`: without what its group may do where the map
/// does not have that group, for its own is not the one that reads the graph.
#[cfg(unix)]
fn mode(graph: u32, has_group: bool) -> u32 {
    graph & if has_group { 0o777 } else { 0o707 }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_group_that_does_not_read_the_graph_does_not_read_the_map() {
        for (graph, with, without) in [
            (0o100_640, 0o640, 0o600),
            (0o100_664, 0o664, 0o604),
            (0o100_400, 0o400, 0o400),
        ] {
            assert_eq!([mode(graph, true), mode(graph, false)], [with, without]);
        }
    }

    /// The files of a process have the mode that they have, for root too.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_system_that_keeps_its_modes_ends_no_map() {
        let (graph, map) = (Path::new("/proc/self/exe"), Path::new("/proc/self/status"));
        let mode = std::fs::metadata(map).unwrap().permissions();
        assert!(std::fs::set_permissions(map, mode).is_err());
        read_as(graph, map).unwrap();
    }
}
