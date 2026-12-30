#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Puts beside the Python package what its wheels and its source distribution take from
the rest of the repository; maturin finds all of it by its names:

- the two licences, as LICENSE-APACHE and LICENSE-MIT;
- for a wheel, the licences of what the command and the module link: LICENSES-CRATES.txt,
  and LICENSES-RUST-LIBRARY.html, which the compiler brings for its standard library. On musl
  also LICENSES-LIBGCC.txt: the wheel gets a copy of libgcc_s, which the module links;
- the `everygraph` command, built here, in `everygraph._native.data/scripts`: an installer
  puts what is there beside the interpreter's own commands.

The command needs nothing that a clean system lacks: no libgcc_s on glibc, nothing at all
on musl (Rust links it statically there), no Visual C++ runtime on Windows, only
libSystem on macOS.
`tools/check_wheel.py` lists what it links.

The bytes of the command do not depend on the builder's directories or on the time of the
build (`tools/check_reproducible.sh`), so anybody can make the same ones. On macOS two builds
were not compared yet.

Run it in a checkout that is thrown away: `.github/workflows/wheels.yml` does.

Usage: python3 tools/wheel_inputs.py [--licences-only]
"""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PACKAGE = ROOT / "crates" / "everygraph-py"


def output(*command: str) -> str:
    return subprocess.run(command, check=True, capture_output=True, encoding="utf-8", cwd=ROOT).stdout


def rustflags(target: pathlib.Path) -> list[str]:
    """The flags that keep the builder's home out of the command (a panic names the source
    file of its crate), and link it without the runtime libraries of the compiler."""
    cargo_home = os.environ.get("CARGO_HOME", pathlib.Path.home() / ".cargo")
    return [f"--remap-path-prefix={cargo_home}=/cargo", *link_flags(target)]


def link_flags(target: pathlib.Path) -> list[str]:
    if sys.platform == "win32":
        # /Brepro: a hash of the content where the linker writes the time and a random number.
        return ["-Ctarget-feature=+crt-static", "-Clink-arg=/Brepro"]
    if sys.platform == "darwin":
        # Dependencies name iconv and CoreFoundation, which the command never calls.
        return ["-Clink-arg=-Wl,-dead_strip_dylibs"]
    if "linux-gnu" not in output("rustc", "-vV"):
        return []
    # The standard library asks the linker for `-lgcc_s`, the shared unwinder. This linker
    # script, found first, answers with the static one.
    libraries = target / "static-unwinder"
    libraries.mkdir(parents=True, exist_ok=True)
    (libraries / "libgcc_s.so").write_text("INPUT(-lgcc_eh -lgcc)\n")
    return [f"-Lnative={libraries}"]


def linked_crates() -> list[dict]:
    """The packages of the registry that the command and the module link on this platform:
    no build script, no macro, no dependency of a test."""
    host = re.search(r"^host: (\S+)$", output("rustc", "-vV"), re.M)[1]
    graph = json.loads(output("cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", host))
    packages = {p["id"]: p for p in graph["packages"]}
    dependencies = {n["id"]: n["deps"] for n in graph["resolve"]["nodes"]}
    seen = {i for i, p in packages.items() if p["source"] is None and p["name"] in ("everygraph-cli", "everygraph-py")}
    todo = list(seen)
    while todo:
        for d in dependencies[todo.pop()]:
            macro = any("proc-macro" in t["kind"] for t in packages[d["pkg"]]["targets"])
            if d["pkg"] not in seen and not macro and any(k["kind"] is None for k in d["dep_kinds"]):
                seen.add(d["pkg"])
                todo.append(d["pkg"])
    return sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))


def crate_licences(crates: list[dict]) -> str:
    """The licence and the notices of each crate, a text that several share once."""
    users: dict[str, list[str]] = {}
    for crate in crates:
        directory = pathlib.Path(crate["manifest_path"]).parent
        files = sorted(f for f in directory.iterdir() if re.match(r"(?i)(un)?licen[cs]e|copying|copyright|notice", f.name) and f.is_file())
        if not files and crate["license"] == "Apache-2.0":  # its text is the same for everybody
            files = [ROOT / "LICENSE-APACHE"]
        if not files:
            sys.exit(f"FAILED: {crate['name']} {crate['version']} ({crate['license']}) comes with no text of its licence")
        for file in files:
            text = file.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip("\n")
            users.setdefault(text, []).append(f"{crate['name']} {crate['version']} ({crate['license']}), {file.name}")
    line = "=" * 80
    parts = [f"{line}\n" + "\n".join(names) + f"\n{line}\n\n{text}\n" for text, names in users.items()]
    return f"The licences and notices of the {len(crates)} crates that Everygraph links.\n\n" + "\n".join(parts)


def libgcc_licence() -> str:
    """The licence of the libgcc_s of this Alpine, and where its source is."""
    [package] = output("apk", "info", "-e", "-v", "libgcc").split()
    head = f"""\
The wheel for musl holds a copy of libgcc_s, a runtime library of GCC, in everygraph.libs: that of
the package {package} of Alpine Linux. Its licence is the GNU General Public License,
version 3 or later, with the GCC Runtime Library Exception, version 3.1. Both texts follow.

Its source is that of GCC, https://ftp.gnu.org/gnu/gcc/, with the changes of Alpine: the file
main/gcc/APKBUILD of https://gitlab.alpinelinux.org/alpine/aports names both for each version.
"""
    line = "=" * 80
    texts = [(ROOT / "tools" / "libgcc" / name).read_text(encoding="utf-8") for name in ("COPYING.RUNTIME", "COPYING3")]
    return f"\n{line}\n\n".join([head, *texts])


def main() -> None:
    for name in ("LICENSE-APACHE", "LICENSE-MIT"):
        shutil.copyfile(ROOT / name, PACKAGE / name)
    if sys.argv[1:] == ["--licences-only"]:
        return
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    (PACKAGE / "LICENSES-CRATES.txt").write_text(crate_licences(linked_crates()), encoding="utf-8")
    library = pathlib.Path(output("rustc", "--print", "sysroot").strip()) / "share/doc/rust/COPYRIGHT-library.html"
    shutil.copyfile(library, PACKAGE / "LICENSES-RUST-LIBRARY.html")
    if "linux-musl" in output("rustc", "-vV"):
        (PACKAGE / "LICENSES-LIBGCC.txt").write_text(libgcc_licence(), encoding="utf-8")
    env = {**os.environ, "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(rustflags(target))}
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "everygraph-cli"], check=True, cwd=ROOT, env=env)
    name = "everygraph.exe" if sys.platform == "win32" else "everygraph"
    scripts = PACKAGE / "everygraph._native.data" / "scripts"
    scripts.mkdir(parents=True, exist_ok=True)
    shutil.copy2(target / "release" / name, scripts / name)


if __name__ == "__main__":
    main()
