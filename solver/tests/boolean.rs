use radius_solver::{BitVec, Error, Outcome, Solver, Stop};
use std::time::Duration;

#[test]
fn all_three_input_truth_tables() -> Result<(), Error> {
    let solver = Solver::new();
    let x = solver.variable("x", 1)?;
    let y = solver.variable("y", 1)?;
    let z = solver.variable("z", 1)?;
    for table in 0u64..256 {
        let mut rows: Vec<BitVec> = (0..8)
            .map(|i| solver.constant(table >> i, 1))
            .collect::<Result<_, _>>()?;
        for var in [&x, &y, &z] {
            rows = rows
                .as_chunks::<2>()
                .0
                .iter()
                .map(|r| var.ite(&r[1], &r[0]))
                .collect::<Result<_, _>>()?;
        }
        let predicate = &rows[0];
        let mut branch = solver.clone();
        branch.assert(predicate)?;
        match branch.check() {
            Outcome::Sat(model) => {
                let row = model.u64(&x).unwrap()
                    | model.u64(&y).unwrap() << 1
                    | model.u64(&z).unwrap() << 2;
                assert_eq!((table >> row) & 1, 1);
            }
            Outcome::Unsat => assert_eq!(table, 0),
            other => panic!("{other:?}"),
        }
        for row in 0..8 {
            let inputs = [&x, &y, &z].map(|v| v.clone());
            let fixed: Vec<_> = inputs
                .into_iter()
                .enumerate()
                .map(|(i, v)| if row & (1 << i) == 0 { v.not() } else { v })
                .collect();
            let result = branch.check_assuming(&fixed)?;
            assert_eq!(matches!(result, Outcome::Sat(_)), table & (1 << row) != 0);
            assert!(!matches!(result, Outcome::Unknown(_)));
        }
    }
    Ok(())
}

#[test]
fn scopes_clones_and_snapshots_are_independent() -> Result<(), Error> {
    let mut solver = Solver::new();
    let x = solver.variable("x", 8)?;
    let y = solver.variable("y", 8)?;
    let mix = x.xor(&y)?;
    solver.assert(&x.eq(&solver.constant(42, 8)?)?)?;
    solver.push();
    solver.assert(&y.eq(&x.not())?)?;
    let Outcome::Sat(model) = solver.check() else {
        panic!()
    };
    assert_eq!(model.u64(&mix), Some(255));
    let mut clone = solver.clone();
    clone.pop()?;
    clone.assert(&x.eq(&y)?)?;
    assert!(matches!(clone.check(), Outcome::Sat(_)));
    assert!(matches!(
        solver.check_assuming(&[x.eq(&y)?])?,
        Outcome::Unsat
    ));
    assert!(matches!(solver.check(), Outcome::Sat(_)));
    solver.pop()?;
    assert_eq!(solver.pop(), Err(Error::EmptyStack));
    assert_eq!(model.u64(&x), Some(42));
    assert_eq!(model.u64(&solver.variable("later", 8)?), None);
    Ok(())
}

#[test]
fn budget_exhaustion_is_inconclusive_and_recoverable() -> Result<(), Error> {
    let mut solver = Solver::new();
    let x = solver.variable("x", 1)?;
    let y = solver.variable("y", 1)?;
    solver.assert(&x.xor(&y)?)?;
    solver.timeout = Some(Duration::ZERO);
    assert!(matches!(solver.check(), Outcome::Unknown(Stop::Timeout)));
    solver.timeout = None;
    solver.decision_limit = Some(0);
    assert!(matches!(
        solver.check(),
        Outcome::Unknown(Stop::DecisionLimit)
    ));
    assert!(matches!(solver.check_assuming(&[x])?, Outcome::Sat(_)));
    solver.decision_limit = None;
    assert!(matches!(solver.check(), Outcome::Sat(_)));
    Ok(())
}

#[test]
fn rejects_mixed_contexts_and_invalid_sorts() -> Result<(), Error> {
    let mut solver = Solver::new();
    let word = solver.variable("word", 8)?;
    let other = Solver::new().variable("word", 8)?;
    assert!(matches!(word.eq(&other), Err(Error::ForeignTerm)));
    assert!(matches!(
        solver.variable("word", 4),
        Err(Error::WidthMismatch)
    ));
    assert!(matches!(solver.constant(1, 0), Err(Error::InvalidWidth)));
    assert_eq!(solver.assert(&word), Err(Error::ExpectedPredicate));
    assert_eq!(solver.assert(&other), Err(Error::ForeignTerm));
    Ok(())
}

#[test]
fn lazy_models_complete_deep_unasserted_terms_with_snapshot_inputs() -> Result<(), Error> {
    let mut s = Solver::new();
    let x = s.variable("x", 1)?;
    s.assert(&x)?;
    let free = s.variable("free", 32_768)?;
    let mut parity = x.clone();
    for i in 0..free.width() {
        parity = parity.xor(&free.slice(i, i)?)?;
    }
    let Outcome::Sat(model) = s.check() else {
        panic!()
    };
    let later = s.variable("later", 1)?;
    s.assert(&free.slice(0, 0)?)?;
    assert_eq!(model.u64(&parity), Some(1));
    assert_eq!(model.u64(&parity.not()), Some(0));
    assert_eq!(model.u64(&later), None);
    assert_eq!(model.u64(&free.slice(0, 0)?), Some(0));
    Ok(())
}
