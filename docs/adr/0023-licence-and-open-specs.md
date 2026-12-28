# ADR 0023: the code is Apache-2.0 OR MIT, and the file formats are published

- **Status:** accepted

## Context

Companies and other projects depend on an engine only if its licence lets them. A file lives
longer than the program that wrote it only if its format is written down.

## Decision

- The code is licensed Apache-2.0 OR MIT.
- **Each format on disk has a specification** in `docs/spec/`, in the same change as its code. A
  reader can be written from the text alone.
- Every dependency has a licence that fits. `deny.toml` lists them, and names one by one the few
  crates that are an exception.

## Why

- Kùzu was bought and archived, and left its users with a fork. Memgraph moved a library to a
  licence that is not open. An open licence and an open format are what a user keeps in such a
  case.

## Consequences

- A pull request that changes a format changes its specification.
- The check of the licences covers the dependencies of the tests too.

## What would change it

- Something that the product needs exists only under a licence that does not fit.
- A foundation that the project joins (#115) asks for another licence.
