use crate::{Arena, Lit};

impl Arena {
    pub fn and(&mut self, a: Lit, b: Lit) -> Lit {
        if a == -1 || b == -1 || a == -b {
            -1
        } else if a == 1 || a == b {
            b
        } else if b == 1 {
            a
        } else {
            self.intern_pair(false, a.min(b), a.max(b))
        }
    }

    pub fn or(&mut self, a: Lit, b: Lit) -> Lit {
        -self.and(-a, -b)
    }

    pub fn xor(&mut self, a: Lit, b: Lit) -> Lit {
        if a == b {
            -1
        } else if a == -b {
            1
        } else if a.abs() == 1 {
            -a * b
        } else if b.abs() == 1 {
            -b * a
        } else {
            let (x, y) = (a.abs(), b.abs());
            let id = self.intern_pair(true, x.min(y), x.max(y));
            if (a < 0) != (b < 0) {
                -id
            } else {
                id
            }
        }
    }

    pub fn equal(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        assert!(a.len() == b.len());
        let mut same = 1;
        for i in 0..a.len() {
            let different = self.xor(a[i], b[i]);
            same = self.and(same, -different);
        }
        same
    }

    pub fn select(&mut self, cond: Lit, yes: Lit, no: Lit) -> Lit {
        if yes == no || cond == 1 {
            return yes;
        }
        if cond == -1 {
            return no;
        }
        let a = self.and(cond, yes);
        let b = self.and(-cond, no);
        self.or(a, b)
    }

    pub fn sum_into(&mut self, a: &[Lit], b: &[Lit], subtract: bool, result: &mut [Lit]) -> Lit {
        assert!(a.len() == b.len() && result.len() == a.len());
        let mut carry = if subtract { 1 } else { -1 };
        for i in 0..a.len() {
            let x = a[i];
            let y = b[i];
            let y = if subtract { -y } else { y };
            let pair = self.xor(x, y);
            result[i] = self.xor(pair, carry);
            let generated = self.and(x, y);
            let propagated = self.and(pair, carry);
            carry = self.or(generated, propagated);
        }
        carry
    }
}
