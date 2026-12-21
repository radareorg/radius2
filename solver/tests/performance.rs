//! Release-mode smoke benchmarks. Timings are descriptive, never pass criteria.
use radius_solver::{Error, Outcome, Solver};
use std::time::Instant;

fn median_batch(mut check: impl FnMut()) -> u128 {
    check();
    let mut samples = [0; 7];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..100 {
            check();
        }
        *sample = start.elapsed().as_micros();
    }
    samples.sort_unstable();
    samples[3]
}

#[test]
#[ignore = "run in release mode with --ignored --nocapture"]
fn repeated_checks() -> Result<(), Error> {
    for (before, after) in [(0, 0), (0, 1000), (1000, 0)] {
        let mut s = Solver::new();
        for i in 0..before {
            s.variable(&format!("before{i}"), 32)?;
        }
        let x = s.variable("x", 32)?;
        let sum = x.add(&s.constant(1, 32)?)?;
        s.assert(&sum.eq(&s.constant(43, 32)?)?)?;
        for i in 0..after {
            s.variable(&format!("after{i}"), 32)?;
        }
        let us = median_batch(|| {
            let Outcome::Sat(model) = s.check() else {
                panic!()
            };
            assert_eq!(model.u64(&x), Some(42));
        });
        println!("100 additions, {before} unused words before, {after} after: {us} us");
    }
    for width in [16, 32, 64, 128] {
        let mut s = Solver::new();
        let x = s.variable("x", width)?;
        let y = s.variable("y", width)?;
        s.assert(&x.ult(&y)?)?;
        s.assert(&y.ult(&x)?)?;
        let us = median_batch(|| assert!(matches!(s.check(), Outcome::Unsat)));
        println!("100 contradictory {width}-bit comparisons: {us} us");
    }
    Ok(())
}
