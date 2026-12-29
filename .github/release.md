## Take the program, without Python

`everygraph` is one program. It needs no Rust and no Python, and nothing is installed. With Python,
`pip install everygraph` gives the same program and the module.

| Your system | File |
|---|---|
| Linux on x86-64 | `everygraph-VERSION-linux-x86_64.tar.gz` |
| Linux on ARM | `everygraph-VERSION-linux-aarch64.tar.gz` |
| Alpine, or an older Linux, on x86-64 | `everygraph-VERSION-linux-musl-x86_64.tar.gz` |
| Alpine, or an older Linux, on ARM | `everygraph-VERSION-linux-musl-aarch64.tar.gz` |
| macOS on Apple silicon | `everygraph-VERSION-macos-arm64.tar.gz` |
| macOS on Intel | `everygraph-VERSION-macos-x86_64.tar.gz` |
| Windows on x86-64 | `everygraph-VERSION-windows-x86_64.zip` |

Take the file for your system and `SHA256SUMS` into one directory, and open a terminal there. The
lines below check the file, unpack it and start the program. On another machine of the same system,
write the name of its file. The check must say `OK` (on Windows, `True`). If it does not, delete the
file and take it again.

### Linux

```sh
grep linux-x86_64 SHA256SUMS | sha256sum -c
tar -xzf everygraph-VERSION-linux-x86_64.tar.gz
cd everygraph-VERSION-linux-x86_64
./everygraph --version
```

The oldest systems are those with glibc 2.28: Debian 10, Ubuntu 20.04, Red Hat Enterprise Linux 8.
On an older one, take the file for Alpine: its program needs nothing from the system.

### macOS

```sh
grep macos-arm64 SHA256SUMS | shasum -a 256 -c
tar -xzf everygraph-VERSION-macos-arm64.tar.gz
cd everygraph-VERSION-macos-arm64
xattr -d com.apple.quarantine everygraph
./everygraph --version
```

`xattr` removes the mark that the browser put on the file; `No such xattr` means that there was none.
**With the mark, macOS stops the program,** because it has no paid signature: "“everygraph” Not
Opened. Apple could not verify “everygraph” is free of malware". There the other way is "Done", then
System Settings, "Privacy & Security", "Open Anyway", within an hour. With `pip install everygraph`
there is no such step.

### Windows

```powershell
(Get-FileHash everygraph-VERSION-windows-x86_64.zip).Hash -eq ((Select-String windows-x86_64 SHA256SUMS).Line -split ' ')[0]
Expand-Archive everygraph-VERSION-windows-x86_64.zip .
cd everygraph-VERSION-windows-x86_64
.\everygraph --version
```

These lines start the program without a warning. **Unpacked in the Explorer and started with a double
click,** it is stopped by a window, because it has no paid signature: "Windows protected your PC",
where you choose "More info" and "Run anyway", or "The publisher could not be verified", where you
choose "Run". `Unblock-File everygraph.exe` removes the cause. With `pip install everygraph` there is
no such step.

Where Smart App Control of Windows 11 is on, Windows can block every program that is not signed,
that of `pip` too, and has no way to allow one.

### Where the file was built

`SHA256SUMS` finds a damaged file. The attestation of GitHub says that this repository built it, from
which commit. With the [command line of GitHub](https://cli.github.com):

```sh
gh attestation verify everygraph-VERSION-linux-x86_64.tar.gz --repo everygraph-org/everygraph
```

Anybody can build the programs for Linux and Windows again, byte for byte:
`tools/check_reproducible.sh` in the source says how.
