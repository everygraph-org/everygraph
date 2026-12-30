#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Checks an installed wheel of the Python package, with nothing but the standard library.

`run`, by the interpreter that the wheel is installed for: looks for the licence of each
crate and library that the wheel holds, ingests a small file, runs PageRank and the connected components, and prints one line per result,

    wheel-hash PLATFORM PYTHON OPERATION SHA-256

then reads the same graph from many threads at once, does the same work with the
`everygraph` command that the wheel installed, and lists the libraries that command
links. It fails when two of its own results differ, when a free-threaded interpreter
took the GIL back, when the command links more than the system's C library, or when a
licence is missing. With --no-command it checks what the source distribution installs, which
has neither the command nor the licences of the crates.

`compare`, once: reads the logs of every platform and fails unless each platform and
Python named has each result, with the hash of the first platform.

`table` writes that small file, for a machine without Python. `program` prints the lines
of `run`, with the Python `program`, for the tables that the command wrote there.

Usage: python3 tools/check_wheel.py run [--no-command]
       python3 tools/check_wheel.py compare --platforms P,... --pythons V,... LOG...
       python3 tools/check_wheel.py table FILE
       python3 tools/check_wheel.py program PLATFORM DIRECTORY
"""

import concurrent.futures
import csv
import hashlib
import importlib.metadata
import pathlib
import platform
import re
import shutil
import subprocess
import sys
import sysconfig
import tempfile

OPERATIONS = {"pagerank": float, "components": int}
THREADS = 8
FREE_THREADED = bool(sysconfig.get_config_var("Py_GIL_DISABLED"))

# What the command may link, by system. glibc is several files; on Windows the names are
# parts of the system (the Visual C++ runtime, vcruntime and msvcp, is not).
SYSTEM_LIBRARIES = {
    "Linux": r"linux-vdso\.so\.1|ld-linux[-\w]*\.so\.\d|lib(c|m|dl|pthread|rt)\.so\.\d|(ld-musl|libc\.musl)-\w+\.so\.1",
    "Darwin": r"/usr/lib/libSystem\.B\.dylib",
    "Windows": r"(?i)(kernel32|ntdll|advapi32|ws2_32|userenv|bcrypt|bcryptprimitives|api-ms-win-core-[-\w]+)\.dll",
}

# The files of the licences that every wheel carries, and that of each library that a tool
# copies into one, with the words that its text must have.
LICENCES = {"LICENSE-APACHE", "LICENSE-MIT", "LICENSES-CRATES.txt", "LICENSES-RUST-LIBRARY.html"}
LIBRARY_LICENCES = {
    "libgcc_s": ("LICENSES-LIBGCC.txt", ["GNU GENERAL PUBLIC LICENSE", "GCC RUNTIME LIBRARY EXCEPTION"]),
}


def platform_label() -> str:
    """The platform as wheels name it, without the versions: `musllinux_aarch64`."""
    system, machine = platform.system(), platform.machine().lower()
    if system == "Linux":
        musl = "musl" in (sysconfig.get_config_var("HOST_GNU_TYPE") or "")
        return f"{'musllinux' if musl else 'manylinux'}_{machine}"
    return f"{'macosx' if system == 'Darwin' else 'win'}_{machine}"


def graph_file(path: pathlib.Path) -> None:
    """A skewed graph of 2,000 nodes at most and 12,000 lines, with self-loops and
    repeated edges, from a generator that every Python computes alike."""
    state, lines = 82, ["a,b"]
    for _ in range(12_000):
        ends = []
        for _ in range(2):
            state = (state * 6364136223846793005 + 1442695040888963407) % 2**64
            ends.append(2000 * (state >> 33) ** 3 // 2**93)
        lines.append(f"{ends[0]},{ends[1]}")
    path.write_text("\n".join(lines) + "\n")


def digest(rows) -> str:
    """The hash of a result: every node with its value, a float by its bits."""
    text = "".join(f"{n} {v.hex() if isinstance(v, float) else v}\n" for n, v in rows)
    return hashlib.sha256(text.encode()).hexdigest()


def table_digest(file: pathlib.Path, value: type) -> str:
    """The hash of a result that the command wrote as CSV."""
    with file.open(newline="") as lines:
        return digest((node, value(v)) for node, v in list(csv.reader(lines))[1:])


def rows(table) -> list:
    return table._native.rows(0, table.num_rows)


def check_package(file: pathlib.Path) -> dict[str, str]:
    import everygraph as eg

    if FREE_THREADED and sys._is_gil_enabled():
        sys.exit("FAILED: importing everygraph turned the GIL on")
    print(f"everygraph {eg.__version__}, {pathlib.Path(eg._native.__file__).name}, Python {sys.version}")
    g = eg.read(file, progress=False)
    hashes = {op: digest(rows(getattr(g, op)(progress=False))) for op in OPERATIONS}

    # One graph, read from every thread at once: one node at a time, and the whole graph.
    degrees = dict(row[:2] for row in rows(g.degrees(progress=False)))
    nodes = list(degrees)

    def ask(thread: int) -> None:
        for node in nodes[thread::THREADS]:
            [found] = rows(g.degrees([node], progress=False))
            if found[:2] != (node, degrees[node]):
                raise AssertionError(f"node {node}: {found}, not {degrees[node]}")
        for op, expected in hashes.items():
            if digest(rows(getattr(g, op)(progress=False))) != expected:
                raise AssertionError(f"{op} on thread {thread} gave other bits")

    with concurrent.futures.ThreadPoolExecutor(THREADS) as pool:
        list(pool.map(ask, range(THREADS)))
    print(f"{len(nodes)} questions about one node and {THREADS * len(hashes)} runs from {THREADS} threads: the same answers")
    return hashes


def check_licences() -> None:
    """The binaries say what they hold: a panic names the source file of its crate."""
    files = importlib.metadata.files("everygraph")
    texts = {f.name: f.read_text(encoding="utf-8") for f in files if "licenses" in f.parts}
    if missing := LICENCES - {name for name, text in texts.items() if text.strip()}:
        sys.exit(f"FAILED: the wheel has no {', '.join(sorted(missing))}")

    # A heading of LICENSES-CRATES.txt: the crates, one on a line, between two rules, then a text.
    headings = re.findall(r"^={80}\n((?:\S+ \S+ \(.*\n)+)={80}\s+(?=[^=\s])", texts["LICENSES-CRATES.txt"], re.M)
    with_text = {" ".join(line.split()[:2]) for heading in headings for line in heading.splitlines()}
    source = rb"registry[/\\]+src[/\\]+[^/\\\0]+[/\\]+([\w-]+?)-(\d+\.\d+\.\d+[\w.+-]*)[/\\]"
    for file in files:
        name = file.name
        if name.startswith("_native.") and not name.endswith(".pyi") or name in ("everygraph", "everygraph.exe"):
            crates = {b" ".join(found).decode() for found in re.findall(source, file.locate().read_bytes())}
            if not crates or crates - with_text:
                sys.exit(f"FAILED: {name} names no crate, or some without a licence: {sorted(crates - with_text)}")
            print(f"{name} names {len(crates)} crates, each with its licence among those of {len(with_text)}")
        elif re.search(r"\.(so[.\d]*|dylib|dll)$", name):
            library = re.split(r"[-.]", name)[0]
            if library not in LIBRARY_LICENCES:
                sys.exit(f"FAILED: the wheel holds {name}, whose licence is not in LIBRARY_LICENCES")
            licence, words = LIBRARY_LICENCES[library]
            if not all(word in texts.get(licence, "") for word in words):
                sys.exit(f"FAILED: the wheel holds {name} and not its licence, {licence}")
            print(f"{name} comes with {licence}")


def linked_libraries(command: str) -> list[str]:
    system = platform.system()
    if system == "Darwin":
        out = subprocess.run(["otool", "-L", command], check=True, capture_output=True, text=True).stdout
        names = [line.split()[0] for line in out.splitlines()[1:]]
    elif system == "Windows":
        where = r"C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe"
        found = subprocess.run([where, "-latest", "-find", r"**\Hostx64\x64\dumpbin.exe"],
                               check=True, capture_output=True, text=True).stdout.split("\n")[0].strip()
        out = subprocess.run([found, "/nologo", "/dependents", command], check=True, capture_output=True, text=True).stdout
        names = re.findall(r"^\s+(\S+\.dll)\s*$", out, re.M | re.I)
    else:
        # A static binary: glibc's ldd exits with 1 and says so, musl's names only its loader.
        done = subprocess.run(["ldd", command], capture_output=True, text=True)
        out = done.stdout + done.stderr
        names = [line.split()[0].rpartition("/")[2] for line in done.stdout.splitlines() if "(0x" in line]
        if not names and not re.search(r"statically linked|not a (valid )?dynamic", out, re.I):
            sys.exit(f"FAILED: ldd says neither libraries nor a static binary: {out}")
    print(f"linked libraries of {command}:\n{out.rstrip()}")
    return names


def check_command(file: pathlib.Path, hashes: dict[str, str]) -> None:
    command = shutil.which("everygraph")
    if command is None:
        sys.exit("FAILED: the wheel installed no `everygraph` command")

    def run(*arguments) -> str:
        done = subprocess.run([command, *map(str, arguments)], cwd=file.parent, capture_output=True, text=True, encoding="utf-8")
        if done.returncode != 0:
            sys.exit(f"FAILED: everygraph {' '.join(map(str, arguments))}: {done.stdout}{done.stderr}")
        return done.stdout.strip()

    print(run("--version"))
    more = [n for n in linked_libraries(command) if not re.fullmatch(SYSTEM_LIBRARIES[platform.system()], n)]
    if more:
        sys.exit(f"FAILED: the command links more than the system's C library: {more}")
    run("ingest", file)
    for op, value in OPERATIONS.items():
        out = file.with_name(f"{op}.csv")
        run("run", op, file.with_suffix(".eg"), "--out", out)
        found = table_digest(out, value)
        if found != hashes[op]:
            sys.exit(f"FAILED: {op}: the command gave {found}, the package {hashes[op]}")
    print("the command gives the hashes of the package")


def run(command: bool) -> None:
    if command:
        check_licences()
    version = f"{sys.version_info.major}.{sys.version_info.minor}{'t' if FREE_THREADED else ''}"
    with tempfile.TemporaryDirectory() as directory:
        file = pathlib.Path(directory) / "small.csv"
        graph_file(file)
        hashes = check_package(file)
        for op, value in hashes.items():
            print(f"wheel-hash {platform_label()} {version} {op} {value}", flush=True)
        if command:
            check_command(file, hashes)


def compare(platforms: list[str], pythons: list[str], logs: list[str]) -> None:
    found: dict[tuple[str, str, str], set[str]] = {}
    for log in logs:
        text = pathlib.Path(log).read_text(encoding="utf-8", errors="replace")
        for label, version, op, value in re.findall(r"wheel-hash (\S+) (\S+) (\S+) ([0-9a-f]{64})", text):
            found.setdefault((label, version, op), set()).add(value)
    failed = False
    for op in OPERATIONS:
        expected = found.get((platforms[0], pythons[0], op), set())
        print(f"{op}: {' '.join(expected)} on {platforms[0]}")
        for label in platforms:
            for version in pythons:
                got = found.get((label, version, op), set())
                if len(got) != 1 or got != expected:
                    failed = True
                    print(f"FAILED: {op} on {label}, Python {version}: {' '.join(sorted(got)) or 'no result'}")
    if failed:
        sys.exit(1)
    print(f"the same hashes on {len(platforms)} platforms and {len(pythons)} Pythons")


def main() -> None:
    match sys.argv[1:]:
        case ["run"]:
            run(command=True)
        case ["run", "--no-command"]:
            run(command=False)
        case ["compare", "--platforms", platforms, "--pythons", pythons, *logs] if logs:
            compare(platforms.split(","), pythons.split(","), logs)
        case ["table", file]:
            graph_file(pathlib.Path(file))
        case ["program", label, directory]:
            for op, value in OPERATIONS.items():
                print(f"wheel-hash {label} program {op} {table_digest(pathlib.Path(directory) / f'{op}.csv', value)}")
        case _:
            sys.exit(__doc__)


if __name__ == "__main__":
    main()
