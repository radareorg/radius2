# Execution limits and solver dependencies

Radius2 uses the vendored Boolector backend. The standalone
[`radius-solver`](../solver/README.md) crate has its own API and test suite.

| Area | Where the limit comes from | Current behavior |
| --- | --- | --- |
| Register aliases | radare2 profiles and Radius2 register storage | Overlapping x86 XMM, YMM and ZMM views share storage. Indexed ESIL register operands select bounded 64-bit chunks. |
| Wide values | Radius2 value and query APIs | Scalar concrete values and addresses remain `u64`. Wider execution values use bit vectors. Use `WideValue`, `enumerate_wide`, `try_min_wide` and `try_max_wide` for full-width unsigned results. Both backends can return wide model bytes. |
| Standalone queries | CLI input validation | [`--solve`](solve.md) accepts widths from 2 through 512. The 512-bit cap applies to this interface. |
| SIMD | radare2 instruction decoding and Radius2 lane semantics | Integer instructions depend on emitted ESIL. Radius2 also handles selected packed register forms directly, including x86 and NEON floating-point add, subtract, multiply and divide. Memory forms and instruction families have partial coverage. |
| Floating point | Radius2 arithmetic encoding | Neither solver API exposes native floating-point operations. Radius2 builds binary16, binary32 and binary64 operations using Boolector bit vectors. CPU exception flags, traps, exact NaN payload propagation and x87 extended precision remain outside this coverage. |
| Symbolic addresses | Radius2 memory model | Address enumeration uses a configurable bound of 256 by default (`RadiusOption::EvalMax`). Boolector exposes arrays. A future array-based memory model would require additional support in the Rust solver. |

An `unsupported_esil` or `register_io` result indicates an incomplete path.
An incomplete path cannot establish that the constraints are unsatisfiable.
The [decoded instruction tests](../radius/src/vector_tests.rs) exercise selected
MMX, SSE, AVX, AVX-512 and NEON cases against the installed radare2.
Changes to its register profiles or ESIL output can change execution coverage.

Before switching backends, run the same register, memory and floating-point
tests on both implementations. Compare satisfiability and validate returned
models against the original expressions, since distinct models can both be
valid. Measure time, memory and inconclusive results on symbolic workloads.
The Rust solver defaults to 100,000 branch decisions per check and can
return `Unknown` when it reaches that bound.
