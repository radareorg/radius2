#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod query;
pub use query::{Completion, Enumeration};
mod sat;
mod word;

use sat::{index, Clause, Lit};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidWidth,
    ScalarTooWide,
    WidthMismatch,
    ForeignTerm,
    ExpectedPredicate,
    InvalidSlice,
    EmptyStack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Timeout,
    DecisionLimit,
}

#[derive(Debug)]
pub enum Outcome {
    Sat(Model),
    Unsat,
    Unknown(Stop),
}

struct Budget {
    start: Instant,
    timeout: Option<Duration>,
    remaining: Option<usize>,
}

impl Budget {
    fn check_time(&self) -> Result<(), Stop> {
        if self.timeout.is_some_and(|t| self.start.elapsed() >= t) {
            return Err(Stop::Timeout);
        }
        Ok(())
    }

    fn decide(&mut self) -> Result<(), Stop> {
        if let Some(n) = &mut self.remaining {
            *n = n.checked_sub(1).ok_or(Stop::DecisionLimit)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Gate {
    Input,
    And(Lit, Lit),
    Xor(Lit, Lit),
}

struct Arena {
    nodes: Vec<Gate>,
    cache: HashMap<Gate, Lit>,
    names: HashMap<String, Rc<[Lit]>>,
}

impl Arena {
    fn push(&mut self, gate: Gate) -> Lit {
        let id = Lit::try_from(self.nodes.len()).expect("gate arena exhausted");
        self.nodes.push(gate);
        id
    }

    fn intern(&mut self, gate: Gate) -> Lit {
        if let Some(&id) = self.cache.get(&gate) {
            return id;
        }
        let id = self.push(gate);
        self.cache.insert(gate, id);
        id
    }

    fn and(&mut self, a: Lit, b: Lit) -> Lit {
        if a == -1 || b == -1 || a == -b {
            -1
        } else if a == 1 || a == b {
            b
        } else if b == 1 {
            a
        } else {
            self.intern(Gate::And(a.min(b), a.max(b)))
        }
    }

    fn or(&mut self, a: Lit, b: Lit) -> Lit {
        -self.and(-a, -b)
    }

    fn xor(&mut self, a: Lit, b: Lit) -> Lit {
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
            a.signum() * b.signum() * self.intern(Gate::Xor(x.min(y), x.max(y)))
        }
    }

    fn equal(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
        a.iter().zip(b).fold(1, |same, (&x, &y)| {
            let different = self.xor(x, y);
            self.and(same, -different)
        })
    }

    fn select(&mut self, cond: Lit, yes: Lit, no: Lit) -> Lit {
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

    fn solve(&self, roots: &[Lit], budget: &mut Budget) -> Result<Option<Vec<i8>>, Stop> {
        budget.check_time()?;
        // A gate only references earlier nodes. Later expressions cannot
        // affect this check, even when other branches share the arena.
        let size = roots.iter().map(|&r| index(r)).max().unwrap_or(1) + 1;
        let mut active = vec![false; size];
        active[1] = true;
        let mut pending = roots.to_vec();
        let mut clauses: Vec<Clause> = Vec::new();
        let mut inputs = Vec::new();
        while let Some(lit) = pending.pop() {
            let i = index(lit);
            if std::mem::replace(&mut active[i], true) {
                continue;
            }
            budget.check_time()?;
            let z = i as Lit;
            let (a, b) = match self.nodes[i] {
                Gate::Input => {
                    inputs.push(z);
                    continue;
                }
                Gate::And(a, b) => {
                    clauses.extend([[-z, a, -1], [-z, b, -1], [z, -a, -b]]);
                    (a, b)
                }
                Gate::Xor(a, b) => {
                    clauses.extend([[-z, a, b], [-z, -a, -b], [z, -a, b], [z, a, -b]]);
                    (a, b)
                }
            };
            pending.extend([a, b]);
        }
        // Prefer high bits of recently constructed inputs, independent
        // of assertion order.
        inputs.sort_unstable_by(|a, b| b.cmp(a));
        sat::solve(size, clauses, &inputs, roots, budget)
    }
}

type Context = Rc<RefCell<Arena>>;

/// A fixed-width word stored least-significant bit first.
#[derive(Clone)]
pub struct BitVec {
    arena: Context,
    bits: Rc<[Lit]>,
}

impl BitVec {
    pub fn width(&self) -> usize {
        self.bits.len()
    }

    fn term(&self, bits: impl Into<Rc<[Lit]>>) -> Self {
        Self {
            arena: self.arena.clone(),
            bits: bits.into(),
        }
    }

    fn compatible(&self, other: &Self) -> Result<(), Error> {
        if !Rc::ptr_eq(&self.arena, &other.arena) {
            Err(Error::ForeignTerm)
        } else if self.width() != other.width() {
            Err(Error::WidthMismatch)
        } else {
            Ok(())
        }
    }

    fn binary(&self, rhs: &Self, op: fn(&mut Arena, Lit, Lit) -> Lit) -> Result<Self, Error> {
        self.compatible(rhs)?;
        let mut arena = self.arena.borrow_mut();
        let bits: Vec<_> = self
            .bits
            .iter()
            .zip(rhs.bits.iter())
            .map(|(&a, &b)| op(&mut arena, a, b))
            .collect();
        Ok(self.term(bits))
    }

    pub fn not(&self) -> Self {
        self.term(self.bits.iter().map(|b| -b).collect::<Vec<_>>())
    }

    pub fn and(&self, rhs: &Self) -> Result<Self, Error> {
        self.binary(rhs, Arena::and)
    }

    pub fn or(&self, rhs: &Self) -> Result<Self, Error> {
        self.binary(rhs, Arena::or)
    }

    pub fn xor(&self, rhs: &Self) -> Result<Self, Error> {
        self.binary(rhs, Arena::xor)
    }

    pub fn eq(&self, rhs: &Self) -> Result<Self, Error> {
        self.compatible(rhs)?;
        let same = self.arena.borrow_mut().equal(&self.bits, &rhs.bits);
        Ok(self.term([same]))
    }

    pub fn ite(&self, yes: &Self, no: &Self) -> Result<Self, Error> {
        yes.compatible(no)?;
        let cond = self.predicate(&yes.arena)?;
        let mut arena = self.arena.borrow_mut();
        let bits: Vec<_> = yes
            .bits
            .iter()
            .zip(no.bits.iter())
            .map(|(&a, &b)| arena.select(cond, a, b))
            .collect();
        Ok(self.term(bits))
    }

    fn predicate(&self, arena: &Context) -> Result<Lit, Error> {
        if !Rc::ptr_eq(&self.arena, arena) {
            Err(Error::ForeignTerm)
        } else if self.width() != 1 {
            Err(Error::ExpectedPredicate)
        } else {
            Ok(self.bits[0])
        }
    }
}

/// A satisfying assignment for the terms present at check time.
pub struct Model {
    arena: Context,
    nodes: usize,
    values: RefCell<Vec<i8>>,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model").field("nodes", &self.nodes).finish()
    }
}

impl Model {
    // Propagation assigned every reachable gate. Complete only requested
    // unasserted dependencies, using zero for free inputs. An explicit stack
    // keeps evaluation safe even for deeply nested expressions.
    fn bit(&self, lit: Lit) -> bool {
        let mut values = self.values.borrow_mut();
        let id = index(lit);
        if id >= values.len() {
            values.resize(id + 1, 0);
        }
        if values[id] == 0 {
            let arena = self.arena.borrow();
            let mut pending = vec![id];
            while let Some(&i) = pending.last() {
                let gate = arena.nodes[i];
                let bit = match gate {
                    Gate::Input => false,
                    Gate::And(a, b) | Gate::Xor(a, b) => {
                        if values[index(a)] == 0 {
                            pending.push(index(a));
                            continue;
                        }
                        if values[index(b)] == 0 {
                            pending.push(index(b));
                            continue;
                        }
                        let x = values[index(a)] == a.signum() as i8;
                        let y = values[index(b)] == b.signum() as i8;
                        if matches!(gate, Gate::And(..)) {
                            x && y
                        } else {
                            x ^ y
                        }
                    }
                };
                values[i] = if bit { 1 } else { -1 };
                pending.pop();
            }
        }
        values[id] == lit.signum() as i8
    }

    fn accepts(&self, term: &BitVec) -> bool {
        Rc::ptr_eq(&self.arena, &term.arena) && term.bits.iter().all(|&b| index(b) < self.nodes)
    }

    /// Returns None for a foreign term or a node created after the check.
    pub fn bits_le(&self, term: &BitVec) -> Option<Vec<bool>> {
        self.accepts(term)
            .then(|| term.bits.iter().map(|&b| self.bit(b)).collect())
    }

    pub fn u64(&self, term: &BitVec) -> Option<u64> {
        (term.width() <= 64 && self.accepts(term)).then(|| {
            term.bits
                .iter()
                .rev()
                .fold(0, |v, &b| (v << 1) | u64::from(self.bit(b)))
        })
    }
}

#[derive(Clone)]
pub struct Solver {
    arena: Context,
    assertions: Vec<Lit>,
    scopes: Vec<usize>,
    pub timeout: Option<Duration>,
    pub decision_limit: Option<usize>,
}

impl Default for Solver {
    fn default() -> Self {
        Self::new()
    }
}

impl Solver {
    pub fn new() -> Self {
        Self {
            arena: Rc::new(RefCell::new(Arena {
                nodes: vec![Gate::Input; 2],
                cache: HashMap::new(),
                names: HashMap::new(),
            })),
            assertions: vec![],
            scopes: vec![],
            timeout: None,
            decision_limit: Some(100_000),
        }
    }

    pub fn variable(&self, name: &str, width: usize) -> Result<BitVec, Error> {
        if width == 0 || width > Lit::MAX as usize {
            return Err(Error::InvalidWidth);
        }
        let mut arena = self.arena.borrow_mut();
        let bits = if let Some(bits) = arena.names.get(name) {
            if bits.len() != width {
                return Err(Error::WidthMismatch);
            }
            bits.clone()
        } else {
            let bits: Rc<[Lit]> = (0..width).map(|_| arena.push(Gate::Input)).collect();
            arena.names.insert(name.to_owned(), bits.clone());
            bits
        };
        Ok(BitVec {
            arena: self.arena.clone(),
            bits,
        })
    }

    /// Truncate to the requested width or zero-extend beyond 64 bits.
    pub fn constant(&self, value: u64, width: usize) -> Result<BitVec, Error> {
        if width == 0 || width > Lit::MAX as usize {
            return Err(Error::InvalidWidth);
        }
        let bits = (0..width)
            .map(|i| {
                if i < 64 && value & (1 << i) != 0 {
                    1
                } else {
                    -1
                }
            })
            .collect();
        Ok(BitVec {
            arena: self.arena.clone(),
            bits,
        })
    }

    pub fn assert(&mut self, condition: &BitVec) -> Result<(), Error> {
        self.assertions.push(condition.predicate(&self.arena)?);
        Ok(())
    }

    pub fn push(&mut self) {
        self.scopes.push(self.assertions.len());
    }

    pub fn pop(&mut self) -> Result<(), Error> {
        self.assertions
            .truncate(self.scopes.pop().ok_or(Error::EmptyStack)?);
        Ok(())
    }

    pub fn check(&self) -> Outcome {
        self.run(&self.assertions)
    }

    pub fn check_assuming(&self, assumptions: &[BitVec]) -> Result<Outcome, Error> {
        let mut roots = self.assertions.clone();
        for condition in assumptions {
            roots.push(condition.predicate(&self.arena)?);
        }
        Ok(self.run(&roots))
    }

    fn run(&self, roots: &[Lit]) -> Outcome {
        let mut budget = Budget {
            start: Instant::now(),
            timeout: self.timeout,
            remaining: self.decision_limit,
        };
        match self.arena.borrow().solve(roots, &mut budget) {
            Ok(Some(values)) => Outcome::Sat(Model {
                arena: self.arena.clone(),
                nodes: self.arena.borrow().nodes.len(),
                values: RefCell::new(values),
            }),
            Ok(None) => Outcome::Unsat,
            Err(reason) => Outcome::Unknown(reason),
        }
    }
}
