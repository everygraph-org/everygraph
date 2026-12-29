#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Makes the programs to download of a release from its wheels, with nothing but the
standard library (ADR 0045). The program of an archive is the one that `pip install`
gives on that platform, byte for byte.

`matrix` prints the platforms as JSON, for the jobs of `.github/workflows/wheels.yml` and
`reproducible.yml`: the one list of them. PREFIX,... keeps those that start with one.

`pack` writes to OUT one archive for each platform (the program, its licences, the
README), SHA256SUMS over all of them, and RELEASE.md, the page of the release, from
`.github/release.md`. The same wheels and $SOURCE_DATE_EPOCH give the same bytes.

`commands` prints the lines that the page gives for a platform, so that a clean machine
runs what a person reads.

Usage: python3 tools/programs.py matrix [PREFIX,...]
       python3 tools/programs.py pack WHEELS OUT PLATFORM,...
       python3 tools/programs.py commands PLATFORM PAGE
"""

import gzip
import hashlib
import io
import json
import os
import pathlib
import re
import sys
import tarfile
import time
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent

# The platform as wheels name it: the end of the archive's name, the machine that builds
# and tries it, and the Linux systems that try it. Those of manylinux_2_28 are the oldest
# that the wheels support. The program of musllinux links nothing, so it also runs on a
# Linux that is older than those: CentOS 7.
OLDEST = "almalinux:8 debian:10"
ANY = "alpine:3.13 centos:7"
PLATFORMS = {
    "manylinux_x86_64": ("linux-x86_64", "ubuntu-24.04", OLDEST),
    "manylinux_aarch64": ("linux-aarch64", "ubuntu-24.04-arm", OLDEST),
    "musllinux_x86_64": ("linux-musl-x86_64", "ubuntu-24.04", ANY),
    "musllinux_aarch64": ("linux-musl-aarch64", "ubuntu-24.04-arm", ANY),
    "win_amd64": ("windows-x86_64", "windows-latest", ""),
    "macosx_arm64": ("macos-arm64", "macos-latest", ""),
    "macosx_x86_64": ("macos-x86_64", "macos-26-intel", ""),
}
# The platforms whose names stand in the lines of the page, by the word that opens them.
SHOWN = {"linux": "linux-x86_64", "windows": "windows-x86_64", "macos": "macos-arm64"}


def matrix(prefixes: tuple[str, ...]) -> str:
    return json.dumps([
        {"platform": platform, "name": name, "runner": runner, "images": images}
        for platform, (name, runner, images) in PLATFORMS.items() if platform.startswith(prefixes)
    ])


def tar_gz(files: dict[str, bytes], program: str, when: int) -> bytes:
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        for name, content in files.items():
            entry = tarfile.TarInfo(name)
            entry.size, entry.mtime, entry.mode = len(content), when, 0o755 if name == program else 0o644
            archive.addfile(entry, io.BytesIO(content))
    return gzip.compress(raw.getvalue(), mtime=when)


def zipped(files: dict[str, bytes], when: int) -> bytes:
    raw = io.BytesIO()
    with zipfile.ZipFile(raw, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for name, content in files.items():
            archive.writestr(zipfile.ZipInfo(name, time.gmtime(when)[:6]), content, zipfile.ZIP_DEFLATED)
    return raw.getvalue()


def pack(wheels: pathlib.Path, out: pathlib.Path, platforms: list[str]) -> None:
    when = int(os.environ["SOURCE_DATE_EPOCH"])
    out.mkdir(parents=True)
    sums, versions = [], set()
    for platform in platforms:
        system, _, machine = platform.partition("_")
        [wheel] = wheels.glob(f"everygraph-*-cp310-abi3-{system}*_{machine}.whl")
        version = wheel.name.split("-")[1]
        versions.add(version)
        folder = f"everygraph-{version}-{PLATFORMS[platform][0]}"
        with zipfile.ZipFile(wheel) as archive:
            names = archive.namelist()
            [program] = [n for n in names if re.search(r"\.data/scripts/everygraph(\.exe)?$", n)]
            licences = [n for n in names if re.search(r"\.dist-info/licenses/.", n)]
            files = {f"{folder}/{n.rpartition('/')[2]}": archive.read(n) for n in [program, *sorted(licences)]}
        files[f"{folder}/README.md"] = (ROOT / "README.md").read_bytes()
        expected = {"LICENSE-APACHE", "LICENSE-MIT", "LICENSES-CRATES.txt", "LICENSES-RUST-LIBRARY.html"}
        if missing := expected - {n.rpartition("/")[2] for n in files}:
            sys.exit(f"FAILED: {wheel.name} has no {', '.join(sorted(missing))}")
        if platform.startswith("win"):
            name, content = f"{folder}.zip", zipped(files, when)
        else:
            name, content = f"{folder}.tar.gz", tar_gz(files, f"{folder}/everygraph", when)
        (out / name).write_bytes(content)
        sums.append(f"{hashlib.sha256(content).hexdigest()}  {name}\n")
        print(f"{len(content) / 1e6:.1f} MB  {name}  program {hashlib.sha256(files[next(iter(files))]).hexdigest()}")
    [version] = versions
    (out / "SHA256SUMS").write_text("".join(sums), newline="\n")
    page = (ROOT / ".github" / "release.md").read_text(encoding="utf-8")
    (out / "RELEASE.md").write_text(page.replace("VERSION", version), encoding="utf-8", newline="\n")


def commands(platform: str, page: pathlib.Path) -> str:
    """The lines of the first code block under the heading of the system."""
    name = PLATFORMS[platform][0]
    system = name.partition("-")[0]
    block = re.search(rf"^### {system}\b.*?^```\w+\n(.*?)^```$", page.read_text(encoding="utf-8"), re.M | re.S | re.I)
    return block[1].replace(SHOWN[system], name)


def main() -> None:
    match sys.argv[1:]:
        case ["matrix"]:
            print(matrix(("",)))
        case ["matrix", prefixes]:
            print(matrix(tuple(prefixes.split(","))))
        case ["pack", wheels, out, platforms]:
            pack(pathlib.Path(wheels), pathlib.Path(out), platforms.split(","))
        case ["commands", platform, page]:
            sys.stdout.write(commands(platform, pathlib.Path(page)))
        case _:
            sys.exit(__doc__)


if __name__ == "__main__":
    main()
