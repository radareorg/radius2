use radius_solver::{Completion, Error, Outcome, Solver, Stop};
use std::time::Duration;

#[test]
fn enumeration_distinguishes_limit_unsat_and_unknown() -> Result<(), Error> {
    let mut s = Solver::new();
    let x = s.variable("x", 4)?;
    s.assert(&x.ult(&s.constant(3, 4)?)?)?;
    for limit in [0, 2, 3, 4] {
        let mut result = s.enumerate(&x, limit)?;
        result.values.sort_unstable();
        result.values.dedup();
        assert_eq!(result.values.len(), limit.min(3));
        if limit < 3 {
            assert_eq!(result.completion, Completion::Limit);
        } else {
            assert_eq!(result.completion, Completion::Complete);
            assert_eq!(result.values, [0, 1, 2]);
        }
    }
    s.push();
    s.assert(&x.eq(&s.constant(7, 4)?)?)?;
    assert_eq!(s.enumerate(&x, 0)?.completion, Completion::Complete);
    assert!(matches!(s.unsigned_max(&x)?, Outcome::Unsat));
    s.pop()?;
    s.timeout = Some(Duration::ZERO);
    assert_eq!(
        s.enumerate(&x, 10)?.completion,
        Completion::Unknown(Stop::Timeout)
    );
    assert!(matches!(
        s.unsigned_min(&x)?,
        Outcome::Unknown(Stop::Timeout)
    ));
    Ok(())
}

#[test]
fn unsigned_extremes_return_witnesses_without_restricting_the_path() -> Result<(), Error> {
    let mut s = Solver::new();
    let x = s.variable("x", 64)?;
    s.assert(&x.ugte(&s.constant(9, 64)?)?)?;
    let Outcome::Sat(min) = s.unsigned_min(&x)? else {
        panic!()
    };
    let Outcome::Sat(max) = s.unsigned_max(&x)? else {
        panic!()
    };
    assert_eq!(min.u64(&x), Some(9));
    assert_eq!(max.u64(&x), Some(u64::MAX));
    let wide = x.concat(&x)?;
    let Outcome::Sat(max) = s.unsigned_max(&wide)? else {
        panic!()
    };
    assert_eq!(max.bytes_be(&wide), Some(vec![255; 16]));
    assert!(matches!(s.enumerate(&wide, 1), Err(Error::ScalarTooWide)));
    assert!(matches!(
        s.check_assuming(&[x.eq(&s.constant(123, 64)?)?])?,
        Outcome::Sat(_)
    ));
    Ok(())
}

#[test]
fn wide_enumeration_blocks_all_bits_and_preserves_padding() -> Result<(), Error> {
    let mut s = Solver::new();
    let x = s.variable("x", 129)?;
    s.assert(&x.slice(127, 0)?.eq(&s.constant(7, 128)?)?)?;
    let mut result = s.enumerate_bytes(&x, 2)?;
    assert_eq!(result.completion, Completion::Complete);
    result.values.sort();
    let mut a = vec![0; 17];
    a[16] = 7;
    let mut b = a.clone();
    b[0] = 1;
    assert_eq!(result.values, [a, b]);
    assert_eq!(s.enumerate_bytes(&x, 1)?.completion, Completion::Limit);
    assert_eq!(s.enumerate_bytes(&x, 0)?.completion, Completion::Limit);
    assert!(matches!(s.check(), Outcome::Sat(_)));
    Ok(())
}
