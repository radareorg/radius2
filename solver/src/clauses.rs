use super::{Lit, Search};

impl Search {
    pub(super) fn encode_and(&mut self, z: Lit, a: Lit, b: Lit) {
        self.add(-z, a, -1);
        self.add(-z, b, -1);
        self.add(z, -a, -b);
    }

    pub(super) fn encode_xor(&mut self, z: Lit, a: Lit, b: Lit) {
        self.add(-z, a, b);
        self.add(-z, -a, -b);
        self.add(z, -a, b);
        self.add(z, a, -b);
    }
}
