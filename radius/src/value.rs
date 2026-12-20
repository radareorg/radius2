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

/// value masked to `sz` bits and rotation amount taken mod `sz` like r2's esil_ror
#[inline]
fn rot_args(a: u64, b: u64, sz: u32) -> (u64, u64) {
    (a & rot_mask(sz), b & (sz as u64 - 1))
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
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                if b > 63 {
                    Value::Concrete(0, t1 | t2)
                } else {
                    Value::Concrete(a.wrapping_shl(b as u32), t1 | t2)
                }
            }
            (Value::Symbolic(a, t1), Value::Concrete(b, t2)) => {
                let bv = make_bv(&a, b, log2(a.get_width()));
                Value::Symbolic(a.sll(&bv), t1 | t2)
            }
            (Value::Concrete(a, t1), Value::Symbolic(b, t2)) => {
                let bv = make_bv(&b, a, 64);
                Value::Symbolic(bv.sll(&b.slice(5, 0)), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                Value::Symbolic(a.sll(&b.slice(log2(a.get_width()) - 1, 0)), t1 | t2)
            }
        }
    }
}

impl ops::Shr<Value> for Value {
    type Output = Value;

    #[inline]
    fn shr(self, rhs: Value) -> Value {
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                if b > 63 {
                    Value::Concrete(0, t1 | t2)
                } else {
                    Value::Concrete(a.wrapping_shr(b as u32), t1 | t2)
                }
            }
            (Value::Symbolic(a, t1), Value::Concrete(b, t2)) => {
                let bv = make_bv(&a, b, log2(a.get_width()));
                Value::Symbolic(a.srl(&bv), t1 | t2)
            }
            (Value::Concrete(a, t1), Value::Symbolic(b, t2)) => {
                let bv = make_bv(&b, a, 64);
                Value::Symbolic(bv.srl(&b.slice(5, 0)), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                Value::Symbolic(a.srl(&b.slice(log2(a.get_width()) - 1, 0)), t1 | t2)
            }
        }
    }
}

impl Value {
    #[inline]
    pub fn sdiv(self, rhs: Value) -> Value {
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                // boolector makes /0 always -1 so
                if b != 0 {
                    Value::Concrete(((a as i64).wrapping_div(b as i64)) as u64, t1 | t2)
                } else {
                    Value::Concrete(-1i64 as u64, t1 | t2)
                }
            }
            (Value::Symbolic(a, t1), Value::Concrete(b, t2)) => {
                let bv = make_bv(&a, b, a.get_width());
                Value::Symbolic(a.sdiv(&bv), t1 | t2)
            }
            (Value::Concrete(a, t1), Value::Symbolic(b, t2)) => {
                let bv = make_bv(&b, a, b.get_width());
                Value::Symbolic(bv.sdiv(&b), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                let width_diff = a.get_width() as i32 - b.get_width() as i32;
                match width_diff.cmp(&0) {
                    Ordering::Equal => Value::Symbolic(a.sdiv(&b), t1 | t2),
                    Ordering::Greater => {
                        Value::Symbolic(a.sdiv(&b.sext(width_diff as u32)), t1 | t2)
                    }
                    Ordering::Less => Value::Symbolic(a.sext(-width_diff as u32).sdiv(&b), t1 | t2),
                }
            }
        }
    }

    #[inline]
    pub fn srem(self, rhs: Value) -> Value {
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                if b != 0 {
                    Value::Concrete(((a as i64).wrapping_rem(b as i64)) as u64, t1 | t2)
                } else {
                    Value::Concrete(a, t1 | t2)
                }
            }
            (Value::Symbolic(a, t1), Value::Concrete(b, t2)) => {
                let bv = make_bv(&a, b, a.get_width());
                Value::Symbolic(a.srem(&bv), t1 | t2)
            }
            (Value::Concrete(a, t1), Value::Symbolic(b, t2)) => {
                let bv = make_bv(&b, a, b.get_width());
                Value::Symbolic(bv.srem(&b), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                let width_diff = a.get_width() as i32 - b.get_width() as i32;
                match width_diff.cmp(&0) {
                    Ordering::Equal => Value::Symbolic(a.srem(&b), t1 | t2),
                    Ordering::Greater => {
                        Value::Symbolic(a.srem(&b.sext(width_diff as u32)), t1 | t2)
                    }
                    Ordering::Less => Value::Symbolic(a.sext(-width_diff as u32).srem(&b), t1 | t2),
                }
            }
        }
    }

    #[inline]
    pub fn asr(self, rhs: Value, sz: u32) -> Value {
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                let shift = 64 - sz as i64;
                let sign_ext = ((a as i64) << shift) >> shift;
                Value::Concrete((sign_ext >> b.min(63)) as u64, t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Concrete(b, t2)) => {
                // shifting by more than the size just fills with the sign
                let bv = make_bv(&a, b.min(sz as u64 - 1), log2(sz));
                let res = a.slice(sz - 1, 0).sra(&bv);
                if sz < 64 {
                    Value::Symbolic(res.sext(64 - sz), t1 | t2)
                } else {
                    Value::Symbolic(res, t1 | t2)
                }
            }
            (Value::Concrete(a, t1), Value::Symbolic(b, t2)) => {
                let bv = make_bv(&b, a, sz);
                Value::Symbolic(bv.sra(&b.slice(log2(sz) - 1, 0)), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                Value::Symbolic(a.slice(sz - 1, 0).sra(&b.slice(log2(sz) - 1, 0)), t1 | t2)
            }
        }
    }

    #[inline]
    pub fn ror(self, rhs: Value, sz: u32) -> Value {
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                let (a, b) = rot_args(a, b, sz);
                let val = if b == 0 {
                    a
                } else {
                    (a >> b) | (a << (sz as u64 - b))
                };
                Value::Concrete(val & rot_mask(sz), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Concrete(b, t2)) => {
                let bv = make_bv(&a, b & (sz as u64 - 1), log2(sz));
                Value::Symbolic(a.slice(sz - 1, 0).ror(&bv), t1 | t2)
            }
            (Value::Concrete(a, t1), Value::Symbolic(b, t2)) => {
                let bv = make_bv(&b, a, sz);
                Value::Symbolic(bv.slice(sz - 1, 0).ror(&b.slice(log2(sz) - 1, 0)), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                Value::Symbolic(a.slice(sz - 1, 0).ror(&b.slice(log2(sz) - 1, 0)), t1 | t2)
            }
        }
    }

    #[inline]
    pub fn rol(self, rhs: Value, sz: u32) -> Value {
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                let (a, b) = rot_args(a, b, sz);
                let val = if b == 0 {
                    a
                } else {
                    (a << b) | (a >> (sz as u64 - b))
                };
                Value::Concrete(val & rot_mask(sz), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Concrete(b, t2)) => {
                let bv = make_bv(&a, b & (sz as u64 - 1), log2(sz));
                Value::Symbolic(a.slice(sz - 1, 0).rol(&bv), t1 | t2)
            }
            (Value::Concrete(a, t1), Value::Symbolic(b, t2)) => {
                let bv = make_bv(&b, a, sz);
                Value::Symbolic(bv.slice(sz - 1, 0).rol(&b.slice(log2(sz) - 1, 0)), t1 | t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                Value::Symbolic(a.slice(sz - 1, 0).rol(&b.slice(log2(sz) - 1, 0)), t1 | t2)
            }
        }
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
        match (self, rhs) {
            (Value::Concrete(a, t1), Value::Concrete(b, t2)) => {
                Value::Concrete(((*a as i64) < (*b as i64)) as u64, *t1 | *t2)
            }
            (Value::Symbolic(a, t1), Value::Concrete(b, t2)) => {
                let bv = make_bv(a, *b, a.get_width());
                Value::Symbolic(a.slt(&bv), *t1 | *t2)
            }
            (Value::Concrete(a, t1), Value::Symbolic(b, t2)) => {
                let bv = make_bv(b, *a, b.get_width());
                Value::Symbolic(bv.slt(b), *t1 | *t2)
            }
            (Value::Symbolic(a, t1), Value::Symbolic(b, t2)) => {
                let width_diff = a.get_width() as i32 - b.get_width() as i32;
                match width_diff.cmp(&0) {
                    Ordering::Equal => Value::Symbolic(a.slt(b), *t1 | *t2),
                    Ordering::Greater => {
                        Value::Symbolic(a.slt(&b.sext(width_diff as u32)), *t1 | *t2)
                    }
                    Ordering::Less => {
                        Value::Symbolic(a.uext((-width_diff) as u32).slt(b), *t1 | *t2)
                    }
                }
            }
        }
    }

    #[inline]
    pub fn slte(&self, rhs: &Value) -> Value {
        self.slt(rhs) | self.eq(rhs)
    }

    #[inline]
    pub fn sgt(&self, rhs: &Value) -> Value {
        !self.slt(rhs) & !self.eq(rhs)
    }

    #[inline]
    pub fn sgte(self, rhs: &Value) -> Value {
        !self.slt(rhs)
    }

    #[inline]
    pub fn ult(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, |a, b| u64::from(a < b), BitVec::ult)
    }

    #[inline]
    pub fn ulte(&self, rhs: &Value) -> Value {
        self.ult(rhs) | self.eq(rhs)
    }

    #[inline]
    pub fn ugt(&self, rhs: &Value) -> Value {
        !self.ult(rhs) & !self.eq(rhs)
    }

    #[inline]
    pub fn ugte(&self, rhs: &Value) -> Value {
        !self.ult(rhs)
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
        self.binary(rhs, BitVec::uext, u64::wrapping_add, BitVec::add)
    }

    #[inline]
    pub fn sub(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, u64::wrapping_sub, BitVec::sub)
    }

    #[inline]
    pub fn mul(&self, rhs: &Value) -> Value {
        self.binary(rhs, BitVec::uext, u64::wrapping_mul, BitVec::mul)
    }

    #[inline]
    pub fn div(&self, rhs: &Value) -> Value {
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
        self.binary(rhs, BitVec::uext, |a, b| a | b, BitVec::or)
    }

    #[inline]
    pub fn xor(&self, rhs: &Value) -> Value {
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
