# Removing Boolector from Radius2

Replace Boolector in both the execution engine and `radius2 --solve` with
[`radius-solver`](solver/README.md). Keep Boolector as the default until
the correctness and performance checks below pass. The replacement solver
must remain safe Rust with no C build step or FFI.

**Start here** — capture the current behavior in phase 1. Commit each
completed item separately and record its test or measurement beside it.
Keep this checklist current as changes land.

## 0. Existing foundations

- [x] Implement incremental CDCL, assumptions, scopes and model queries in the standalone Rust solver.
- [x] Support wide model enumeration and unsigned bounds in both solver APIs.
- [x] Add Radius2 regression tests for wide registers, aliases, indexed operands, SIMD and floating-point operations.
- [x] Document [execution limits](doc/execution-limits.md) and the [CLI query contract](doc/solve.md).

These are separate implementations today. The Rust solver has yet to run
the Radius2 engine or CLI test suite as its backend.

## 1. Capture the Boolector baseline

- [ ] Inventory every solver operation used by the engine and the independent parser in [smt.rs](radius/src/smt.rs). Map each to a Rust implementation or a missing test.
- [ ] Record public API dependencies on `Solver::btor`, `BitVec`, `SolverResult`, `BVSolution` and `value_to_bv`. Identify callers that need migration examples.
- [ ] Save reproducible inputs and expected outcomes for SAT, UNSAT, incomplete execution, invalid input and timeouts. Include CLI exit codes and JSON output.
- [ ] Run the commands below. Record the commit, Rust and radare2 versions, platform, timings, peak memory and counts of inconclusive results.

## 2. Connect the Rust solver

- [ ] Define Radius2-owned types for terms, models, results and query errors. Keep backend-specific conversions inside the solver layer.
- [ ] Move direct Boolector calls out of [value.rs](radius/src/value.rs) and route [solver.rs](radius/src/solver.rs) through the shared interface.
- [ ] Route `--solve` through the same interface. Preserve input validation, model formatting and timeout behavior.
- [ ] Add a temporary build selection for each backend. Verify the Rust-only Radius2 build excludes both Boolector crates from its dependency tree.
- [ ] Add CI jobs that run the same fixtures with each backend. Print the selected backend and retain any failing inputs.

## 3. Prove correctness before changing the default

- [ ] Compare bit-vector operations at widths 1, 8, 32, 64, 65, 128, 129, 256 and 512 where supported. Include signed arithmetic, division by zero, oversized shifts, extraction, extension and concatenation.
- [ ] Exercise repeated assumptions, push/pop, reset, cloned states, duplication and expression translation. Verify that contradictory sibling paths stay independent.
- [ ] Validate each SAT model against the original constraints. Compare complete enumeration sets without depending on order. Check unsigned bounds and partial results when limits apply.
- [ ] Confirm timeouts and decision limits propagate as inconclusive. Verify a later check can succeed and no path is discarded as UNSAT after an inconclusive check.
- [ ] Run symbolic address reads and writes at, below and above `EvalMax`. Preserve incomplete results and byte ordering.
- [ ] Run [decoded vector tests](radius/src/vector_tests.rs) on both backends. Check alias writes, upper lanes, masks and 512-bit register round trips.
- [ ] Run [floating-point tests](radius/src/float.rs) on both backends. Include symbolic inputs, special values, rounding modes, conversions, square root and fused multiply-add.
- [ ] Compare CLI and library outcomes across the baseline corpus. Reduce every discrepancy to a regression test. Require zero unexplained SAT/UNSAT disagreements, invalid models or lost paths.

## 4. Measure cost and resolve regressions

- [ ] Set acceptable runtime, memory and inconclusive-result budgets from the baseline before evaluating the switch.
- [ ] Measure both backends on identical release workloads. Include repeated checks, state cloning, wide arithmetic, symbolic memory and packed floating point. Report median and worst-case timings across repeated runs.
- [ ] Investigate new `Unknown` outcomes, including the Rust solver's default 100,000-decision limit. Record any changes to resource limits.
- [ ] Fix workloads outside the agreed budgets and rerun phase 3. Attach the comparison and remaining trade-offs here.

## 5. Switch, then remove Boolector

- [ ] Make Rust the default in a separate reversible commit after phases 1–4 pass. Keep the Boolector build available for comparison during validation.
- [ ] Verify the default build, examples, CLI, documentation tests and release packaging on Linux, macOS and Windows. Document public API changes and the rollback commit.
- [ ] Remove the temporary selector, direct imports, Cargo dependencies, vendored workspace members and obsolete native build steps. Update the lockfile, CI, help text and installation docs.
- [ ] Run the final checks from a clean checkout. Confirm `cargo tree --workspace` contains neither `boolector` nor `boolector-sys` and the solver builds without a C compiler.
- [ ] Keep the regression fixtures and performance measurements. Update the solver README and execution limits to describe the shipped backend.

## Verification commands

Run from the workspace root with radare2 installed. During migration, run
the Radius2 checks once per backend and record the selection flags here
when phase 2 introduces them.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --release
cargo test --locked --release -p radius2 --lib benchmark::baseline -- --ignored --nocapture
cargo test --locked --release -p radius-solver --test performance -- --ignored --nocapture
cargo tree --workspace
```

The two benchmark commands measure different workloads. Use the same
Radius2 harness with each backend for a direct comparison.

## Independent follow-ups

These can proceed separately unless a parity test exposes a dependency.

- [ ] Evaluate symbolic arrays against bounded address enumeration using real memory workloads.
- [ ] Measure whether using `WideValue` throughout concrete execution reduces allocations and solver work.
- [ ] Extend SIMD memory forms, x87 precision and floating-point exception handling beyond current coverage.
