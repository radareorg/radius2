use radius_solver::{Error, Outcome, Solver};

#[test]
fn arithmetic_and_comparisons_match_exhaustive_small_words() -> Result<(), Error> {
    for w in 1..=5 {
        let s = Solver::new();
        let a = s.variable("a", w)?;
        let b = s.variable("b", w)?;
        let terms = [
            a.add(&b)?,
            a.sub(&b)?,
            a.mul(&b)?,
            a.neg(),
            a.and(&b)?,
            a.or(&b)?,
            a.xor(&b)?,
            a.eq(&b)?,
            a.ult(&b)?,
            a.ulte(&b)?,
            a.ugt(&b)?,
            a.ugte(&b)?,
            a.slt(&b)?,
            a.slte(&b)?,
            a.sgt(&b)?,
            a.sgte(&b)?,
        ];
        let sign = 1u64 << (w - 1);
        let mask = 2 * sign - 1;
        for x in 0..=mask {
            for y in 0..=mask {
                let fixed = [a.eq(&s.constant(x, w)?)?, b.eq(&s.constant(y, w)?)?];
                let Outcome::Sat(m) = s.check_assuming(&fixed)? else {
                    panic!()
                };
                let (sx, sy) = (x ^ sign, y ^ sign);
                let expected = [
                    (x + y) & mask,
                    x.wrapping_sub(y) & mask,
                    (x * y) & mask,
                    x.wrapping_neg() & mask,
                    x & y,
                    x | y,
                    x ^ y,
                    (x == y) as u64,
                    (x < y) as u64,
                    (x <= y) as u64,
                    (x > y) as u64,
                    (x >= y) as u64,
                    (sx < sy) as u64,
                    (sx <= sy) as u64,
                    (sx > sy) as u64,
                    (sx >= sy) as u64,
                ];
                for (term, result) in terms.iter().zip(expected) {
                    assert_eq!(m.u64(term), Some(result), "width {w}, x={x}, y={y}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn solve_for_wraparound_and_check_wide_results() -> Result<(), Error> {
    for w in [1, 8, 32, 64, 65, 128] {
        let mut s = Solver::new();
        let x = s.variable("x", w)?;
        let zero = s.constant(0, w)?;
        let sum = x.add(&s.constant(1, w)?)?;
        s.assert(&sum.eq(&zero)?)?;
        let Outcome::Sat(m) = s.check() else { panic!() };
        assert_eq!(m.bits_le(&x), Some(vec![true; w]));
        assert_eq!(m.u64(&x), (w <= 64).then(|| u64::MAX >> (64 - w)));
        assert!(matches!(s.check_assuming(&[x.eq(&zero)?])?, Outcome::Unsat));
    }
    Ok(())
}

#[test]
fn signed_extension_and_non_byte_widths() -> Result<(), Error> {
    let s = Solver::new();
    let x = s.constant_bits_le(&[true, false, true])?;
    let extended = x.sext(62)?;
    let concatenated = x.concat(&s.constant(0x56, 8)?)?;
    assert!(matches!(x.slice(3, 0), Err(Error::InvalidSlice)));
    assert!(matches!(x.uext(usize::MAX), Err(Error::InvalidWidth)));
    let Outcome::Sat(m) = s.check() else { panic!() };
    assert_eq!(
        m.bytes_be(&extended),
        Some(vec![1, 255, 255, 255, 255, 255, 255, 255, 253])
    );
    assert_eq!(m.u64(&concatenated.slice(10, 8)?), Some(5));
    assert_eq!(m.u64(&x.uext(5)?), Some(5));
    Ok(())
}
