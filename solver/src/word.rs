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
        Some(
            self.bits_le(term)?
                .chunks(8)
                .rev()
                .map(|bits| bits.iter().rev().fold(0, |v, &b| (v << 1) | u8::from(b)))
                .collect(),
        )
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
        let mut lt = -1;
        for (i, (&a, &b)) in self.bits.iter().zip(rhs.bits.iter()).enumerate() {
            // Invert the sign-bit ordering for two's complement words.
            let (a, b) = if signed && i + 1 == self.width() {
                (-a, -b)
            } else {
                (a, b)
            };
            let different = arena.xor(a, b);
            lt = arena.select(different, b, lt);
        }
        Ok(self.term([lt]))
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
