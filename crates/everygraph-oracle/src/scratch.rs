// SPDX-License-Identifier: Apache-2.0 OR MIT

//! [`Dir`], a directory of a test's own, empty when made and removed when dropped; and on
//! Linux [`small_disk`], a real disk that a test fills.

use std::path::{Path, PathBuf};

/// A directory of a test's own (module documentation).
#[derive(Debug)]
pub struct Dir(PathBuf);

impl Dir {
    /// `root/name-<process id>`, made empty. A test passes its crate's
    /// `env!("CARGO_TARGET_TMPDIR")` as `root`: the build directory's disk, where the
    /// system's temporary directory may be held in memory.
    ///
    /// # Panics
    ///
    /// If the directory cannot be made.
    #[must_use]
    pub fn new(root: impl AsRef<Path>, name: &str) -> Self {
        let path = root.as_ref().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        Self(path)
    }

    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Dir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl std::ops::Deref for Dir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Set in the child process of [`small_disk`], to the directory where the `tmpfs` is.
#[cfg(target_os = "linux")]
const CHILD: &str = "EVERYGRAPH_TEST_TMPFS";
/// Set by CI to an empty `tmpfs` of 256 KiB that this user can write.
#[cfg(target_os = "linux")]
const MOUNTED: &str = "EVERYGRAPH_TEST_SMALL_DISK";

/// A directory of its own on an empty `tmpfs` of 256 KiB, for the test `test` (its name in its
/// binary); `None` in the process that ran the test on one in a child, or could not: the
/// test then returns.
///
/// CI mounts it with `sudo` and names it in `EVERYGRAPH_TEST_SMALL_DISK` (GitHub's Ubuntu
/// 24.04 runners refuse unprivileged user namespaces). There the tests take it one after the
/// other (the group `small-disk` of `.config/nextest.toml`), and the directory goes with its
/// test, a failed one too, so that each finds the disk empty. Elsewhere it is mounted on a
/// directory of `test` under `root` inside an unprivileged user and mount namespace
/// (`unshare`), so it needs no root; where such namespaces are not allowed, this says so.
///
/// # Panics
///
/// If the test failed in the child.
#[cfg(target_os = "linux")]
#[must_use]
pub fn small_disk(root: impl AsRef<Path>, test: &str) -> Option<Dir> {
    let name = test.replace("::", "-");
    let given = |name| std::env::var_os(name).map(PathBuf::from);
    if let Some(disk) = given(CHILD).or_else(|| given(MOUNTED)) {
        return Some(Dir::new(disk, &name));
    }
    let mount = Dir::new(root, &format!("small-{name}"));
    let status = std::process::Command::new("unshare")
        .args(["--user", "--map-root-user", "--mount", "sh", "-c"])
        .arg(r#"mount -t tmpfs -o size=256k none "$1" || exit 77; shift; exec "$@""#)
        .arg("sh")
        .arg(mount.path())
        .arg(std::env::current_exe().expect("the test binary"))
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, mount.path())
        .status();
    match status {
        Ok(s) if s.success() => {}
        // libtest's status for a failed test.
        Ok(s) if s.code() == Some(101) => panic!("{test} failed on the small disk"),
        #[expect(clippy::print_stderr, reason = "a skipped test says why")]
        refused => eprintln!("skipped: no user namespace with a tmpfs here ({refused:?})"),
    }
    None
}
