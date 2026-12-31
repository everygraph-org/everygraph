# ADR 0045: the programs to download are those of the wheels, and they are not signed

- **Status:** accepted
- **Open:** #1045, the words about macOS and Windows that only a person at a screen can try
- **Open:** #105, the release that switches the upload on

## Context

A person with no Python takes one archive from the page of a release. They want to know that it is
the file that we built. macOS and Windows ask one more thing: who signed it. That costs money and
an identity, each year.

## Decision

- **The program of an archive is the `everygraph` command of the wheel of that platform,** byte
  for byte. `tools/programs.py` takes it out of the wheel, with the licences of what it links.
- **Its bytes depend only on the commit and the compiler.** The build keeps the directories of the
  builder and the time out of them, and `tools/check_reproducible.sh` builds twice and compares.
  That is shown for Linux and Windows. No two builds of macOS were compared yet, so the page does
  not say it of macOS.
- **Two checks:** `SHA256SUMS`, and an attestation of GitHub that names the commit and the
  workflow. The attestation is made for a release only, because its public log forgets nothing.
- **A clean machine does what the page says:** `.github/workflows/wheels.yml` takes the lines of
  the page of the release and runs them on each platform.
- **The programs of version 0.1 are not signed** with a certificate of Apple or for Windows. The
  page says what the system shows, and what to do.

## Why

- One build has one set of tests: the hashes of the wheels hold for the archives.
- ripgrep and Ruff publish such archives with checksums. A checksum on the same page finds a
  damaged file, but not a page that somebody changed: the attestation finds that too.
- Lost: a build of its own for the archives. It would be a second program to test, and `pip` and
  the archive could give other bytes.

### What signing takes

Prices of 29 December 2026, without tax.

| | Price | Who can hold it | What it spares the user |
|---|---|---|---|
| [Apple Developer Program](https://developer.apple.com/programs/enroll/): a Developer ID and the notarization | 99 USD a year. [Free](https://developer.apple.com/support/fee-waiver/) for a recognized nonprofit, never for a person | a person, under their legal name; or a legal entity with a D-U-N-S number | the whole step on macOS |
| [SignPath Foundation](https://signpath.org/terms), for Windows | free | an open-source project that is already released in the form to sign. The publisher that Windows shows is SignPath Foundation | see below |
| [Azure Artifact Signing](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart), for Windows | [from 9.99 USD a month](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation) | an organization in the USA, Canada, the EU, the UK and eight other countries; a person only in the USA or Canada | see below |
| [Certum Open Source Code Signing](https://shop.certum.eu/code-signing.html) in the cloud, for Windows | 49 EUR for a certificate | a person, for open source | see below |

- **On Windows a signature does not end the warning at once.** [Microsoft
  says](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation)
  that a signed file warns too until it has a reputation, also with an EV certificate. The
  signature shows the name of the publisher, and lets a reputation pass from one version to the
  next; without it each version starts at zero.
- **[Smart App Control](https://support.microsoft.com/en-us/windows/smart-app-control-frequently-asked-questions-285ea03d-fa88-4d56-882e-6698afdb7003)
  of Windows 11 is the harder case:** where it is on, it blocks a program that is not signed and
  that it does not know, and has no exception for one program.
- A signature changes the bytes of the program. The reproducible build then compares the program
  before it is signed, and the page says so.

**Recommendation.** Sign nothing for the pre-release and version 0.1: `pip install everygraph` has
no such step, and the page covers the rest. After the first release, ask SignPath Foundation: it is
free, needs no company, and asks for a release that exists. Take the membership of Apple when users
of macOS report that they stop at the first start, or when the project has a legal entity, whose
name then stands on the program in the place of a person's.

## Consequences

- A release needs every wheel before its archives.
- The wheels carry the licences of the crates and of Rust's standard library too.
- The page of the release has a part on macOS and on Windows that a signature would remove.

## What would change it

- Reports of users who stopped at the warning, or at Smart App Control.
- A legal entity for the project (#115), which can hold a certificate and may get Apple's for free.
- A package manager (Homebrew, WinGet) that brings most of these users.
