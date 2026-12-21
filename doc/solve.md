# Solving register contracts

Build from the radius2 workspace with `cargo build -p radius2`. The
`--solve` mode uses the existing Boolector dependency. It reads a subset of
SMT-LIB from standard input. It runs without opening a target or launching r2.

This query asks whether an unsigned eight-bit increment can wrap to zero.

```sh
target/debug/radius2 --solve <<'SMT'
(set-logic QF_BV)
(declare-const x (_ BitVec 8))
(assert (= (bvadd x (_ bv1 8)) (_ bv0 8)))
(check-sat)
SMT
```

The answer is `{"model":{"x":"0xff"},"status":"sat"}`. Every declared
input has a hexadecimal string value, including inputs wider than the
exact integer range of JSON consumers.

## Protocol

Each query starts with `(set-logic QF_BV)` and ends with `(check-sat)`.
Separate independent queries with `(reset)`. A final reset is optional.
Each query gets a fresh solver. Semicolon comments extend to end of line.

On success the process exits zero and prints one JSON object per line, in
query order. Check process status before interpreting output.

| Status | Meaning |
| --- | --- |
| `sat` | All assertions hold for the returned model. |
| `unsat` | No assignment satisfies all assertions. |
| `unknown` | Boolector could not decide, including solver timeout (10 seconds per query). |

Malformed or unsupported input exits 2 with diagnostics on stderr. Treat
any process error, missing response or unknown result as inconclusive.
A proof requires checking that the assumptions alone are satisfiable and
that adding a violation makes them unsatisfiable.

## Time limits

Use `--solver-timeout-ms MS` to set the budget for each SAT check in
milliseconds. The limit is cooperative. It excludes parsing and does not
bound total execution time. Zero immediately returns `unknown`, including
for trivial formulas. Each query after a reset uses the same budget.

Standalone `--solve` keeps its default of 10 seconds per query and reports
`unknown` in the normal JSON stream. Target execution has no timeout by
default. If a target run encounters an inconclusive solver result, an
incomplete address enumeration, or an unsupported scalar width, it exits
with code 3. With `-j` it prints an object such as
`{"status":"unknown","reason":"solver_unknown"}`. Other reasons are
`enumeration_limit`, `unsupported_width`, `unsupported_esil` and `register_io`. Profiling goes to stderr.

## Accepted syntax

- Use `declare-const` and zero-argument `define-fun` for `(_ BitVec N)`
  with widths 2 through 512. Use unsigned decimal numerals `(_ bvVALUE N)`.
  Names start with an ASCII letter followed by letters, digits or underscores.
- Use `assert` for Boolean terms. Predicates use `true`, `false`, `not`,
  binary `and`, `or`, `=`, `distinct` and signed or unsigned comparisons
  (`bvslt`, `bvsle`, `bvsgt`, `bvsge` and their `bvu` counterparts).
- Terms support `ite`, `bvadd`, `bvsub`, `bvmul`, `bvneg`, `bvnot`,
  `bvand`, `bvor`, `bvxor`, `concat`, indexed `extract` and `zero_extend`.
  Bit-vector results must stay within the supported widths. The expression
  nesting limit is 512.
- General SMT-LIB features such as arrays, quantifiers and push/pop are
  unsupported. The mode handles the fragment emitted by r2dq's assembly
  contract checker. Pipe its `--smt2` output into `radius2 --solve` to replay.

Run `cargo test -p radius2 --bin radius2 smt::tests` to check the protocol.
