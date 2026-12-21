//! Fixed-width operations lowered to Boolean gates, low bit first.
use crate::{Arena, BitVec, Error, Lit, Model, Solver};

fn checked_width(width: usize) -> Result<usize, Error> {
    if (1..=Lit::MAX as usize).contains(&width) {
        Ok(width)
    } else {
        Err(Error::InvalidWidth)
    }
}

impl Solver {
    pub fn constant_bits_le(&self, bits: &[bool]) -> Result<BitVec, Error> {
        checked_width(bits.len())?;
        Ok(BitVec {
            arena: self.arena.clone(),
            bits: bits.iter().map(|&b| if b { 1 } else { -1 }).collect(),
        })
    }
}

impl Model {
    /// Big-endian bytes, zero padded in the most significant partial byte.
    pub fn bytes_be(&self, term: &BitVec) -> Option<Vec<u8>> {
        self.accepts(term).then(|| {
            term.bits
                .chunks(8)
                .rev()
                .map(|bits| {
                    bits.iter()
                        .rev()
                        .fold(0, |v, &b| (v << 1) | u8::from(self.bit(b)))
                })
                .collect()
        })
    }
}

impl Arena {
    // A + B, or A + !B + 1 for subtraction. In the latter case the
    // inverted final carry is an unsigned borrow.
    fn sum(&mut self, a: &[Lit], b: &[Lit], subtract: bool) -> (Vec<Lit>, Lit) {
        debug_assert_eq!(a.len(), b.len());
        let mut carry = if subtract { 1 } else { -1 };
        let mut result = Vec::with_capacity(a.len());
        for (&x, &y) in a.iter().zip(b) {
            let y = if subtract { -y } else { y };
            let pair = self.xor(x, y);
            result.push(self.xor(pair, carry));
            let generated = self.and(x, y);
            let propagated = self.and(pair, carry);
            carry = self.or(generated, propagated);
        }
        (result, carry)
    }
}

impl BitVec {
    /// Concatenate with self as the high word.
    pub fn concat(&self, low: &Self) -> Result<Self, Error> {
        if !std::rc::Rc::ptr_eq(&self.arena, &low.arena) {
            return Err(Error::ForeignTerm);
        }
        checked_width(self.width() + low.width())?;
        let mut bits = low.bits.to_vec();
        bits.extend_from_slice(&self.bits);
        Ok(self.term(bits))
    }

    /// Inclusive bit range with bit 0 at the least significant end.
    pub fn slice(&self, high: usize, low: usize) -> Result<Self, Error> {
        if low > high || high >= self.width() {
            return Err(Error::InvalidSlice);
        }
        Ok(self.term(&self.bits[low..=high]))
    }

    fn extend(&self, extra: usize, fill: Lit) -> Result<Self, Error> {
        let width = checked_width(self.width().checked_add(extra).ok_or(Error::InvalidWidth)?)?;
        let mut bits = self.bits.to_vec();
        bits.resize(width, fill);
        Ok(self.term(bits))
    }

    pub fn uext(&self, extra: usize) -> Result<Self, Error> {
        self.extend(extra, -1)
    }

    pub fn sext(&self, extra: usize) -> Result<Self, Error> {
        self.extend(extra, self.bits[self.width() - 1])
    }

    pub fn add(&self, rhs: &Self) -> Result<Self, Error> {
        self.compatible(rhs)?;
        let (bits, _) = self.arena.borrow_mut().sum(&self.bits, &rhs.bits, false);
        Ok(self.term(bits))
    }

    pub fn sub(&self, rhs: &Self) -> Result<Self, Error> {
        self.compatible(rhs)?;
        let (bits, _) = self.arena.borrow_mut().sum(&self.bits, &rhs.bits, true);
        Ok(self.term(bits))
    }

    pub fn neg(&self) -> Self {
        let (bits, _) = self
            .arena
            .borrow_mut()
            .sum(&vec![-1; self.width()], &self.bits, true);
        self.term(bits)
    }

    pub fn mul(&self, rhs: &Self) -> Result<Self, Error> {
        self.compatible(rhs)?;
        let width = self.width();
        let mut arena = self.arena.borrow_mut();
        let mut product = vec![-1; width];
        for (i, &bit) in rhs.bits.iter().enumerate() {
            if bit == -1 {
                continue;
            }
            let row: Vec<_> = self.bits[..width - i]
                .iter()
                .map(|&x| arena.and(x, bit))
                .collect();
            let (sum, _) = arena.sum(&product[i..], &row, false);
            product[i..].copy_from_slice(&sum);
        }
        Ok(self.term(product))
    }

    fn less(&self, rhs: &Self, signed: bool) -> Result<Self, Error> {
        self.compatible(rhs)?;
        let mut arena = self.arena.borrow_mut();
        // A single orientation shares the same decision gate for x < y and
        // y < x. Both require inequality, so propagation alone excludes ties
        // and opposite strict orders. Literal order only chooses orientation.
        let reverse = self.bits > rhs.bits;
        let (left, right) = if reverse { (rhs, self) } else { (self, rhs) };
        let same = arena.equal(&left.bits, &right.bits);
        let mut lt = -1;
        for (i, (&a, &b)) in left.bits.iter().zip(right.bits.iter()).enumerate() {
            let different = arena.xor(a, b);
            let wins = if signed && i + 1 == self.width() {
                -b
            } else {
                b
            };
            lt = arena.select(different, wins, lt);
        }
        Ok(self.term([arena.and(-same, if reverse { -lt } else { lt })]))
    }

    pub fn ult(&self, rhs: &Self) -> Result<Self, Error> {
        self.less(rhs, false)
    }
    pub fn ulte(&self, rhs: &Self) -> Result<Self, Error> {
        Ok(rhs.ult(self)?.not())
    }
    pub fn ugt(&self, rhs: &Self) -> Result<Self, Error> {
        rhs.ult(self)
    }
    pub fn ugte(&self, rhs: &Self) -> Result<Self, Error> {
        Ok(self.ult(rhs)?.not())
    }
    pub fn slt(&self, rhs: &Self) -> Result<Self, Error> {
        self.less(rhs, true)
    }
    pub fn slte(&self, rhs: &Self) -> Result<Self, Error> {
        Ok(rhs.slt(self)?.not())
    }
    pub fn sgt(&self, rhs: &Self) -> Result<Self, Error> {
        rhs.slt(self)
    }
    pub fn sgte(&self, rhs: &Self) -> Result<Self, Error> {
        Ok(self.slt(rhs)?.not())
    }
}

impl BitVec {
    /// Unsigned quotient and remainder. Division by zero gives all ones
    /// and the original dividend, following SMT-LIB bit-vector semantics.
    pub fn udiv_rem(&self, divisor: &Self) -> Result<(Self, Self), Error> {
        self.compatible(divisor)?;
        let mut arena = self.arena.borrow_mut();
        let mut quotient = vec![-1; self.width()];
        let mut remainder = vec![-1; self.width()];
        // Before the last shift the partial dividend has at most width-1 bits.
        for i in (0..self.width()).rev() {
            remainder.rotate_right(1);
            remainder[0] = self.bits[i];
            let (difference, fits) = arena.sum(&remainder, &divisor.bits, true);
            quotient[i] = fits;
            for (r, d) in remainder.iter_mut().zip(difference) {
                *r = arena.select(fits, d, *r);
            }
        }
        Ok((self.term(quotient), self.term(remainder)))
    }

    /// Signed division truncates toward zero. The remainder has the
    /// dividend's sign and the minimum word divided by -1 wraps.
    pub fn sdiv_rem(&self, divisor: &Self) -> Result<(Self, Self), Error> {
        self.compatible(divisor)?;
        let sign = self.width() - 1;
        let a = self.slice(sign, sign)?;
        let b = divisor.slice(sign, sign)?;
        let lhs = a.ite(&self.neg(), self)?;
        let rhs = b.ite(&divisor.neg(), divisor)?;
        let (q, r) = lhs.udiv_rem(&rhs)?;
        Ok((a.xor(&b)?.ite(&q.neg(), &q)?, a.ite(&r.neg(), &r)?))
    }

    fn shift(&self, amount: &Self, kind: Shift) -> Result<Self, Error> {
        self.compatible(amount)?;
        let width = self.width();
        let mut bits = self.bits.to_vec();
        let mut arena = self.arena.borrow_mut();
        let mut step = 1;
        // A barrel shifter selects one power-of-two displacement per bit.
        let mut shifted = Vec::new();
        for (i, &enabled) in amount.bits.iter().enumerate() {
            if step == 0 {
                // All remaining rotation distances are multiples of width.
                break;
            }
            if step == width && !matches!(kind, Shift::RotateLeft | Shift::RotateRight) {
                // Any remaining set bit saturates the shift. Combine them
                // into a single condition instead of shifting once per bit.
                let large = amount.bits[i..].iter().fold(-1, |acc, &b| arena.or(acc, b));
                let fill = if matches!(kind, Shift::SignedRight) {
                    self.bits[width - 1]
                } else {
                    -1
                };
                for bit in &mut bits {
                    *bit = arena.select(large, fill, *bit);
                }
                break;
            }
            if enabled != -1 {
                shifted.clone_from(&bits);
                match kind {
                    Shift::Left => {
                        shifted.rotate_right(step);
                        shifted[..step].fill(-1);
                    }
                    Shift::Right | Shift::SignedRight => {
                        let fill = if matches!(kind, Shift::SignedRight) {
                            bits[width - 1]
                        } else {
                            -1
                        };
                        shifted.rotate_left(step);
                        shifted[width - step..].fill(fill);
                    }
                    Shift::RotateLeft => shifted.rotate_right(step),
                    Shift::RotateRight => shifted.rotate_left(step),
                }
                for (b, &moved) in bits.iter_mut().zip(&shifted) {
                    *b = arena.select(enabled, moved, *b);
                }
            }
            step = match kind {
                Shift::RotateLeft | Shift::RotateRight => (step * 2) % width,
                _ => (step * 2).min(width),
            };
        }
        Ok(self.term(bits))
    }

    pub fn shl(&self, amount: &Self) -> Result<Self, Error> {
        self.shift(amount, Shift::Left)
    }
    pub fn lshr(&self, amount: &Self) -> Result<Self, Error> {
        self.shift(amount, Shift::Right)
    }
    pub fn ashr(&self, amount: &Self) -> Result<Self, Error> {
        self.shift(amount, Shift::SignedRight)
    }
    pub fn rol(&self, amount: &Self) -> Result<Self, Error> {
        self.shift(amount, Shift::RotateLeft)
    }
    pub fn ror(&self, amount: &Self) -> Result<Self, Error> {
        self.shift(amount, Shift::RotateRight)
    }
}

enum Shift {
    Left,
    Right,
    SignedRight,
    RotateLeft,
    RotateRight,
}
