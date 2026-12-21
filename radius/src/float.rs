//! IEEE binary arithmetic encoded with bit-vector operations. The underlying
//! solver needs no floating-point sort. All data-dependent choices stay symbolic.
use crate::solver::BitVec as B;
use crate::value::make_bv;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Op {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Copy)]
pub(crate) struct Format {
    exp: u32,
    frac: u32,
}

struct Parts {
    sign: B,
    exp: B,
    sig: B,
    zero: B,
    inf: B,
    nan: B,
}

fn bit(x: &B, i: u32) -> B {
    x.slice(i, i)
}
fn num(x: &B, n: u64) -> B {
    make_bv(x, n, x.get_width())
}
fn unsigned(x: &B, width: u32) -> B {
    match x.get_width().cmp(&width) {
        std::cmp::Ordering::Less => x.uext(width - x.get_width()),
        std::cmp::Ordering::Equal => x.clone(),
        std::cmp::Ordering::Greater => x.slice(width - 1, 0),
    }
}

// Collapse all discarded bits into the low sticky bit, including shifts
// greater than the word width. Saturate before narrowing a shift count.
fn jam(x: &B, amount: &B) -> B {
    let width = x.get_width();
    let shift = if amount.get_width() > width {
        let limit = num(amount, u64::from(width));
        unsigned(&amount.ugt(&limit).cond_bv(&limit, amount), width)
    } else {
        unsigned(amount, width)
    };
    let hi = x.srl(&shift);
    let sticky = hi.sll(&shift)._ne(x);
    hi.or(&sticky.uext(width - 1))
}

// Left-normalize a nonnegative significand in logarithmic stages.
fn normalize(mut sig: B, mut exp: B, top: u32) -> (B, B) {
    let mut n = 1 << top.ilog2();
    while n > 0 {
        let shift = sig.slice(top, top + 1 - n).redor().not();
        sig = shift.cond_bv(&sig.sll(&num(&sig, n.into())), &sig);
        exp = shift.cond_bv(&exp.sub(&num(&exp, n.into())), &exp);
        n >>= 1;
    }
    (sig, exp)
}

impl Format {
    pub(crate) const DOUBLE: Self = Self { exp: 11, frac: 52 };

    pub(crate) fn convert(self, x: &B, to: Self, mode: &B) -> B {
        if self.frac == to.frac {
            return x.clone();
        }
        let a = self.unpack(x);
        let width = to.frac + to.exp + 1;
        let ew = self.exp.max(to.exp) + 2;
        let exponent = a.exp.sext(ew - self.exp - 2);
        let exponent = exponent
            .sub(&num(&exponent, self.bias()))
            .add(&num(&exponent, to.bias()));
        let extended = a.sig.uext(1).concat(&make_bv(x, 0, 3));
        let raw = x.slice(self.frac - 1, 0);
        let (sig, payload) = if self.frac > to.frac {
            let n = self.frac - to.frac;
            (
                jam(&extended, &num(&extended, n.into())).slice(to.frac + 4, 0),
                raw.slice(self.frac - 1, n),
            )
        } else {
            let zeros = make_bv(x, 0, to.frac - self.frac);
            (extended.concat(&zeros), raw.concat(&zeros))
        };
        let rounded = to.round(&a.sign, &exponent, &sig, mode);
        let inf = make_bv(x, to.max_exp() << to.frac, width - 1);
        let quiet = payload.or(&num(&payload, 1 << (to.frac - 1)));
        let nan = inf.or(&quiet.uext(to.exp));
        let special = a.sign.concat(&a.nan.cond_bv(&nan, &inf));
        a.inf.or(&a.nan).cond_bv(&special, &rounded)
    }

    /// Ordered equality and less-than. Both signed zeros compare equal.
    pub(crate) fn compare(self, x: &B, y: &B) -> (B, B) {
        let high = self.frac + self.exp;
        let sx = bit(x, high);
        let sy = bit(y, high);
        let ordered = self.nan(x).or(&self.nan(y)).not();
        let zeros = x.or(y).slice(high - 1, 0).redor().not();
        let eq = x._eq(y).or(&zeros).and(&ordered);
        let lt = sx.xor(&sy).cond_bv(&sx, &sx.cond_bv(&x.ugt(y), &x.ult(y)));
        (eq, lt.and(&ordered).and(&zeros.not()))
    }

    pub(crate) fn new(width: u32) -> Option<Self> {
        let exp = match width {
            16 => 5,
            32 => 8,
            64 => 11,
            _ => return None,
        };
        Some(Self {
            exp,
            frac: width - exp - 1,
        })
    }
    fn bias(self) -> u64 {
        (1 << (self.exp - 1)) - 1
    }
    fn max_exp(self) -> u64 {
        (1 << self.exp) - 1
    }
    fn infinity(self, x: &B) -> B {
        num(x, self.max_exp() << self.frac)
    }
    pub(crate) fn nan(self, x: &B) -> B {
        let frac = x.slice(self.frac - 1, 0);
        let exp = x.slice(self.frac + self.exp - 1, self.frac);
        exp._eq(&num(&exp, self.max_exp())).and(&frac.redor())
    }

    pub(crate) fn flush(self, x: &B, enabled: &B) -> B {
        let high = self.frac + self.exp;
        let subnormal = x.slice(high - 1, self.frac).redor().not();
        let zero = bit(x, high).concat(&make_bv(x, 0, high));
        enabled.and(&subnormal).cond_bv(&zero, x)
    }

    fn unpack(self, x: &B) -> Parts {
        let f = self.frac;
        let sign = bit(x, f + self.exp);
        let e = x.slice(f + self.exp - 1, f);
        let mag = x.slice(f + self.exp - 1, 0);
        let zero = mag.redor().not();
        let inf = mag._eq(&num(&mag, self.max_exp() << f));
        let nan = self.nan(x);
        let normal = e.redor();
        // Two extra signed exponent bits accommodate products and subnormals.
        let exp = normal.cond_bv(&e, &num(&e, 1)).uext(2);
        let sig = normal.concat(&x.slice(f - 1, 0));
        let (sig, exp) = normalize(sig, exp, f);
        Parts {
            sign,
            exp,
            sig,
            zero,
            inf,
            nan,
        }
    }

    // sig has a carry bit, hidden bit, fraction, guard, round and sticky.
    // Mode bits follow MXCSR: nearest-even, down, up, toward zero.
    fn round(self, sign: &B, exp: &B, sig: &B, mode: &B) -> B {
        let f = self.frac;
        let carry = bit(sig, f + 4);
        let exp = exp.add(&unsigned(&carry, exp.get_width()));
        let sig = carry.cond_bv(&jam(sig, &num(sig, 1)), sig);
        let one = num(&exp, 1);
        let tiny = exp.slt(&one);
        let sig = tiny.cond_bv(&jam(&sig, &one.sub(&exp)), &sig);
        let exp = tiny.cond_bv(&one, &exp);
        let nearest = mode._eq(&num(mode, 0));
        let away = mode
            ._eq(&num(mode, 1))
            .and(sign)
            .or(&mode._eq(&num(mode, 2)).and(&sign.not()));
        let tie_even = bit(&sig, 2).and(&sig.slice(1, 0).redor().or(&bit(&sig, 3)));
        let increment = nearest.cond_bv(&tie_even, &away.and(&sig.slice(2, 0).redor()));
        let w = f + self.exp;
        // Folding in the hidden bit carries into the exponent at both the
        // subnormal boundary and the next power of two.
        let base = exp
            .sub(&one)
            .slice(self.exp - 1, 0)
            .concat(&make_bv(sign, 0, f));
        let mag = base
            .add(&unsigned(&sig.slice(f + 3, 3), w))
            .add(&unsigned(&increment, w));
        let inf = num(&mag, self.max_exp() << f);
        let overflow = exp.sgte(&num(&exp, self.max_exp())).or(&mag.ugte(&inf));
        let limit = nearest.or(&away).cond_bv(&inf, &inf.sub(&num(&inf, 1)));
        let rounded = overflow.cond_bv(&limit, &mag);
        sign.concat(&sig.redor().cond_bv(&rounded, &num(&rounded, 0)))
    }

    /// Square root by base-four digit recurrence, retaining a sticky remainder.
    pub(crate) fn sqrt(self, x: &B, mode: &B) -> B {
        let a = self.unpack(x);
        let f = self.frac;
        let bias = num(&a.exp, self.bias());
        let exp = a.exp.sub(&bias);
        let rad = a.sig.uext(1).concat(&make_bv(x, 0, f + 6));
        let rad = bit(&exp, 0).cond_bv(&rad.sll(&num(&rad, 1)), &rad);
        let exp = exp.sra(&num(&exp, 1)).add(&bias);
        let mut root = make_bv(x, 0, f + 6);
        let mut rem = root.clone();
        let one = num(&root, 1);
        let two = num(&root, 2);
        for i in (0..f + 4).rev() {
            let pair = rad.slice(2 * i + 1, 2 * i).uext(f + 4);
            rem = rem.sll(&two).or(&pair);
            let trial = root.sll(&two).or(&one);
            let fits = rem.ugte(&trial);
            rem = fits.cond_bv(&rem.sub(&trial), &rem);
            root = root.sll(&one).or(&fits.uext(f + 5));
        }
        let sig = root.slice(f + 4, 0).or(&rem.redor().uext(f + 4));
        let value = self.round(&a.sign, &exp, &sig, mode);
        let quiet = num(x, 1 << (f - 1));
        let special = a
            .sign
            .cond_bv(&self.infinity(x).or(&quiet), &a.inf.cond_bv(x, &value));
        a.nan.cond_bv(&x.or(&quiet), &a.zero.cond_bv(x, &special))
    }

    /// Convert a 64-bit integer to binary64 with one nearest-even rounding.
    pub(crate) fn integer_to_double(x: &B, signed: bool) -> B {
        let sign = if signed { bit(x, 63) } else { make_bv(x, 0, 1) };
        let mag = sign.cond_bv(&x.neg(), x);
        let (sig, exp) = normalize(mag, make_bv(x, 1023 + 63, 13), 63);
        let sig = jam(&sig, &num(&sig, 8)).slice(56, 0);
        Self::DOUBLE.round(&sign, &exp, &sig, &make_bv(x, 0, 2))
    }

    // ESIL D2I truncates and returns zero outside its open signed range.
    pub(crate) fn double_to_integer(x: &B) -> B {
        let a = Self::DOUBLE.unpack(x);
        let exp = a.exp.sub(&num(&a.exp, 1023));
        let dist = exp.sub(&num(&exp, 52));
        let mag = a.sig.uext(11);
        let n = dist
            .slt(&num(&exp, 0))
            .cond_bv(&mag.srl(&dist.neg().uext(51)), &mag.sll(&dist.uext(51)));
        let signed = a.sign.cond_bv(&n.neg(), &n);
        exp.slt(&num(&exp, 63)).cond_bv(&signed, &num(x, 0))
    }

    /// Round a binary64 value to an integral float. ESIL ROUND breaks ties
    /// away from zero, unlike the default arithmetic rounding direction.
    pub(crate) fn integral(x: &B, op: &crate::operations::Operations) -> B {
        use crate::operations::Operations;
        let sign = bit(x, 63);
        let mag = x.slice(62, 0);
        let exp = x.slice(62, 52);
        let dist = num(&exp, 1075).sub(&exp).uext(52);
        let step = num(&mag, 1).sll(&dist);
        let discarded = mag.and(&step.sub(&num(&mag, 1)));
        let whole = mag.sub(&discarded);
        let (inc, bump) = match op {
            Operations::Floor => (sign.clone(), sign.clone()),
            Operations::Ceiling => (sign.not(), sign.not()),
            _ => (
                discarded.ugte(&step.srl(&num(&step, 1))),
                exp._eq(&num(&exp, 1022)),
            ),
        };
        let rounded = inc
            .and(&discarded.redor())
            .cond_bv(&whole.add(&step), &whole);
        let small = bump
            .and(&mag.redor())
            .cond_bv(&num(&mag, 1f64.to_bits()), &num(&mag, 0));
        let value = exp.ult(&num(&exp, 1023)).cond_bv(&small, &rounded);
        exp.ugte(&num(&exp, 1075)).cond_bv(x, &sign.concat(&value))
    }

    /// Multiply and accumulate before rounding. Keep the entire product
    /// through cancellation, then reduce to guard, round and sticky bits.
    pub(crate) fn fused(self, x: &B, y: &B, z: &B, mode: &B) -> B {
        let f = self.frac;
        let a = self.unpack(x);
        let b = self.unpack(y);
        let c = self.unpack(z);
        let sign = a.sign.xor(&b.sign);
        let product = a.sig.uext(f + 1).mul(&b.sig.uext(f + 1));
        let high = bit(&product, 2 * f + 1);
        let pe = a
            .exp
            .add(&b.exp)
            .sub(&num(&a.exp, self.bias()))
            .add(&unsigned(&high, a.exp.get_width()));
        let p = product.uext(1).concat(&make_bv(x, 0, 3));
        let p = high.cond_bv(&p, &p.sll(&num(&p, 1)));
        let q = c.sig.uext(1).concat(&make_bv(x, 0, f + 4));
        let product_zero = a.zero.or(&b.zero);
        let swap = product_zero.or(&c
            .zero
            .not()
            .and(&pe.slt(&c.exp).or(&pe._eq(&c.exp).and(&p.ult(&q)))));
        let exp = swap.cond_bv(&c.exp, &pe);
        let diff = exp.sub(&swap.cond_bv(&pe, &c.exp));
        let large = swap.cond_bv(&q, &p);
        let small = jam(&swap.cond_bv(&p, &q), &diff);
        let opposite = sign.xor(&c.sign);
        let difference = large.sub(&small);
        let (norm, lower) = normalize(difference.clone(), exp.clone(), 2 * f + 4);
        let sig = opposite.cond_bv(&norm, &large.add(&small));
        let sig = jam(&sig, &num(&sig, u64::from(f + 1))).slice(f + 4, 0);
        let negative = swap.cond_bv(&c.sign, &sign);
        let negative = opposite
            .and(&difference.redor().not())
            .cond_bv(&mode._eq(&num(mode, 1)), &negative);
        let rounded = self.round(&negative, &opposite.cond_bv(&lower, &exp), &sig, mode);
        let inf = self.infinity(x);
        let pinf = a.inf.or(&b.inf);
        let invalid = pinf.and(&product_zero.or(&c.inf.and(&opposite)));
        let infinite = sign.concat(&inf.slice(self.exp + f - 1, 0));
        let out = pinf.cond_bv(&infinite, &c.inf.cond_bv(z, &rounded));
        let quiet = num(x, 1 << (f - 1));
        let out = invalid.cond_bv(&inf.or(&quiet), &out);
        let out = b.nan.cond_bv(&y.or(&quiet), &out);
        let out = a.nan.cond_bv(&x.or(&quiet), &out);
        c.nan.cond_bv(&z.or(&quiet), &out)
    }

    pub(crate) fn binary(self, op: Op, x: &B, y: &B, mode: &B) -> B {
        let f = self.frac;
        let a = self.unpack(x);
        let mut b = self.unpack(y);
        let inf = self.infinity(x);
        let sign = a.sign.xor(&b.sign);
        let signed_inf = sign.concat(&inf.slice(f + self.exp - 1, 0));
        let signed_zero = sign.concat(&make_bv(x, 0, f + self.exp));
        let (out, invalid) = match op {
            Op::Add | Op::Sub => {
                if op == Op::Sub {
                    b.sign = b.sign.not();
                }
                let swap = x
                    .slice(f + self.exp - 1, 0)
                    .ult(&y.slice(f + self.exp - 1, 0));
                let large = swap.cond_bv(&b.sig, &a.sig);
                let small = swap.cond_bv(&a.sig, &b.sig);
                let exp = swap.cond_bv(&b.exp, &a.exp);
                let diff = exp.sub(&swap.cond_bv(&a.exp, &b.exp));
                let extend = |v: &B| v.uext(1).concat(&make_bv(x, 0, 3));
                let lhs = extend(&large);
                let rhs = jam(&extend(&small), &diff);
                let opposite = a.sign.xor(&b.sign);
                let sub = lhs.sub(&rhs);
                let (norm, lower) = normalize(sub.clone(), exp.clone(), f + 3);
                let sig = opposite.cond_bv(&norm, &lhs.add(&rhs));
                let exp = opposite.cond_bv(&lower, &exp);
                let negative = swap.cond_bv(&b.sign, &a.sign);
                let negative = opposite
                    .and(&sub.redor().not())
                    .cond_bv(&mode._eq(&num(mode, 1)), &negative);
                let rounded = self.round(&negative, &exp, &sig, mode);
                let infinite = swap
                    .cond_bv(&b.sign, &a.sign)
                    .concat(&inf.slice(f + self.exp - 1, 0));
                (
                    a.inf.or(&b.inf).cond_bv(&infinite, &rounded),
                    a.inf.and(&b.inf).and(&opposite),
                )
            }
            Op::Mul => {
                let product = a.sig.uext(f + 1).mul(&b.sig.uext(f + 1));
                let sig = jam(&product, &num(&product, (f - 3).into())).slice(f + 4, 0);
                let exp = a.exp.add(&b.exp).sub(&num(&a.exp, self.bias()));
                let rounded = self.round(&sign, &exp, &sig, mode);
                let zero = a.zero.or(&b.zero);
                let infinite = a.inf.or(&b.inf);
                (
                    infinite.cond_bv(&signed_inf, &zero.cond_bv(&signed_zero, &rounded)),
                    infinite.and(&zero),
                )
            }
            Op::Div => {
                let numerator = a.sig.concat(&make_bv(x, 0, f + 4));
                let divisor = b.sig.uext(f + 4);
                let sticky = numerator.urem(&divisor).redor().uext(f + 4);
                let sig = numerator.udiv(&divisor).slice(f + 4, 0).or(&sticky);
                let exp = a.exp.sub(&b.exp).add(&num(&a.exp, self.bias() - 1));
                let rounded = self.round(&sign, &exp, &sig, mode);
                let zero = a.zero.or(&b.inf);
                let infinite = a.inf.or(&b.zero);
                (
                    infinite.cond_bv(&signed_inf, &zero.cond_bv(&signed_zero, &rounded)),
                    infinite.and(&zero),
                )
            }
        };
        let quiet = num(x, 1 << (f - 1));
        let result = invalid.cond_bv(&inf.or(&quiet), &out);
        a.nan
            .cond_bv(&x.or(&quiet), &b.nan.cond_bv(&y.or(&quiet), &result))
    }
}

#[test]
fn binary32_reference() {
    use crate::solver::Solver;
    let s = Solver::default();
    let fmt = Format::new(32).unwrap();
    let mut inputs = vec![
        0, 1, 2, 0x7fffff, 0x800000, 0x7f7fffff, 0x7f800000, 0xff800000, 0x80000000, 0x7fc01234,
        0x3f800000, 0xbf800000, 0x3f000000, 0x33800000,
    ];
    let mut seed = 567u32;
    for _ in 0..24 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        inputs.push(seed);
    }
    for &a in &inputs {
        for &b in &inputs {
            let (x, y) = (f32::from_bits(a), f32::from_bits(b));
            for (op, expected) in [
                (Op::Add, x + y),
                (Op::Sub, x - y),
                (Op::Mul, x * y),
                (Op::Div, x / y),
            ] {
                let v = fmt.binary(op, &s.bvv(a.into(), 32), &s.bvv(b.into(), 32), &s.bvv(0, 2));
                let raw = v.as_u64().unwrap() as u32;
                if expected.is_nan() {
                    assert!(f32::from_bits(raw).is_nan())
                } else {
                    assert_eq!(
                        raw,
                        expected.to_bits(),
                        "{x:?}, {y:?}, expected {expected:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn conversions_and_rounding() {
    let s = crate::solver::Solver::default();
    let single = Format::new(32).unwrap();
    let double = Format::DOUBLE;
    let nearest = s.bvv(0, 2);
    for value in [
        0.,
        -0.,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1.0,
        1.0 / 3.,
        f64::MAX,
        f64::MIN_POSITIVE,
        2f64.powi(-149),
        2f64.powi(-150),
    ] {
        let small = double.convert(&s.bvv(value.to_bits(), 64), single, &nearest);
        assert_eq!(small.as_u64(), Some((value as f32).to_bits().into()));
        let back = single.convert(&small, double, &nearest);
        assert_eq!(back.as_u64(), Some((value as f32 as f64).to_bits()));
    }
    for sign in [0u64, 1 << 31] {
        let x = s.bvv(sign | 0x3f800000, 32);
        let y = s.bvv(sign | 0x33800000, 32);
        for rc in 0..4 {
            let away = if sign == 0 { rc == 2 } else { rc == 1 };
            let sum = single.binary(Op::Add, &x, &y, &s.bvv(rc, 2));
            assert_eq!(sum.as_u64(), Some(sign | 0x3f800000 | u64::from(away)));
        }
    }
}

#[test]
fn symbolic_double_arithmetic_keeps_both_inputs_free() {
    use crate::solver::Solver;
    let mut s = Solver::default();
    let x = s.bv("float_x", 64);
    let y = s.bv("float_y", 64);
    let ops = [Op::Add, Op::Sub, Op::Mul, Op::Div]
        .map(|op| Format::DOUBLE.binary(op, &x, &y, &s.bvv(0, 2)));
    for (a, b) in [
        (1.25f64, -2.5f64),
        (-0., -1.),
        (f64::MAX, 2.),
        (f64::MIN_POSITIVE, 3.),
        (f64::from_bits(3), f64::from_bits(2)),
    ] {
        s.push();
        s.assert_bv(&x._eq(&s.bvv(a.to_bits(), 64)));
        s.assert_bv(&y._eq(&s.bvv(b.to_bits(), 64)));
        for (expr, result) in ops.iter().zip([a + b, a - b, a * b, a / b]) {
            assert_eq!(s.model(expr).unwrap().as_u64(), Some(result.to_bits()));
        }
        s.pop();
    }
    assert!(s.assertions.is_empty());
}

#[test]
fn unary_operations_match_numeric_boundaries() {
    use crate::operations::Operations::*;
    let s = crate::solver::Solver::default();
    for x in [
        0.,
        -0.,
        0.3,
        -0.5,
        -1.5,
        2.5,
        3.8,
        1234567.89,
        2f64.powi(52),
        f64::MAX,
        f64::MIN_POSITIVE,
        f64::from_bits(1),
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        let raw = s.bvv(x.to_bits(), 64);
        for (op, expected) in [(Floor, x.floor()), (Ceiling, x.ceil()), (Round, x.round())] {
            assert_eq!(
                Format::integral(&raw, &op).as_u64(),
                Some(expected.to_bits()),
                "{op:?} {x}"
            );
        }
        let root = Format::DOUBLE.sqrt(&raw, &s.bvv(0, 2)).as_u64().unwrap();
        if x < 0. {
            assert!(f64::from_bits(root).is_nan())
        } else {
            assert_eq!(root, x.sqrt().to_bits(), "{x}");
        }
        let integer = if x.abs() >= 2f64.powi(63) {
            0
        } else {
            x as i64 as u64
        };
        assert_eq!(Format::double_to_integer(&raw).as_u64(), Some(integer));
        for signed in [true, false] {
            let n = x.to_bits();
            let expected = if signed { n as i64 as f64 } else { n as f64 };
            assert_eq!(
                Format::integer_to_double(&raw, signed).as_u64(),
                Some(expected.to_bits())
            );
        }
    }
}

#[test]
fn fused_product_rounds_once_after_cancellation() {
    let s = crate::solver::Solver::default();
    let cases = [
        0.,
        -0.,
        1.,
        -1.,
        1. + f64::EPSILON,
        1. - f64::EPSILON,
        f64::from_bits(1),
        f64::MIN_POSITIVE,
        f64::MAX,
        f64::INFINITY,
    ];
    for a in cases {
        for b in cases {
            for c in cases {
                let [x, y, z] = [a, b, c].map(|v| s.bvv(v.to_bits(), 64));
                let bits = Format::DOUBLE
                    .fused(&x, &y, &z, &s.bvv(0, 2))
                    .as_u64()
                    .unwrap();
                let expected = a.mul_add(b, c);
                if expected.is_nan() {
                    assert!(f64::from_bits(bits).is_nan())
                } else {
                    assert_eq!(bits, expected.to_bits(), "{a} * {b} + {c}");
                }
            }
        }
    }
}
