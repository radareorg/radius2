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

#[test]
fn exhaustive_division_shifts_and_rotations() -> Result<(), Error> {
    for w in 1..=5 {
        let s = Solver::new();
        let a = s.variable("a", w)?;
        let b = s.variable("b", w)?;
        let (q, r) = a.udiv_rem(&b)?;
        let (sq, sr) = a.sdiv_rem(&b)?;
        let terms = [
            q,
            r,
            sq,
            sr,
            a.shl(&b)?,
            a.lshr(&b)?,
            a.ashr(&b)?,
            a.rol(&b)?,
            a.ror(&b)?,
        ];
        let sign = 1u64 << (w - 1);
        let mask = 2 * sign - 1;
        let signed = |n: u64| ((n ^ sign) as i64) - sign as i64;
        for x in 0..=mask {
            for y in 0..=mask {
                let fixed = [a.eq(&s.constant(x, w)?)?, b.eq(&s.constant(y, w)?)?];
                let Outcome::Sat(m) = s.check_assuming(&fixed)? else {
                    panic!()
                };
                let (sx, sy) = (signed(x), signed(y));
                let shift = y as usize % w;
                let expected = [
                    x.checked_div(y).unwrap_or(mask),
                    x.checked_rem(y).unwrap_or(x),
                    sx.checked_div(sy).unwrap_or(if sx < 0 { 1 } else { -1 }) as u64,
                    sx.checked_rem(sy).unwrap_or(sx) as u64,
                    x << y,
                    x >> y,
                    (sx >> y) as u64,
                    (x << shift) | (x >> (w - shift)),
                    (x >> shift) | (x << (w - shift)),
                ];
                for (i, (term, result)) in terms.iter().zip(expected).enumerate() {
                    assert_eq!(
                        m.u64(term),
                        Some(result & mask),
                        "op {i}, width {w}, x={x}, y={y}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn infer_inputs_from_quotient_remainder_and_shift() -> Result<(), Error> {
    let mut s = Solver::new();
    let x = s.variable("x", 8)?;
    let shift = s.variable("shift", 8)?;
    let c = |n| s.constant(n, 8);
    let (q, r) = x.udiv_rem(&c(7)?)?;
    let quotient = q.eq(&c(5)?)?;
    let remainder = r.eq(&c(3)?)?;
    let shifted = x.shl(&shift)?.eq(&c(152)?)?;
    s.assert(&quotient)?;
    s.assert(&remainder)?;
    s.assert(&shifted)?;
    let Outcome::Sat(m) = s.check() else { panic!() };
    assert_eq!(m.u64(&x), Some(38));
    assert_eq!(m.u64(&shift), Some(2));
    assert!(matches!(
        s.check_assuming(&[x.eq(&s.constant(38, 8)?)?.not()])?,
        Outcome::Unsat
    ));
    Ok(())
}

#[test]
fn full_width_shift_counts_saturate_and_rotations_wrap() -> Result<(), Error> {
    let s = Solver::new();
    let x = s.variable("x", 64)?;
    let count = s.variable("count", 64)?;
    let shifts = [
        x.shl(&count)?,
        x.lshr(&count)?,
        x.ashr(&count)?,
        x.rol(&count)?,
        x.ror(&count)?,
    ];
    for value in [1, 0x8000_0000_0000_0001] {
        for n in [0, 1, 63, 64, 65, 128, 1 << 63, u64::MAX] {
            let fixed = [
                x.eq(&s.constant(value, 64)?)?,
                count.eq(&s.constant(n, 64)?)?,
            ];
            let Outcome::Sat(model) = s.check_assuming(&fixed)? else {
                panic!()
            };
            let expected = [
                if n >= 64 { 0 } else { value << n },
                if n >= 64 { 0 } else { value >> n },
                ((value as i64) >> n.min(63)) as u64,
                value.rotate_left(n as u32),
                value.rotate_right(n as u32),
            ];
            for (term, result) in shifts.iter().zip(expected) {
                assert_eq!(model.u64(term), Some(result), "value={value}, count={n}");
            }
        }
    }
    Ok(())
}
