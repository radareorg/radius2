use crate::solver::BitVec;
use boolector::{Btor, BV};
use std::cmp::Ordering;
use std::ops;
use std::sync::Arc;

#[inline]
pub fn log2(x: u32) -> u32 {
    31 - x.leading_zeros()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A concrete u64 value and an optional taint value
    Concrete(u64, u64),
    /// A symbolic bitvector value and an optional taint value
    Symbolic(BitVec, u64),
}

impl Default for Value {
    fn default() -> Self {
        Value::Concrete(0, 0)
    }
}

#[inline]
pub fn make_bv(bv: &BitVec, val: u64, n: u32) -> BitVec {
    BV::from_u64(bv.get_btor(), val, n)
}

#[inline]
pub fn value_to_bv(btor: Arc<Btor>, value: Value) -> BitVec {
    match value {
        Value::Concrete(val, _t) => BV::from_u64(btor, val, 64),
        Value::Symbolic(val, _t) => val,
    }
}

#[inline]
pub fn cond_value(cond: &BitVec, v1: Value, v2: Value) -> BitVec {
    cond.cond_bv(
        &value_to_bv(cond.get_btor(), v1),
        &value_to_bv(cond.get_btor(), v2),
    )
}

#[inline]
fn rot_mask(sz: u32) -> u64 {
    if sz >= 64 {
        u64::MAX
    } else {
        (1 << sz) - 1
    }
}

#[derive(Clone, Copy)]
enum Shift {
    Left,
    Right,
    Arithmetic,
    RotateLeft,
    RotateRight,
}

impl Shift {
    fn concrete(self, a: u64, b: u64, width: u32) -> u64 {
        match self {
            Self::Left => {
                if b >= 64 {
                    0
                } else {
                    a << b
                }
            }
            Self::Right => {
                if b >= 64 {
                    0
                } else {
                    a >> b
                }
            }
            Self::Arithmetic => {
                let shift = 64 - width;
                let signed = ((a as i64) << shift) >> shift;
                (signed >> b.min(63)) as u64
            }
            Self::RotateLeft | Self::RotateRight => {
                let mask = rot_mask(width);
                let a = a & mask;
                let b = b % u64::from(width);
                if b == 0 {
                    return a;
                }
                let other = u64::from(width) - b;
                if matches!(self, Self::RotateLeft) {
                    ((a << b) | (a >> other)) & mask
                } else {
                    ((a >> b) | (a << other)) & mask
                }
            }
        }
    }

    fn apply(self, lhs: Value, rhs: Value, width: u32) -> Value {
        let taint = lhs.get_taint() | rhs.get_taint();
        let a = match (lhs, &rhs) {
            (Value::Concrete(a, _), Value::Concrete(b, _)) => {
                return Value::Concrete(self.concrete(a, *b, width), taint);
            }
            (Value::Concrete(a, _), Value::Symbolic(b, _)) => make_bv(b, a, width),
            (Value::Symbolic(a, _), _) => match a.get_width().cmp(&width) {
                Ordering::Equal => a,
                Ordering::Greater => a.slice(width - 1, 0),
                Ordering::Less => a.uext(width - a.get_width()),
            },
        };
        // Boolector accepts equal widths. Reduce wider counts before slicing
        // so high bits cannot turn an oversized shift into a shift by zero.
        let rotate = matches!(self, Self::RotateLeft | Self::RotateRight);
        let b = match rhs {
            Value::Concrete(n, _) => {
                let w = u64::from(width);
                make_bv(&a, if rotate { n % w } else { n.min(w) }, width)
            }
            Value::Symbolic(b, _) => match b.get_width().cmp(&width) {
                Ordering::Equal => b,
                Ordering::Less => b.uext(width - b.get_width()),
                Ordering::Greater => {
                    let limit = make_bv(&b, width.into(), b.get_width());
                    let count = if rotate {
                        b.urem(&limit)
                    } else {
                        b.ugte(&limit).cond_bv(&limit, &b)
                    };
                    count.slice(width - 1, 0)
                }
            },
        };
        let result = match self {
            Self::Left => a.sll(&b),
            Self::Right => a.srl(&b),
            Self::Arithmetic if width < 64 => a.sra(&b).sext(64 - width),
            Self::Arithmetic => a.sra(&b),
            Self::RotateLeft => a.rol(&b),
            Self::RotateRight => a.ror(&b),
        };
        Value::Symbolic(result, taint)
    }
}

impl Value {
    // Concrete operands take the symbolic operand's width. For two symbolic
    // operands, extend only the narrower one, keeping operand order intact.
    #[inline]
    fn binary(
        &self,
        rhs: &Value,
        extend: fn(&BitVec, u32) -> BitVec,
        concrete: impl FnOnce(u64, u64) -> u64,
        symbolic: impl FnOnce(&BitVec, &BitVec) -> BitVec,
    ) -> Value {
        let taint = self.get_taint() | rhs.get_taint();
        let result = match (self, rhs) {
            (Self::Concrete(a, _), Self::Concrete(b, _)) => {
                return Self::Concrete(concrete(*a, *b), taint)
            }
            (Self::Symbolic(a, _), Self::Concrete(b, _)) => {
                symbolic(a, &make_bv(a, *b, a.get_width()))
            }
            (Self::Concrete(a, _), Self::Symbolic(b, _)) => {
                symbolic(&make_bv(b, *a, b.get_width()), b)
            }
            (Self::Symbolic(a, _), Self::Symbolic(b, _)) => {
                let (left, right) = (a.get_width(), b.get_width());
                match left.cmp(&right) {
                    Ordering::Equal => symbolic(a, b),
                    Ordering::Greater => symbolic(a, &extend(b, left - right)),
                    Ordering::Less => symbolic(&extend(a, right - left), b),
                }
            }
        };
        Self::Symbolic(result, taint)
    }
}

impl ops::Add<Value> for Value {
    type Output = Value;

    #[inline]
    fn add(self, rhs: Value) -> Value {
        Value::add(&self, &rhs)
    }
}

impl ops::Sub<Value> for Value {
    type Output = Value;

    #[inline]
    fn sub(self, rhs: Value) -> Value {
        Value::sub(&self, &rhs)
    }
}

impl ops::Mul<Value> for Value {
    type Output = Value;

    #[inline]
    fn mul(self, rhs: Value) -> Value {
        Value::mul(&self, &rhs)
    }
}

impl ops::Div<Value> for Value {
    type Output = Value;

    #[inline]
    fn div(self, rhs: Value) -> Value {
        Value::div(&self, &rhs)
    }
}

impl ops::Rem<Value> for Value {
    type Output = Value;

    #[inline]
    fn rem(self, rhs: Value) -> Value {
        Value::rem(&self, &rhs)
    }
}

impl ops::BitAnd<Value> for Value {
    type Output = Value;

    #[inline]
    fn bitand(self, rhs: Value) -> Value {
        Value::and(&self, &rhs)
    }
}

impl ops::BitOr<Value> for Value {
    type Output = Value;

    #[inline]
    fn bitor(self, rhs: Value) -> Value {
        Value::or(&self, &rhs)
    }
}

impl ops::BitXor<Value> for Value {
    type Output = Value;

    #[inline]
    fn bitxor(self, rhs: Value) -> Value {
        // XOR of identical concrete values clears their common taint.
        if self.is_concrete() && self == rhs {
            return vc(0);
        }
        Value::xor(&self, &rhs)
    }
}

impl ops::Not for Value {
    type Output = Value;

    #[inline]
    fn not(self) -> Value {
        match self {
            Value::Concrete(a, t) => Value::Concrete((a == 0) as u64, t),
            Value::Symbolic(a, t) => {
                let zero = BV::zero(a.get_btor(), a.get_width());
                Value::Symbolic(a._eq(&zero).uext(a.get_width() - 1), t)
            }
        }
    }
}

impl ops::Neg for Value {
    type Output = Value;

    #[inline]
    fn neg(self) -> Value {
        match self {
            Value::Concrete(a, t) => Value::Concrete(a.wrapping_neg(), t),
            Value::Symbolic(a, t) => Value::Symbolic(a.neg(), t),
        }
    }
}

impl ops::Shl<Value> for Value {
    type Output = Value;

    #[inline]
    fn shl(self, rhs: Value) -> Value {
        let width = self.size();
        Shift::Left.apply(self, rhs, width)
    }
}

impl ops::Shr<Value> for Value {
    type Output = Value;

    #[inline]
    fn shr(self, rhs: Value) -> Value {
        let width = self.size();
        Shift::Right.apply(self, rhs, width)
    }
}

impl Value {
    #[inline]
    pub fn sdiv(self, rhs: Value) -> Value {
        self.binary(
            &rhs,
            BitVec::sext,
            |a, b| {
                let a = a as i64;
                // Signed bit-vector division by zero depends on the dividend's sign.
                if b == 0 {
                    if a < 0 {
                        1
                    } else {
                        u64::MAX
                    }
                } else {
                    a.wrapping_div(b as i64) as u64
                }
            },
            BitVec::sdiv,
        )
    }

    #[inline]
    pub fn srem(self, rhs: Value) -> Value {
        self.binary(
            &rhs,
            BitVec::sext,
            |a, b| {
                if b == 0 {
                    a
                } else {
                    (a as i64).wrapping_rem(b as i64) as u64
                }
            },
            BitVec::srem,
        )
    }

    #[inline]
    pub fn asr(self, rhs: Value, sz: u32) -> Value {
        Shift::Arithmetic.apply(self, rhs, sz)
    }

    #[inline]
    pub fn ror(self, rhs: Value, sz: u32) -> Value {
        Shift::RotateRight.apply(self, rhs, sz)
    }

    #[inline]
    pub fn rol(self, rhs: Value, sz: u32) -> Value {
        Shift::RotateLeft.apply(self, rhs, sz)
    }

    // get whether values are equivalent
    #[inline]
    pub fn eq(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, |a, b| u64::from(a == b), BitVec::_eq)
    }

    // check if values are *identical*
    #[inline]
    pub fn id(&self, rhs: &Value) -> Value {
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                Value::Concrete((a == b) as u64, *t1 | *t2)
            }
            (Value::Symbolic(bits, t1), Value::Concrete(n, t2))
            | (Value::Concrete(n, t2), Value::Symbolic(bits, t1)) => {
                Value::Concrete((bits.as_u64() == Some(*n)) as u64, *t1 | *t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                Value::Concrete((a == b) as u64, *t1 | *t2)
            }
        }
    }

    #[inline]
    pub fn slt(&self, rhs: &Value) -> Value {
        self.binary(
            rhs,
            BitVec::sext,
            |a, b| u64::from((a as i64) < (b as i64)),
            BitVec::slt,
        )
    }

    #[inline]
    pub fn slte(&self, rhs: &Value) -> Value {
        self.binary(
            rhs,
            BitVec::sext,
            |a, b| u64::from((a as i64) <= (b as i64)),
            BitVec::slte,
        )
    }

    #[inline]
    pub fn sgt(&self, rhs: &Value) -> Value {
        self.binary(
            rhs,
            BitVec::sext,
            |a, b| u64::from((a as i64) > (b as i64)),
            BitVec::sgt,
        )
    }

    #[inline]
    pub fn sgte(self, rhs: &Value) -> Value {
        self.binary(
            rhs,
            BitVec::sext,
            |a, b| u64::from((a as i64) >= (b as i64)),
            BitVec::sgte,
        )
    }

    #[inline]
    pub fn ult(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, |a, b| u64::from(a < b), BitVec::ult)
    }

    #[inline]
    pub fn ulte(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, |a, b| u64::from(a <= b), BitVec::ulte)
    }

    #[inline]
    pub fn ugt(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, |a, b| u64::from(a > b), BitVec::ugt)
    }

    #[inline]
    pub fn ugte(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, |a, b| u64::from(a >= b), BitVec::ugte)
    }

    #[inline]
    pub fn uext(&self, rhs: &Value) -> Value {
        self.extend_word(rhs, false)
    }

    #[inline]
    pub fn sext(&self, rhs: &Value) -> Value {
        self.extend_word(rhs, true)
    }

    // ESIL specifies the source width, Boolector takes the number of added bits.
    fn extend_word(&self, rhs: &Value, signed: bool) -> Value {
        let taint = self.get_taint() | rhs.get_taint();
        let width = rhs.as_u64().unwrap_or(64).min(64) as u32;
        if width == 0 {
            return Value::Concrete(0, taint);
        }
        match self {
            Value::Concrete(value, _) => {
                let shift = 64 - width;
                let result = if signed {
                    (((value << shift) as i64) >> shift) as u64
                } else {
                    value & rot_mask(width)
                };
                Value::Concrete(result, taint)
            }
            Value::Symbolic(value, _) => {
                let width = width.min(value.get_width());
                let low = value.slice(width - 1, 0);
                let result = if signed {
                    low.sext(64 - width)
                } else {
                    low.uext(64 - width)
                };
                Value::Symbolic(result, taint)
            }
        }
    }

    #[inline]
    pub fn slice(&self, high: u64, low: u64) -> Value {
        match self {
            Value::Concrete(a, t) => {
                let mask = if (high - low) < 63 {
                    (1 << (high - low + 1)) - 1
                } else {
                    -1i64 as u64
                };
                Value::Concrete((*a >> low) & mask, *t)
            }
            Value::Symbolic(a, t) => {
                let width = a.get_width() as u64;
                let h = if high < width { high } else { width - 1 };
                let l = if low < width { low } else { width - 1 };
                Value::Symbolic(a.slice(h as u32, l as u32), *t)
            }
        }
    }

    #[inline]
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Concrete(a, _t) => Some(*a),
            Value::Symbolic(a, _t) => a.as_u64(),
        }
    }

    /// tries to convert to Concrete
    #[inline]
    pub fn try_con(&self) -> Self {
        match self {
            Value::Concrete(_a, _t) => self.to_owned(),
            Value::Symbolic(a, t) => {
                if let Some(v) = a.as_u64().filter(|_| a.get_width() <= 64) {
                    Value::Concrete(v, *t)
                } else {
                    self.to_owned()
                }
            }
        }
    }

    #[inline]
    pub fn as_bv(&self) -> Option<BitVec> {
        match self {
            Value::Concrete(_a, _t) => None,
            Value::Symbolic(a, _t) => Some(a.to_owned()),
        }
    }

    #[inline]
    pub fn get_taint(&self) -> u64 {
        match self {
            Value::Concrete(_a, t) => *t,
            Value::Symbolic(_a, t) => *t,
        }
    }

    #[inline]
    pub fn with_taint(&self, taint: u64) -> Value {
        match self {
            Value::Concrete(a, t) => Value::Concrete(*a, *t | taint),
            Value::Symbolic(a, t) => Value::Symbolic(a.to_owned(), *t | taint),
        }
    }

    pub fn depends(&self, rhs: &Value) -> bool {
        match rhs {
            Value::Concrete(_a, t1) => self.get_taint() & *t1 != 0,
            Value::Symbolic(abv, t1) => match self {
                Value::Concrete(_b, t2) => *t1 & *t2 != 0,
                Value::Symbolic(bbv, t2) => {
                    let mut tainted = false;
                    if let Some(sym) = abv.get_symbol() {
                        tainted = format!("{:?}", bbv).contains(sym);
                    }
                    tainted || (*t1 & *t2 != 0)
                }
            },
        }
    }

    #[inline]
    pub fn is_concrete(&self) -> bool {
        matches!(self, Value::Concrete(_, _))
    }

    #[inline]
    pub fn is_symbolic(&self) -> bool {
        matches!(self, Value::Symbolic(_, _))
    }

    #[inline]
    pub fn add(&self, rhs: &Value) -> Value {
        if let Self::Concrete(0, taint) = rhs {
            return self.with_taint(*taint);
        }
        if let Self::Concrete(0, taint) = self {
            return rhs.with_taint(*taint);
        }
        self.binary(rhs, BitVec::uext, u64::wrapping_add, BitVec::add)
    }

    #[inline]
    pub fn sub(&self, rhs: &Value) -> Value {
        if let Self::Concrete(0, taint) = rhs {
            return self.with_taint(*taint);
        }
        self.binary(rhs, BitVec::uext, u64::wrapping_sub, BitVec::sub)
    }

    #[inline]
    pub fn mul(&self, rhs: &Value) -> Value {
        if let Self::Concrete(1, taint) = rhs {
            return self.with_taint(*taint);
        }
        if let Self::Concrete(1, taint) = self {
            return rhs.with_taint(*taint);
        }
        self.binary(rhs, BitVec::uext, u64::wrapping_mul, BitVec::mul)
    }

    #[inline]
    pub fn div(&self, rhs: &Value) -> Value {
        if let Self::Concrete(1, taint) = rhs {
            return self.with_taint(*taint);
        }
        self.binary(
            rhs,
            BitVec::uext,
            |a, b| a.checked_div(b).unwrap_or(u64::MAX),
            BitVec::udiv,
        )
    }

    #[inline]
    pub fn rem(&self, rhs: &Value) -> Value {
        self.binary(
            rhs,
            BitVec::uext,
            |a, b| a.checked_rem(b).unwrap_or(a),
            BitVec::urem,
        )
    }

    #[inline]
    pub fn and(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, |a, b| a & b, BitVec::and)
    }

    #[inline]
    pub fn or(&self, rhs: &Value) -> Value {
        if let Self::Concrete(0, taint) = rhs {
            return self.with_taint(*taint);
        }
        if let Self::Concrete(0, taint) = self {
            return rhs.with_taint(*taint);
        }
        self.binary(rhs, BitVec::uext, |a, b| a | b, BitVec::or)
    }

    #[inline]
    pub fn xor(&self, rhs: &Value) -> Value {
        if let Self::Concrete(0, taint) = rhs {
            return self.with_taint(*taint);
        }
        if let Self::Concrete(0, taint) = self {
            return rhs.with_taint(*taint);
        }
        self.binary(rhs, BitVec::uext, |a, b| a ^ b, BitVec::xor)
    }

    #[inline]
    pub fn size(&self) -> u32 {
        match self {
            Value::Concrete(_a, _t) => 64,
            Value::Symbolic(a, _t) => a.get_width(),
        }
    }
}

/// convenience method for making an untainted `Value::Concrete`
#[inline]
pub fn vc(v: u64) -> Value {
    Value::Concrete(v, 0)
}

/// convert strings into vecs of values
#[inline]
pub fn byte_values<T: AsRef<str>>(string: T) -> Vec<Value> {
    string.as_ref().chars().map(|c| vc(c as u64)).collect()
}

#[test]
fn shift_counts_preserve_high_bits_across_operand_widths() {
    use crate::solver::Solver;
    for width in [1, 7, 8, 32, 64] {
        let mut s = Solver::default();
        let x = s.bv("input", width);
        let count = s.bv("count", 64);
        let a = (1u64 << (width - 1)) | 1;
        s.assert_bv(&x._eq(&s.bvv(a, width)));
        let v = Value::Symbolic(x, 1);
        for n in [0, 1, width as u64, 64, 65, 256, u64::MAX] {
            s.push();
            s.assert_bv(&count._eq(&s.bvv(n, 64)));
            for b in [Value::Concrete(n, 2), Value::Symbolic(count.clone(), 2)] {
                let left = v.clone() << b.clone();
                assert_eq!(left.get_taint(), 3);
                let mask = rot_mask(width);
                let expected = if n >= 64 { 0 } else { (a << n) & mask };
                assert_eq!(s.eval_to_u64(&left), Some(expected));
                assert_eq!(
                    s.eval_to_u64(&(v.clone() >> b.clone())),
                    (vc(a) >> vc(n)).as_u64()
                );
                assert_eq!(
                    s.eval_to_u64(&v.clone().asr(b.clone(), width)),
                    vc(a).asr(vc(n), width).as_u64()
                );
                assert_eq!(
                    s.eval_to_u64(&v.clone().ror(b.clone(), width)),
                    vc(a).ror(vc(n), width).as_u64()
                );
                assert_eq!(
                    s.eval_to_u64(&v.clone().rol(b, width)),
                    vc(a).rol(vc(n), width).as_u64()
                );
            }
            s.pop();
        }
    }
}
