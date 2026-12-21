//! Unsigned fixed-width concrete words independent of any solver context.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct WideValue {
    width: u32,
    bytes: Box<[u8]>,
}

impl WideValue {
    /// Zero extend to width. Reject nonzero excess bits instead of truncating.
    pub fn from_be_bytes(width: u32, bytes: &[u8]) -> Option<Self> {
        if width == 0 {
            return None;
        }
        let len = width.div_ceil(8) as usize;
        let (excess, digits) = bytes.split_at(bytes.len().saturating_sub(len));
        if excess.iter().any(|&b| b != 0) {
            return None;
        }
        let mut data = vec![0; len].into_boxed_slice();
        data[len - digits.len()..].copy_from_slice(digits);
        if data[0] > Self::top_mask(width) {
            return None;
        }
        Some(Self { width, bytes: data })
    }

    fn top_mask(width: u32) -> u8 {
        u8::MAX >> (width.wrapping_neg() & 7)
    }

    /// Parse an unsigned decimal numeral, checking overflow at the declared width.
    pub fn from_decimal(width: u32, digits: &str) -> Option<Self> {
        if digits.is_empty() {
            return None;
        }
        let mut value = Self::from_be_bytes(width, &[])?;
        for digit in digits.bytes() {
            if !digit.is_ascii_digit() {
                return None;
            }
            let mut carry = u16::from(digit - b'0');
            for byte in value.bytes.iter_mut().rev() {
                let v = 10 * u16::from(*byte) + carry;
                *byte = v as u8;
                carry = v >> 8;
            }
            if carry != 0 || value.bytes[0] > Self::top_mask(width) {
                return None;
            }
        }
        Some(value)
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn as_be_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn hex(&self) -> String {
        let hex = crate::r2_api::hex_encode(&self.bytes);
        hex[hex.len() - self.width.div_ceil(4) as usize..].to_owned()
    }

    pub fn bit(&self, index: u32) -> Option<bool> {
        if index >= self.width {
            return None;
        }
        Some(self.bytes[self.bytes.len() - 1 - (index / 8) as usize] & (1 << (index % 8)) != 0)
    }

    /// Addition and subtraction wrap at the declared width, including partial bytes.
    fn sum(&self, rhs: &Self, subtract: bool) -> Option<Self> {
        if self.width != rhs.width {
            return None;
        }
        let mut result = self.clone();
        let mut carry = u16::from(subtract);
        for (a, &b) in result.bytes.iter_mut().zip(rhs.bytes.iter()).rev() {
            let v = u16::from(*a) + u16::from(if subtract { !b } else { b }) + carry;
            *a = v as u8;
            carry = v >> 8;
        }
        result.bytes[0] &= Self::top_mask(self.width);
        Some(result)
    }

    pub fn wrapping_add(&self, rhs: &Self) -> Option<Self> {
        self.sum(rhs, false)
    }
    pub fn wrapping_sub(&self, rhs: &Self) -> Option<Self> {
        self.sum(rhs, true)
    }
}

#[test]
fn non_byte_and_wide_concrete_words() {
    for w in [1, 7, 8, 65, 128, 256, 512] {
        let zero = WideValue::from_be_bytes(w, &[]).unwrap();
        let one = WideValue::from_decimal(w, "1").unwrap();
        let max = zero.wrapping_sub(&one).unwrap();
        assert_eq!(max.bit(w - 1), Some(true));
        assert_eq!(max.bit(w), None);
        assert_eq!(max.wrapping_add(&one), Some(zero));
        assert_eq!(max.hex().len(), w.div_ceil(4) as usize);
    }
    assert_eq!(
        WideValue::from_decimal(128, &u128::MAX.to_string())
            .unwrap()
            .hex(),
        "f".repeat(32)
    );
    assert!(WideValue::from_decimal(127, &u128::MAX.to_string()).is_none());
    assert!(WideValue::from_be_bytes(9, &[2, 0]).is_none());
}
