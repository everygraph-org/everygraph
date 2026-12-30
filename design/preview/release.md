# The page of a release

What a person reads who takes `everygraph` without Python (#1125). The text is
[`.github/release.md`](../../.github/release.md), with `VERSION` in the place of the number: GitHub
shows it as it is there. The notes of the release (#1045) stand above it. The rules are in
[`../DECISIONS.md`](../DECISIONS.md#the-page-of-a-release).

**The files, as GitHub lists them under the page:**

```text
everygraph-0.1.0-linux-aarch64.tar.gz
everygraph-0.1.0-linux-musl-aarch64.tar.gz
everygraph-0.1.0-linux-musl-x86_64.tar.gz
everygraph-0.1.0-linux-x86_64.tar.gz
everygraph-0.1.0-macos-arm64.tar.gz
everygraph-0.1.0-macos-x86_64.tar.gz
everygraph-0.1.0-windows-x86_64.zip
SHA256SUMS
```

**In an archive,** one directory with the name of the archive:

```text
everygraph            the program (everygraph.exe on Windows)
README.md
LICENSE-APACHE, LICENSE-MIT
LICENSES-CRATES.txt, LICENSES-RUST-LIBRARY.html
```

| Choice | Not taken, and why |
|---|---|
| One `SHA256SUMS` | A `.sha256` beside each archive, as ripgrep and Ruff do: seven more files in a list that a person has to read |
| `grep NAME SHA256SUMS \| sha256sum -c` | `sha256sum --ignore-missing`: Alpine and CentOS 7 do not have it |
| "Alpine, or an older Linux" | "musl": the word says nothing to who looks for their system |
| The lines for the terminal on macOS and Windows | A double click: a program of the command line shows a window that closes at once |
