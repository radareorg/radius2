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

#[test]
fn conflict_backjumps_over_unrelated_decisions() -> Result<(), Error> {
    let mut s = Solver::new();
    let a = s.variable("a", 1)?;
    let b = s.variable("b", 1)?;
    let free = s.variable("free", 24)?;
    let x = s.variable("x", 1)?;
    // The branch x=0 requires all four incompatible clauses over a and b.
    // Reversing unrelated choices one by one would exhaust this budget.
    for left in [&a, &a.not()] {
        for right in [&b, &b.not()] {
            s.assert(&x.or(&left.or(right)?)?)?;
        }
    }
    s.assert(&free.eq(&s.constant(0, 24)?)?.not())?;
    s.decision_limit = Some(60);
    let Outcome::Sat(model) = s.check() else {
        panic!()
    };
    assert_eq!(model.u64(&x), Some(1));
    assert_ne!(model.u64(&free), Some(0));
    assert!(matches!(s.check_assuming(&[x.not()])?, Outcome::Unsat));
    Ok(())
}

#[test]
fn learned_clauses_survive_checks_without_leaking_assumptions() -> Result<(), Error> {
    use radius_solver::{Outcome::*, Stop};
    let mut s = Solver::new();
    let x = s.variable("x", 1)?;
    let y = s.variable("y", 1)?;
    let rules = [
        x.or(&y)?,
        x.or(&y.not())?,
        x.not().or(&y)?,
        x.not().or(&y.not())?,
    ];
    s.decision_limit = Some(0);
    assert!(matches!(
        s.check_assuming(&rules)?,
        Unknown(Stop::DecisionLimit)
    ));
    s.decision_limit = Some(1);
    assert!(matches!(s.check_assuming(&rules)?, Unsat));
    s.decision_limit = Some(0);
    assert!(matches!(s.check_assuming(&rules)?, Unsat));
    let mut sibling = s.clone();
    s.push();
    for rule in &rules {
        s.assert(rule)?;
    }
    assert!(matches!(s.check(), Unsat));
    sibling.assert(&y)?;
    let Sat(model) = sibling.check() else {
        panic!()
    };
    assert_eq!(model.u64(&x), Some(0));
    assert_eq!(model.u64(&y), Some(1));
    s.pop()?;
    for (i, rule) in rules.iter().enumerate() {
        let fixed = [
            if i < 2 { x.not() } else { x.clone() },
            if i % 2 == 0 { y.not() } else { y.clone() },
        ];
        let Sat(m) = s.check_assuming(&fixed)? else {
            panic!()
        };
        assert_eq!(m.u64(rule), Some(0));
    }
    assert!(matches!(s.check_assuming(&rules)?, Unsat));
    Ok(())
}
