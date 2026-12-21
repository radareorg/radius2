use crate::{BitVec, Error, Outcome, Solver, Stop};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Completion {
    Complete,
    Limit,
    Unknown(Stop),
}

#[derive(Debug)]
pub struct Enumeration<T = u64> {
    pub values: Vec<T>,
    pub completion: Completion,
}

impl Solver {
    /// Enumerate distinct scalar values without adding persistent constraints.
    /// One final check distinguishes an exact fit from a truncated result.
    pub fn enumerate(&self, term: &BitVec, limit: usize) -> Result<Enumeration, Error> {
        if !Rc::ptr_eq(&self.arena, &term.arena) {
            return Err(Error::ForeignTerm);
        }
        if term.width() > 64 {
            return Err(Error::ScalarTooWide);
        }
        self.enumerate_with(term, limit, |m| m.u64(term))
    }

    /// Big-endian distinct assignments of any width, including leading zero bytes.
    pub fn enumerate_bytes(
        &self,
        term: &BitVec,
        limit: usize,
    ) -> Result<Enumeration<Vec<u8>>, Error> {
        if !Rc::ptr_eq(&self.arena, &term.arena) {
            return Err(Error::ForeignTerm);
        }
        self.enumerate_with(term, limit, |m| m.bytes_be(term))
    }

    fn enumerate_with<T>(
        &self,
        term: &BitVec,
        limit: usize,
        decode: impl Fn(&crate::Model) -> Option<T>,
    ) -> Result<Enumeration<T>, Error> {
        let mut blocked = Vec::new();
        let mut values = Vec::new();
        let completion = loop {
            match self.run(blocked.iter().copied()) {
                Outcome::Unsat => break Completion::Complete,
                Outcome::Unknown(reason) => break Completion::Unknown(reason),
                Outcome::Sat(_) if values.len() == limit => break Completion::Limit,
                Outcome::Sat(model) => {
                    values.push(decode(&model).ok_or(Error::ForeignTerm)?);
                    // Build the blocker directly from the assigned literals.
                    // Reading the model above already completed this term.
                    let mut arena = self.arena.borrow_mut();
                    let same = term.bits.iter().fold(1, |eq, &lit| {
                        arena.and(eq, if model.bit(lit) { lit } else { -lit })
                    });
                    blocked.push(-same);
                }
            }
        };
        Ok(Enumeration { values, completion })
    }

    /// Return a witness attaining the smallest unsigned value of this term.
    pub fn unsigned_min(&self, term: &BitVec) -> Result<Outcome, Error> {
        self.extreme(term, false)
    }

    /// Return a witness attaining the largest unsigned value of this term.
    pub fn unsigned_max(&self, term: &BitVec) -> Result<Outcome, Error> {
        self.extreme(term, true)
    }

    fn extreme(&self, term: &BitVec, maximum: bool) -> Result<Outcome, Error> {
        if !Rc::ptr_eq(&self.arena, &term.arena) {
            return Err(Error::ForeignTerm);
        }
        let mut roots = Vec::with_capacity(term.width());
        let mut witness = match self.check() {
            Outcome::Sat(m) => m,
            other => return Ok(other),
        };
        // Optimize from the most significant bit. A matching witness
        // already proves the preferred bit is possible under this prefix.
        for &bit in term.bits.iter().rev() {
            let preferred = if maximum { bit } else { -bit };
            roots.push(preferred);
            if witness.bit(bit) == maximum {
                continue;
            }
            match self.run(roots.iter().copied()) {
                Outcome::Sat(m) => witness = m,
                Outcome::Unsat => {
                    roots.pop();
                    roots.push(-preferred);
                }
                other => return Ok(other),
            }
        }
        Ok(Outcome::Sat(witness))
    }
}
