# radius-solver

A standalone, experimental solver for quantifier-free fixed-width bit vectors.
The crate uses the Rust standard library, forbids unsafe code and has no
dependencies or native build step. Radius2 and its `--solve` command continue
to use Boolector. The two solvers have separate APIs.

## Native CFabric build

From the solver directory, run `cfpkg build` and `cfpkg test`. These use
CFabric directly without Cargo or rustc. The default library object is
`target/host/dev/lib/libradius-solver.o`.

CFabric's Rust subset lacks the shared ownership and collection types used
by the full crate. Its entry point, `src/native.rs`, provides a bounded
`Arena` with the same gate simplification, bit-vector equality, addition,
subtraction and CNF encoding as the full crate. It uses fixed arrays and
a fresh backtracking search with unit propagation on each call. The full
`Solver` API, incremental CDCL engine and integration tests below require
the standard library.

- Allocate inputs with `Arena::input`. Use 1 for true, -1 for false and
  negate a literal to invert it. Keep all terms in one arena. The arena
  asserts on overflow after 1,022 inputs and gates combined.
- Use equal-length, low-bit-first slices for `sum_into`. It returns carry
  for addition and inverted borrow for subtraction.
- `solve(roots, model, limit)` asserts all roots for this call and returns
  1 for SAT, 0 for UNSAT or -1 on decision exhaustion. Supply a 1,024-entry
  i32 model buffer. On SAT, positive literal IDs index values of 1 or -1.

See the tests in `src/native.rs` for complete examples.

## Standard library build

From the workspace root run `cargo test --locked -p radius-solver`.
Cargo may need registry metadata for other workspace members on first use.
For a completely offline build with an empty Cargo cache, copy just the
`solver` directory outside the workspace and run `cargo test --offline` there.

## Example

Find the eight-bit input whose increment wraps to zero. A temporary
assumption rules out that input for one check, leaving the original
assertions unchanged.

```rust
use radius_solver::{Error, Outcome, Solver};

fn main() -> Result<(), Error> {
    let mut solver = Solver::new();
    let x = solver.variable("x", 8)?;
    let incremented = x.add(&solver.constant(1, 8)?)?;
    solver.assert(&incremented.eq(&solver.constant(0, 8)?)?)?;

    match solver.check() {
        Outcome::Sat(model) => assert_eq!(model.u64(&x), Some(255)),
        Outcome::Unsat => panic!("expected a wrapping input"),
        Outcome::Unknown(reason) => panic!("inconclusive check: {reason:?}"),
    }

    let exclude = x.eq(&solver.constant(255, 8)?)?.not();
    assert!(matches!(solver.check_assuming(&[exclude])?, Outcome::Unsat));
    assert_eq!(solver.enumerate(&x, 2)?.values, [255]);
    Ok(())
}
```

## Contracts

- Variables are interned by name. Repeating a name with another width
  returns an error. Terms from independent solver families cannot mix.
- Widths must be nonzero. Arithmetic wraps to the operand width. Binary
  operands must agree in width, including shift counts. Use `uext`, `sext`
  or `slice` for explicit conversions. Shifts by the width or more fill
  with zero (sign bits for `ashr`). Rotations wrap modulo the width.
  Predicates have width one.
- `constant(n, w)` keeps the low bits and zero-extends above 64. Use
  `constant_bits_le` for arbitrary bit patterns. `Model::u64` rejects
  terms wider than 64 bits. `bits_le` and `bytes_be` preserve wide values.
- `udiv_rem` and `sdiv_rem` return quotient and remainder together. A zero
  divisor leaves the dividend as remainder. The quotient is all ones,
  except that a negative signed dividend divided by zero gives one.
- `push` and `pop` scope assertions. Clones have independent assertion
  stacks and budgets, and share a single-threaded arena of immutable gates.
  A model snapshots assignments at check time and evaluates unasserted
  expressions on demand. Create terms before checking.
- `unsigned_min` and `unsigned_max` return a witness for the optimum.
  `enumerate` returns distinct scalar values in unspecified order.
  `enumerate_bytes` supports any width with big-endian byte vectors. Check
  `Completion` to distinguish exhaustion, truncation and interrupted search.
  None of these queries change the caller's assertions.
- Each SAT check has a default limit of 100,000 branch decisions. Set
  `decision_limit` to `None` to remove it. The optional `timeout` is a
  cooperative per-check duration. Zero forces `Unknown`. Compound queries
  can perform multiple checks. Expression construction is outside the budget.

## Implementation and limits

The solver lowers words into shared AND and XOR gates with complemented
edges, simplifies constants and reuses identical gates. Checks incrementally encode
newly reachable gates as clauses and run conflict-driven clause
learning (CDCL) with two watched literals, first-UIP conflict analysis and
non-chronological backtracking. Unassigned inputs default to
zero when completing a satisfying model.

Use this for small constraints and testing. SAT search can grow exponentially.
Checks reuse gate definitions, watch lists and learned clauses across
assumptions, scopes and clones. Each search starts with a fresh assignment.
Learned clauses retain their assumption dependencies. The cache rebuilds
between checks when learned storage exceeds the larger of the encoded
gate storage and 65,536 literals. This is not a per-query memory limit.
Multiplication and division can build quadratic-size circuits. The arena
retains terms until the last solver, term and model in its family are dropped.
Use fresh solver families for unrelated batches and bound widths before
building expressions from untrusted input. Arrays, quantifiers and SMT-LIB
parsing are outside this crate's scope.

## Local benchmarks

Run `cargo test --release -p radius-solver --test performance -- --ignored --nocapture`
to measure repeated checks. Each timing is the median of seven batches of
100 checks after warmup. Construction is excluded. The arithmetic case
includes scalar model extraction and varies the position of unused words.
