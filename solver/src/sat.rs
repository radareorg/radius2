//! Conflict-driven clause learning with two watched literals per clause.
//! Literal 1 is always true. Binary input clauses use -1 for padding.
use crate::{Budget, Gate, Stop};

pub(crate) type Lit = i32;
type Clause = [Lit; 3];
const NONE: usize = usize::MAX;

pub(crate) fn index(lit: Lit) -> usize {
    lit.unsigned_abs() as usize
}

fn slot(lit: Lit) -> usize {
    2 * index(lit) + usize::from(lit < 0)
}

// Each non-unit clause owns two entries. Moving a watch only relinks
// an existing entry, so propagation never allocates a literal's watch list.
struct Watch {
    clause: usize,
    next: usize,
}

#[derive(Default)]
struct Search {
    values: Vec<i8>,
    levels: Vec<usize>,
    reasons: Vec<usize>,
    trail: Vec<Lit>,
    pending: usize,
    // Trail and input cursor at each decision.
    choices: Vec<(usize, usize)>,
    // Zero-terminated clauses. Reasons and watch lists store start offsets.
    clauses: Vec<Lit>,
    heads: Vec<usize>,
    watches: Vec<Watch>,
    units: Vec<Lit>,
    seen: Vec<bool>,
    learned: Vec<Lit>,
}

impl Search {
    fn grow(&mut self, size: usize) {
        if self.values.len() >= size {
            return;
        }
        self.values.resize(size, 0);
        self.values[1] = 1;
        self.levels.resize(size, 0);
        self.reasons.resize(size, NONE);
        self.seen.resize(size, false);
        self.heads.resize(2 * size, NONE);
    }

    fn attach(&mut self, start: usize) {
        let a = self.clauses[start];
        let b = self.clauses[start + 1];
        if b == 0 {
            self.units.push(a);
        } else {
            for lit in [a, b] {
                let head = &mut self.heads[slot(lit)];
                self.watches.push(Watch {
                    clause: start,
                    next: *head,
                });
                *head = self.watches.len() - 1;
            }
        }
    }

    fn add(&mut self, [a, b, c]: Clause) {
        let start = self.clauses.len();
        self.clauses.extend([a, b]);
        if c != -1 {
            self.clauses.push(c);
        }
        self.clauses.push(0);
        self.attach(start);
    }

    fn assign(&mut self, lit: Lit, reason: usize) -> bool {
        let i = index(lit);
        let sign = lit.signum() as i8;
        if self.values[i] == 0 {
            self.values[i] = sign;
            self.levels[i] = self.choices.len();
            self.reasons[i] = reason;
            self.trail.push(lit);
        }
        self.values[i] == sign
    }

    fn undo(&mut self, checkpoint: usize) {
        for lit in self.trail.drain(checkpoint..) {
            self.values[index(lit)] = 0;
        }
        self.pending = checkpoint;
    }

    fn propagate(&mut self, budget: &Budget) -> Result<Option<usize>, Stop> {
        while self.pending < self.trail.len() {
            budget.check_time()?;
            let false_lit = -self.trail[self.pending];
            let watched = slot(false_lit);
            self.pending += 1;
            let mut previous = NONE;
            let mut i = self.heads[watched];
            while i != NONE {
                let Watch {
                    clause: start,
                    next,
                } = self.watches[i];
                if self.clauses[start] == false_lit {
                    self.clauses.swap(start, start + 1);
                }
                let other = self.clauses[start];
                if self.values[index(other)] != other.signum() as i8 {
                    let mut k = start + 2;
                    while self.clauses[k] != 0 {
                        let lit = self.clauses[k];
                        if self.values[index(lit)] != -lit.signum() as i8 {
                            break;
                        }
                        k += 1;
                    }
                    if self.clauses[k] != 0 {
                        if previous == NONE {
                            self.heads[watched] = next;
                        } else {
                            self.watches[previous].next = next;
                        }
                        let head = &mut self.heads[slot(self.clauses[k])];
                        self.watches[i].next = *head;
                        *head = i;
                        i = next;
                        self.clauses.swap(start + 1, k);
                        continue;
                    }
                    if !self.assign(other, start) {
                        return Ok(Some(start));
                    }
                }
                previous = i;
                i = next;
            }
        }
        Ok(None)
    }

    // Resolve the most recent implied literals until exactly one current
    // level literal remains (first UIP). Keep even level-zero antecedents:
    // assertions and temporary assumptions may disappear on the next check.
    fn analyze(&mut self, mut reason: usize) -> usize {
        self.learned.clear();
        self.learned.push(0);
        let mut open = 0;
        let mut cursor = self.trail.len();
        let mut pivot = 0;
        let mut target = 0;
        loop {
            for &lit in self.clauses[reason..].iter().take_while(|&&l| l != 0) {
                let i = index(lit);
                if i == pivot || self.seen[i] {
                    continue;
                }
                self.seen[i] = true;
                if self.levels[i] == self.choices.len() {
                    open += 1;
                } else {
                    self.learned.push(lit);
                    // Watch the highest remaining level after the UIP.
                    if self.levels[i] > target {
                        target = self.levels[i];
                        let last = self.learned.len() - 1;
                        self.learned.swap(1, last);
                    }
                }
            }
            loop {
                cursor -= 1;
                pivot = index(self.trail[cursor]);
                if self.seen[pivot] {
                    break;
                }
            }
            self.seen[pivot] = false;
            open -= 1;
            if open == 0 {
                self.learned[0] = -self.trail[cursor];
                break;
            }
            reason = self.reasons[pivot];
            debug_assert_ne!(reason, NONE);
        }
        for &lit in &self.learned[1..] {
            self.seen[index(lit)] = false;
        }
        target
    }

    fn check(
        &mut self,
        inputs: &[Lit],
        roots: impl Iterator<Item = Lit> + Clone,
        budget: &mut Budget,
    ) -> Result<bool, Stop> {
        self.undo(0);
        self.choices.clear();
        for i in 0..self.units.len() {
            if !self.assign(self.units[i], NONE) {
                return Ok(false);
            }
        }
        for root in roots {
            if !self.assign(root, NONE) {
                return Ok(false);
            }
        }
        let mut next = 0;
        loop {
            if let Some(conflict) = self.propagate(budget)? {
                if self.choices.is_empty() {
                    return Ok(false);
                }
                let target = self.analyze(conflict);
                let (checkpoint, input) = self.choices[target];
                self.choices.truncate(target);
                self.undo(checkpoint);
                next = input;
                let start = self.clauses.len();
                self.clauses.extend_from_slice(&self.learned);
                self.clauses.push(0);
                self.attach(start);
                let assigned = self.assign(self.learned[0], start);
                debug_assert!(assigned);
                continue;
            }
            while next < inputs.len() && self.values[index(inputs[next])] != 0 {
                next += 1;
            }
            if next == inputs.len() {
                return Ok(true);
            }
            budget.decide()?;
            self.choices.push((self.trail.len(), next));
            self.assign(-inputs[next], NONE);
            next += 1;
        }
    }
}

/// Gate definitions and learned clauses are valid throughout an arena's
/// lifetime. Only the reachable inputs of the current query require choices.
#[derive(Default)]
pub(crate) struct Engine {
    search: Search,
    // Map sparse arena IDs to dense SAT variables only when used.
    local: Vec<Lit>,
    active: Vec<bool>,
    reachable: Vec<Lit>,
    // Each root records where its newly reachable gates begin.
    roots: Vec<(Lit, usize)>,
    inputs: Vec<Lit>,
    pending: Vec<Lit>,
    base_words: usize,
}

impl Engine {
    fn variable(&self, lit: Lit) -> Lit {
        self.local[index(lit)] * lit.signum()
    }

    fn encode(&mut self, z: Lit, gate: Gate) {
        let z = self.variable(z);
        let start = self.search.clauses.len();
        match gate {
            Gate::Input => (),
            Gate::And(a, b) => {
                let (a, b) = (self.variable(a), self.variable(b));
                self.search.add([-z, a, -1]);
                self.search.add([-z, b, -1]);
                self.search.add([z, -a, -b]);
            }
            Gate::Xor(a, b) => {
                let (a, b) = (self.variable(a), self.variable(b));
                self.search.add([-z, a, b]);
                self.search.add([-z, -a, -b]);
                self.search.add([z, -a, b]);
                self.search.add([z, a, -b]);
            }
        }
        self.base_words += self.search.clauses.len() - start;
    }

    fn sync(
        &mut self,
        nodes: &[Gate],
        roots: impl Iterator<Item = Lit> + Clone,
        budget: &Budget,
    ) -> Result<(), Stop> {
        let mut roots = roots.peekable();
        let mut common = 0;
        for &(old, _) in &self.roots {
            if roots.next_if_eq(&old).is_none() {
                break;
            }
            common += 1;
        }
        if common == self.roots.len() && roots.peek().is_none() {
            return Ok(());
        }
        if let Some(&(_, checkpoint)) = self.roots.get(common) {
            for z in self.reachable.drain(checkpoint..) {
                self.active[index(z)] = false;
            }
            self.roots.truncate(common);
        }
        // Number the new gates first so we can size the SAT arrays once.
        let first = self.search.values.len();
        let mut next = first;
        let mut words = 0;
        let mut watches = 0;
        let prefix = self.reachable.len();
        for root in roots {
            self.roots.push((root, self.reachable.len()));
            self.pending.push(root);
            while let Some(lit) = self.pending.pop() {
                let i = index(lit);
                if i == 1 || std::mem::replace(&mut self.active[i], true) {
                    continue;
                }
                budget.check_time()?;
                let z = i as Lit;
                self.reachable.push(z);
                if self.local[i] == 0 {
                    self.local[i] = next as Lit;
                    next += 1;
                    // AND has two binary clauses and one ternary. XOR has
                    // four ternaries. Each clause includes a terminator.
                    let (size, links) = match nodes[i] {
                        Gate::Input => (0, 0),
                        Gate::And(..) => (10, 6),
                        Gate::Xor(..) => (16, 8),
                    };
                    words += size;
                    watches += links;
                }
                if let Gate::And(a, b) | Gate::Xor(a, b) = nodes[i] {
                    self.pending.extend([a, b]);
                }
            }
        }
        if next > first {
            self.search.grow(next);
            self.search.clauses.reserve(words);
            self.search.watches.reserve(watches);
            for j in prefix..self.reachable.len() {
                if j % 1024 == 0 {
                    budget.check_time()?;
                }
                let z = self.reachable[j];
                if index(self.local[index(z)]) >= first {
                    self.encode(z, nodes[index(z)]);
                }
            }
        }
        self.inputs.clear();
        self.inputs.extend(
            self.reachable
                .iter()
                .copied()
                .filter(|&z| nodes[index(z)] == Gate::Input),
        );
        self.inputs.sort_unstable_by(|a, b| b.cmp(a));
        for z in &mut self.inputs {
            *z = self.local[index(*z)];
        }
        Ok(())
    }

    pub(crate) fn solve(
        &mut self,
        nodes: &[Gate],
        roots: impl Iterator<Item = Lit> + Clone,
        budget: &mut Budget,
    ) -> Result<Option<Vec<i8>>, Stop> {
        budget.check_time()?;
        // Bound retained learned storage between checks. Rebuilding only
        // discards performance hints, never assertions or model snapshots.
        if self.search.clauses.len() - self.base_words > self.base_words.max(65536) {
            *self = Self::default();
        }
        let size = roots.clone().map(index).max().unwrap_or(1) + 1;
        if size > self.local.len() {
            self.active.resize(size, false);
            self.local.resize(size, 0);
            self.local[1] = 1;
            self.search.grow(2);
        }
        if let Err(stop) = self.sync(nodes, roots.clone(), budget) {
            // A partial traversal cannot serve as a prefix for another check.
            *self = Self::default();
            return Err(stop);
        }
        let local = &self.local;
        let mapped = roots.map(|lit| local[index(lit)] * lit.signum());
        if !self.search.check(&self.inputs, mapped, budget)? {
            return Ok(None);
        }
        budget.check_time()?;
        // Only current inputs are constrained. Gates from unrelated queries
        // can also propagate, so exclude them from this model's snapshot.
        let mut values = vec![0; size];
        values[1] = 1;
        for &lit in &self.reachable {
            let i = index(lit);
            values[i] = self.search.values[index(local[i])];
            debug_assert_ne!(values[i], 0);
        }
        Ok(Some(values))
    }
}

#[test]
fn unused_arena_prefix_needs_no_sat_variables() -> Result<(), crate::Error> {
    use crate::{Outcome, Solver};
    let mut s = Solver::new();
    let unused = s.variable("unused", 32_768)?;
    let x = s.variable("x", 1)?;
    s.assert(&x.not())?;
    let Outcome::Sat(model) = s.check() else {
        panic!()
    };
    assert_eq!(model.u64(&x), Some(0));
    assert_eq!(s.arena.borrow().engine.search.values.len(), 3);
    let first = unused.slice(0, 0)?;
    let Outcome::Sat(next) = s.check_assuming(std::slice::from_ref(&first))? else {
        panic!()
    };
    assert_eq!(next.u64(&first), Some(1));
    assert_eq!(model.u64(&first), Some(0));
    assert_eq!(s.arena.borrow().engine.search.values.len(), 4);
    Ok(())
}
