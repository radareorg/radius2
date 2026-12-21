# Maintaining the Radius2 solver

Both Rust crates are workspace members. Radius2 uses the local safe wrapper, which uses the local FFI crate. Keep the root Cargo.lock as the single lockfile.

## Build and test

On Linux and macOS, Radius2 enables `vendor-lgl`. Cargo compiles the library sources in parallel with a C compiler and archiver. The native build has no network steps or CMake dependency. For an offline build, cache the Rust dependencies first with `cargo fetch --locked`. The workspace tests also require radare2 on PATH.

```sh
cargo build --locked --offline --release -p radius2
cargo test --locked --offline --release --workspace
cargo clippy --locked --offline -p boolector -p boolector-sys --all-targets --all-features -- -D warnings
```

For a smaller executable, use `cargo build --locked --offline --profile compact -p radius2`. Cargo places it in `target/compact`. This profile optimizes both Rust and bundled C for size and strips symbols. Use the standard release profile for performance comparisons.

For just the bindings, use `cargo test -p boolector -p boolector-sys --features vendor-lgl`. Windows retains the external boolector.lib build and compile-only CI. On Unix, setting `BOOLECTOR_NO_VENDOR=1` selects an externally installed library. The override requires a compatible ABI.

Use a workspace build or `cargo install --locked --path radius` for these changes. Publishing Radius2 to crates.io would strip the local paths. Publish compatible forks and update the dependency versions first if registry users need these fixes.

## Sources and local changes

| Component | Origin | Included files |
| --- | --- | --- |
| [boolector](boolector/LICENSE) | boolector 0.4.3, imported in 9a67eee | Rust API with Windows, timeout and bit-vector fixes |
| [boolector-sys](boolector-sys/LICENSE) | boolector-sys 0.7.2, revision `00d1fd4f61aa28fa90b82dc04200e1eb7348dc52` | Rust declarations and generated bindings with a portable callback layout test |
| [Boolector](boolector-sys/boolector/COPYING) | 3.2.2 from the same crate | C library and headers with a local btorconfig.h, a per-query termination reset in btorcore.c and direct scalar constant reads in boolector.c |
| [Lingeling](boolector-sys/lingeling/COPYING) | arminbiere/lingeling `7d5db72420b95ab356c98ca7f7a4681ed2c59c70` | Library sources and local build identification headers |
| [Btor2Tools](boolector-sys/btor2tools/LICENSE.txt) | boolector/btor2tools `1df768d75adfb13a8f922f5ffdd1d58e80cb1cc2` | BTOR2 parser and utility headers |

The original boolector-sys archive had SHA-256 `17f0c2f69c37174fb92110f2949c79ad87f6ab48bf45e2e3220b669c10698093`. Its setup scripts pinned the two supporting libraries above. Preserve the licenses and author lists when refreshing sources.

The [build script](boolector-sys/build.rs) compiles every C file in its listed directories into one archive. Keep executable entry points and alternative SAT backends out of these directories. If you change exported C types, functions or option numbers, update the matching declarations in `src-generated` and test the Rust wrapper in the same change.

The build script enables `bundled_boolector` only when compiling the included C sources. The wrapper uses the local `boolector_get_const_u64` extension for constants up to 64 bits. Wider constants and external libraries use the existing bit-string conversion with overflow checks. Preserve the conditional declaration when regenerating bindings.
