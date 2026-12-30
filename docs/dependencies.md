# What dependencies do at build time

A build script or a procedural macro runs on the machine of the builder, with the builder's rights.
This page lists each crate of `Cargo.lock` that has one (all features, all targets), and what it
does. **No build script and no macro uses the network.** None writes outside its `OUT_DIR`, except
blake3 on Windows targets (below).

A pull request that adds a crate with a build script or a macro, or a `cargo update` that changes
what one of them does, updates its row. To list these crates, take the packages of `cargo metadata
--all-features` with a target of the kind `custom-build` or `proc-macro`. Then read each `build.rs`
and macro crate.

"Shipped" means that the command line or the Python wheel builds the crate on Linux x86_64. The
other crates are built only for tests, the harness, another target or another host.

| What it does | Crates |
|---|---|
| Reads `CARGO_CFG_*` and other variables that Cargo sets, and prints `cargo:` lines (cfg flags, link search paths). Nothing else | shipped: ahash, crossbeam-deque, crossbeam-epoch, crossbeam-utils, flatbuffers, getrandom 0.4, libm, num-traits, pyo3, pyo3-macros-backend, rayon-core, serde_json; other: generic-array, jsonschema-value, parking_lot_core, portable-atomic, rustls, tiny-keccak, wasm-bindgen, the eight `windows_*` import-library crates |
| Nothing, with the features that we take | shipped: signal-hook (it compiles a C file only with `extended-siginfo-raw`) |
| Runs `$RUSTC --version` (through `$RUSTC_WRAPPER` if set) to choose cfg flags | shipped: libc, paste, quote, zerocopy (which also reads its own `Cargo.toml`), zmij; other: crc32fast, getrandom 0.3, httparse |
| Compiles a probe file with `$RUSTC` into `OUT_DIR` to choose cfg flags | shipped: proc-macro2, rustix |
| Writes generated Rust into `OUT_DIR` from the compiler version or its own data | shipped: serde_core and target-lexicon (and `$RUSTC --version`), snap (its tag and CRC tables); other: crunchy (unrolling macros), ref-cast and serde (and `$RUSTC --version`), rustversion (the compiler version, read by its macro), unicode-general-category (tables) |
| Runs the Python interpreter (`PYO3_PYTHON`, or the one on `PATH`, unless maturin passes `PYO3_CONFIG_FILE`) to learn its version and ABI | shipped: pyo3-ffi, through pyo3-build-config |
| Runs the C compiler | shipped: blake3. With its feature `pure`, which all our uses take, it builds no C: on x86 it only asks the compiler if it supports AVX-512, and on Windows targets it deletes `.asm` files that clang-cl leaves in its own directory. Other: ring (C and assembly, for the TLS of the harness's downloads), iana-time-zone-haiku (C++, on Haiku only) |
| Runs other programs | other: libc (`freebsd-version` on FreeBSD hosts, `emcc -dumpversion` for Emscripten), wasm-bindgen-shared (`git rev-parse HEAD` in its own directory, which fails outside a git checkout; it also hashes two of its source files) |
| Links a prebuilt static library from its package | other: wit-bindgen (`libwit_bindgen_cabi.a`, on wasm32 only) |
| Procedural macro that only transforms tokens | shipped: clap_derive, paste, pyo3-macros, seq-macro, zerocopy-derive; other: ref-cast-impl, serde_derive, strum_macros, wasm-bindgen-macro, windows-implement, windows-interface |
| Procedural macro with an outside input | rustversion (the compiler version, from its build script); const-random-macro, which draws OS randomness at build time for ahash on wasm32 only. So a wasm32 build of the Arrow export of the Python package is not reproducible (`deny.toml`) |

The development packages of the viewer (`viewer/package-lock.json`, ADR 0041) are installed with
`npm ci --ignore-scripts`, so no script of theirs runs at that time.

`tools/check_reproducible.sh` checks that the release binaries are reproducible: two clean builds of
the wheel, and of the command line in it, give the same bytes. The workflow `reproducible.yml` runs
it before each release publishes.

Each wheel and each archive carries the licences of the crates that it links, which
`tools/wheel_inputs.py` gathers from their packages. A crate that comes with no text of its licence
stops the build, unless the licence is Apache-2.0 alone. `tools/check_wheel.py` refuses a wheel whose
binaries name a crate without a text, or that holds a library without one (`libgcc_s`, on musl).
