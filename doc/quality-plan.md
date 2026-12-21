# Radius2 quality and capability plan

Start with solver correctness. A caller needs to know whether a result is complete before it can rely on a faster or more compact implementation. Keep the existing public entry points during the migration.

## Implementation update

Phase 1 consolidated the CLI and library modules, ESIL stack conversion, JSON decoding and output formatting. Finished states move out of the scheduler without cloning. CI checks formatting and runs strict Clippy for the workspace with Rust 1.100.1. Two local lint expectations preserve the positional `Processor::new` constructor and the public `R2Api::r2p` handle. Revisit these when changing the public API.

The [solver stack](../vendor/README.md) now builds from local workspace members. Both crates have strict Clippy coverage. The clone callback, unsigned extension and checked conversions have regression tests. Radius2 shares model extraction across scalar, byte and string queries. The new `Solver::model` reports inconclusive results separately.

Phase 2 added three-way feasibility checks, explicit enumeration limits and checked unsigned bounds. The scheduler retains incomplete states for diagnostics. See [solver outcomes](../radius/README.md#solver-outcomes) and [time limits](solve.md#time-limits) for the library and CLI contracts.

See [engine measurements](#engine-measurements) for the latest benchmarks. The baseline and original review below retain their historical source locations.

## Engine measurements

Compared `9f3a164` and `47d1b5f` on macOS arm64 with the command and sampling method below. The extended harness runs the arithmetic case on a fresh solver, keeping it separate from the constant construction case. Each result is the median of five alternating runs, each reporting its median of 11 samples. Times include result checks.

| Work per sample | Before (µs) | After (µs) | Time saved |
| --- | ---: | ---: | ---: |
| 20 hello executions including state clones | 12,982 | 9,752 | 24.9% |
| 50,000 register iterations | 9,104 | 9,096 | Within noise |
| 100 state clones with a one-byte write | 5,773 | 439 | 92.4% |
| 10 independent state duplicates | 1,008 | 466 | 53.8% |
| 64 symbolic bytes read together | 8,301 | 142 | 98.3% |
| 10,000 small constants constructed and read at 64 bits | 3,517 | 840 | 76.1% |
| 10,000 additions of zero to a symbolic word | 2,085 | 106 | 94.9% |
| 4 queries after repeated constant construction | 33,646 | 167 | 99.5% |
| 128 arithmetic queries | 22,117 | 5,728 | 74.1% |

A symbolic buffer now needs one SAT check instead of 64 in this fixture. A concrete buffer skips the solver. Scoped queries generate assignments for asserted terms and evaluate other expressions on demand. The constant-heavy case deliberately stresses that distinction. The speedups are specific to these workloads and include Rust and native costs.

At `47d1b5f` the compact profile reduced the executable from 2,830,176 to 2,040,416 bytes and the bundled C archive from 2,163,560 to 1,849,360 bytes. The compact profile strips symbols. All timings above use standard release builds.

## Phase 3 measurements

Run the benchmark from the workspace root with radare2 on PATH.

```sh
cargo test --locked --offline --release -p radius2 --lib benchmark::baseline -- --ignored --nocapture
```

The benchmark uses a single thread and excludes radare2 startup. Each case warms up once, checks its results and reports the median of 11 wall-clock samples. Test-only counters track SAT calls through Radius2's Solver, shallow State clones and peak scheduler queue length. The hello case includes one input clone per execution. The duplicate case explicitly creates independent solver contexts, which the shallow clone counter excludes.

Compared the benchmark commit `8152099` with `9cbb354` on macOS arm64 using rustc 1.100.0-beta.13 and radare2 6.2.7 +41289. Each entry is the median of five runs of the corresponding release test binary, alternating builds. Run separately from compilation to limit CPU contention.

| Work per sample | Before (µs) | After (µs) | SAT calls | State clones | Peak queue |
| --- | ---: | ---: | ---: | ---: | ---: |
| 20 hello executions | 12,820 | 12,764 | 20 | 20 | 1 |
| 50,000 register iterations | 11,689 | 9,220 | 0 | 0 | 0 |
| 10 state duplicates with 64 extra memory pages | 1,198 | 1,011 | 0 | 0 | 0 |
| 128 arithmetic queries | 22,050 | 22,053 | 128 | 0 | 0 |

Register iterations took 21.1% less time and state duplication took 15.6% less. The hello and arithmetic differences were within run-to-run variation. All counters were unchanged.

The hello fixture checks the final PC and stdout. It has a single path, so these numbers say little about workloads with many branches. The arithmetic batch reads 128 sums with a constrained input. No native solver performance claim follows from these timings.

From `bc34c1e` to `2de2b99`, the six changed source files outside dedicated tests and benchmarks shrank by 166 lines, including the cost of the new counter hooks. The dedicated test and benchmark files grew by 238 lines. The refactors alone removed a net 182 lines after the benchmark commit.

The scheduler still runs on one thread. Use independent solver contexts when isolating native assertions. The arithmetic changes fix mixed-width signed comparisons, align negative signed division by zero with Boolector and define division and remainder by zero for borrowed unsigned values. State duplication now translates the previous PC into the new context.

Refresh the CLI help snapshot after changing options, then run the test again without the environment variable to verify it.

```sh
UPDATE_RADIUS_HELP=1 cargo test -p radius2 --test cli_help
cargo test -p radius2 --test cli_help
```

## Baseline

Measured at `00cd6eb` on macOS arm64 with Clippy 0.1.100 and radare2 6.2.7 +41289. Counts are physical lines including comments, blank lines and tests. The 22 Rust files under `radius/src` total 12,096 lines. The six under `vendor/boolector/src` total 2,795.

| Check | Result |
| --- | --- |
| Workspace release tests | 14 library, 3 CLI solver and 9 documentation tests passed. Example crates ran zero tests. |
| Workspace Clippy | 65 distinct source warnings, including 46 with machine-applicable suggestions. Cargo separately flagged the unused direct dependency on rand. |
| Wrapper Clippy, default features | 4 warnings, all with machine-applicable suggestions |
| Wrapper tests with vendor-lgl | 20 documentation tests passed. No standalone unit tests ran. |
| Workspace formatting | Differences in 18 files |

Reproduce at the baseline commit from the repository root with radare2 on PATH. The bundled native build can require downloads even with the Rust dependencies cached.

```sh
cargo clippy --locked --workspace --all-targets --all-features
cargo clippy --locked --manifest-path vendor/boolector/Cargo.toml --all-targets
cargo fmt --all -- --check
cargo test --locked --workspace --release
cargo test --locked --manifest-path vendor/boolector/Cargo.toml --features vendor-lgl
```

For counts, add `--message-format=json` to Clippy. Count diagnostics once per primary file, byte range, lint code and message across targets. The leading categories were needless borrows (17) and cloning references to make single-element slices (4). Both `state.rs` and `r2_api.rs` had 10 warnings.

## How the pieces fit

- The CLI configures `Radius` in `radius.rs`. `R2Api` uses r2pipe to obtain architecture, register, memory and instruction data. Entry and call constructors initialize a `State`.
- `Processor` fetches instructions, tokenizes ESIL and dispatches operations. Registers and memory carry concrete or symbolic values with taint. Simulations implement selected calls. A priority queue schedules states and handles breakpoints and merges.
- `Solver` holds path constraints and asks Boolector for satisfiability and models. The independent `--solve` path in `smt.rs` parses a subset of QF_BV directly and emits JSON without starting radare2.
- Commit `9a67eee` vendored the Rust wrapper for Windows fixes. The workspace patches in local 0.4.3 but excludes it from workspace tests and linting. The lockfile resolves `boolector-sys` 0.7.2 from the registry. The untracked local sys directory contains only documentation and examples, with no Cargo manifest. The [native solver repository](https://github.com/Boolector/boolector) was archived in August 2024.

## Recommended changes in review order

### 1. Establish regression checks and clear routine warnings

- Add separate CI jobs for workspace and wrapper checks above. Keep the existing Windows check and add a linked Windows test when native libraries are available. Keep formatting in a separate change so semantic diffs remain readable.
- Remove unused rand and deprecated numeric imports. Review automatic suggestions against the supported Rust version. Replace checked unwraps in `sims/fs.rs` and `main.rs` with pattern matching. Review the two Arc warnings at `radius.rs:170` and `r2_api.rs:548` for ownership and public API implications.
- Record a release benchmark using the existing hello and register fixtures plus a batch of small arithmetic queries. Track median wall time over repeated runs, solver calls, state copies and peak queue length. Record tool versions and compare identical results before accepting performance claims.

Exit when both lint runs are clean on a pinned toolchain and CI enforces `-D warnings`. Do not suppress warnings globally.

### 2. Fix the wrapper and make solver outcomes explicit

| Evidence | Change and acceptance test |
| --- | --- |
| `vendor/boolector/src/btor.rs:578–590` constructs a duplicate but registers the callback on the original with the original timer. | Factor timeout registration into one helper. Bind each clone to its own timer, including the disabled case. Test independent timeout changes in both directions and continued use after dropping the parent. Verify callback wiring directly to avoid timing-dependent assertions. |
| `node.rs:358` unwraps a numeric parse, while `BVSolution::as_u64` at line 1442 rejects widths over 64. Radius2 also unwraps model conversions. | Specify the conversion contract. Return a checked result for overflow, preserve a bit-string path for wide values and test 64-bit maximum, 65-bit overflow and wide leading zeros. |
| `solver.rs:317–376` compares results to Sat and stops enumeration at a cap. Reaching the cap adds a persistent constraint. | Use a typed outcome through the scheduler. Only Unsat proves infeasibility. Report Unknown separately, as `smt.rs` already does. Separate enumeration from committing a subset. Preserve legacy behavior through an explicit compatibility path. Test fewer than, exactly and more than the cap, plus an injected Unknown. |
| `Radius::run` ignores its thread count. The wrapper declares unsafe Send and Sync implementations. | Document single-thread execution. Establish whether concurrent calls on one native context are supported before offering parallel execution. Prefer isolated worker contexts if sharing cannot be justified. |

These observations come from source review. The current tests do not establish the runtime impact of the clone callback issue. Keep timeout features for execution behind the outcome work.

### 3. Remove repeated code in small changes

| Location | Consolidation | Behavior to preserve |
| --- | --- | --- |
| `operations.rs:424–502` | Pop from either stack first, then pass the item into one resolver. Use checked width arithmetic. The current helpers differ in signed versus unsigned subtraction. | Register size updates, taint, empty stack, sign extension and values wider than the target |
| `solver.rs:168–295` | Share a scoped query helper for push, assertions, model access and cleanup. Delegate symbolic evaluation to one implementation. | Balanced scopes on early returns, model setting, taint and intentional persistent assertions |
| `r2_api.rs` | Add a typed JSON command helper. Migrate get_info, get_frida_info and get_imports first, then repeated deserialization sites. | Return contextual errors for malformed or empty responses. Preserve command-specific fallback behavior. |
| `processor.rs:952–1028` | Share breakpoint handling for current and newly produced states. Measure before changing queue ownership. | First-result order, multiple results, stepping and pending merges |
| `main.rs` | Share output conversion for stdout and stderr. Generate the README CLI section from current help. | Snapshot plain output, valid JSON and exit codes. README currently shows 1.0.28 while the crate is 1.2.0. |

Measure each change against the formatted baseline. Report production lines removed separately from tests added. Aim for 100–200 fewer production lines across these changes, subject to review. Keep explicit code where a macro would obscure width, ownership or error handling.

### 4. Add capabilities with measurable user benefits

1. **Explain incomplete runs.** Add a structured run report with stop reason, explored states, peak queue, solver calls, inconclusive checks and truncation. Expose optional step and time budgets in both library and CLI. The current `--max` check is in the testcase generation loop. Verify normal runs independently with a bounded loop fixture.
2. **Improve batch solving.** Expose the current ten-second query timeout as an option. Add an opt-in streaming mode for reset-separated queries. Today `smt.rs:226–262` buffers input and all results. Preserve default error behavior and specify how streaming reports a malformed later query. Verify bounded memory as query count grows.
3. **Expand verified architecture coverage.** Publish a matrix of tested register aliases, byte order, arithmetic flags and delay slots. Add small deterministic fixtures for one under-tested architecture at a time. Compare concrete results with symbolic values fixed to the same inputs.

The 2–64-bit term range, reserved predicate width and limited syntax in [the solve protocol](solve.md) are Radius2 choices. The wrapper already exposes arrays and wider bit vectors. Extend the parser and model representation only for concrete use cases. Reconsider the native backend after benchmarks identify a limitation there.
