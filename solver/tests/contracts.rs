//! Exercise propagation and backtracking with both operands unconstrained.
use radius_solver::{Error, Outcome, Solver};

#[test]
fn compare_two_input_contracts_to_exhaustive_search() -> Result<(), Error> {
    let valid = |x: u64, y: u64, mask, result| {
        let sum = if x < 8 { y + x } else { y.wrapping_sub(x) };
        x < y && (x | y) == mask && (sum & 15) == result
    };
    let mut solver = Solver::new();
    let x = solver.variable("x", 4)?;
    let y = solver.variable("y", 4)?;
    let negative = x.slt(&solver.constant(0, 4)?)?;
    let sum = negative.ite(&y.sub(&x)?, &y.add(&x)?)?;
    let union = x.or(&y)?;
    solver.assert(&x.ult(&y)?)?;
    for mask in 0..16 {
        for result in 0..16 {
            let conditions = [
                union.eq(&solver.constant(mask, 4)?)?,
                sum.eq(&solver.constant(result, 4)?)?,
            ];
            let exists = (0..16).any(|a| (0..16).any(|b| valid(a, b, mask, result)));
            match solver.check_assuming(&conditions)? {
                Outcome::Sat(model) => {
                    assert!(exists);
                    assert!(valid(
                        model.u64(&x).unwrap(),
                        model.u64(&y).unwrap(),
                        mask,
                        result
                    ));
                }
                Outcome::Unsat => assert!(!exists, "mask {mask}, result {result}"),
                other => panic!("{other:?}"),
            }
        }
    }
    Ok(())
}

#[test]
fn strict_order_conflicts_need_no_decisions() -> Result<(), Error> {
    for width in [1, 8, 16, 32, 64, 128, 257] {
        let mut s = Solver::new();
        s.decision_limit = Some(0);
        let x = s.variable("x", width)?;
        let y = s.variable("y", width)?;
        for (lt, gt) in [(x.ult(&y)?, y.ult(&x)?), (x.slt(&y)?, y.slt(&x)?)] {
            let eq = x.eq(&y)?;
            for pair in [[lt.clone(), gt.clone()], [gt, eq.clone()], [eq, lt]] {
                assert!(matches!(s.check_assuming(&pair)?, Outcome::Unsat));
            }
        }
        s.assert(&x.ult(&y)?)?;
        s.assert(&y.ult(&x)?)?;
        assert!(matches!(s.check(), Outcome::Unsat));
    }
    Ok(())
}

#[test]
fn mixed_symbolic_predicates_match_all_small_input_pairs() -> Result<(), Error> {
    let s = Solver::new();
    let x = s.variable("x", 4)?;
    let y = s.variable("y", 4)?;
    let sum = x.add(&y)?;
    let diff = x.sub(&y)?;
    let predicates = [
        x.ult(&y)?,
        y.slt(&x)?,
        sum.ulte(&diff)?,
        diff.sgte(&sum)?,
        x.eq(&y)?,
        x.shl(&y)?.eq(&sum)?,
        y.ror(&x)?.ugt(&x)?,
        x.xor(&y)?.slt(&sum)?,
    ];
    // Each table row is the truth pattern of eight predicates. The
    // unachievable patterns test proofs of unsatisfiability as well.
    let pattern = |a: u64, b: u64| {
        let sum = (a + b) & 15;
        let diff = a.wrapping_sub(b) & 15;
        let rotate = ((b | (b << 4)) >> (a % 4)) & 15;
        [
            a < b,
            (b ^ 8) < (a ^ 8),
            sum <= diff,
            (diff ^ 8) >= (sum ^ 8),
            a == b,
            ((a << b) & 15) == sum,
            rotate > a,
            (a ^ b ^ 8) < (sum ^ 8),
        ]
        .into_iter()
        .rev()
        .fold(0usize, |p, bit| p * 2 + usize::from(bit))
    };
    let mut possible = [false; 256];
    for a in 0..16 {
        for b in 0..16 {
            possible[pattern(a, b)] = true;
        }
    }
    for (row, exists) in possible.into_iter().enumerate() {
        let assumptions: Vec<_> = predicates
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if row & (1 << i) == 0 {
                    p.not()
                } else {
                    p.clone()
                }
            })
            .collect();
        match s.check_assuming(&assumptions)? {
            Outcome::Sat(model) => {
                assert!(exists);
                assert_eq!(pattern(model.u64(&x).unwrap(), model.u64(&y).unwrap()), row);
            }
            Outcome::Unsat => assert!(!exists, "row {row}"),
            Outcome::Unknown(reason) => panic!("row {row}: {reason:?}"),
        }
    }
    Ok(())
}
