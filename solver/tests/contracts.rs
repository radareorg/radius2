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
