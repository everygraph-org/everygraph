#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Puts beside the Python package what its wheels and its source distribution take from
the rest of the repository; maturin finds both by their names:

- the two licences, as LICENSE-APACHE and LICENSE-MIT;
- the `everygraph` command, built here, in `everygraph._native.data/scripts`: an installer
  puts what is there beside the interpreter's own commands.

The command needs nothing that a clean system lacks: no libgcc_s on glibc, nothing at all
on musl (Rust links it statically there), no Visual C++ runtime on Windows, only
libSystem on macOS.
`tools/check_wheel.py` lists what it links.

Run it in a checkout that is thrown away: `.github/workflows/wheels.yml` does.

Usage: python3 tools/wheel_inputs.py [--licences-only]
"""

import os
import pathlib
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PACKAGE = ROOT / "crates" / "everygraph-py"


def rustflags(target: pathlib.Path) -> list[str]:
    """The flags that link the command without the runtime libraries of the compiler."""
    if sys.platform == "win32":
        return ["-Ctarget-feature=+crt-static"]
    if sys.platform == "darwin":
        # Dependencies name iconv and CoreFoundation, which the command never calls.
        return ["-Clink-arg=-Wl,-dead_strip_dylibs"]
    host = subprocess.run(["rustc", "-vV"], check=True, capture_output=True, text=True, cwd=ROOT).stdout
    if "linux-gnu" not in host:
        return []
    # The standard library asks the linker for `-lgcc_s`, the shared unwinder. This linker
    # script, found first, answers with the static one.
    libraries = target / "static-unwinder"
    libraries.mkdir(parents=True, exist_ok=True)
    (libraries / "libgcc_s.so").write_text("INPUT(-lgcc_eh -lgcc)\n")
    return [f"-Lnative={libraries}"]


def main() -> None:
    for name in ("LICENSE-APACHE", "LICENSE-MIT"):
        shutil.copyfile(ROOT / name, PACKAGE / name)
    if sys.argv[1:] == ["--licences-only"]:
        return
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    env = {**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(rustflags(target))}
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "everygraph-cli"], check=True, cwd=ROOT, env=env)
    name = "everygraph.exe" if sys.platform == "win32" else "everygraph"
    scripts = PACKAGE / "everygraph._native.data" / "scripts"
    scripts.mkdir(parents=True, exist_ok=True)
    shutil.copy2(target / "release" / name, scripts / name)


if __name__ == "__main__":
    main()
