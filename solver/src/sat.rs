//! Iterative DPLL with unit propagation. Literal 1 is always true.
//! Binary clauses use -1 for the unused slot.
use crate::{Budget, Stop};

pub(crate) type Lit = i32;
pub(crate) type Clause = [Lit; 3];

pub(crate) fn index(lit: Lit) -> usize {
    lit.unsigned_abs() as usize
}

fn slot(lit: Lit) -> usize {
    2 * index(lit) + usize::from(lit < 0)
}

struct Search {
    // 0 is undecided. Otherwise the sign gives the assignment.
    values: Vec<i8>,
    trail: Vec<Lit>,
    pending: usize,
    first_slot: usize,
    offsets: Vec<usize>,
    occurrences: Vec<usize>,
    clauses: Vec<Clause>,
}

impl Search {
    fn assign(&mut self, lit: Lit) -> bool {
        let value = &mut self.values[index(lit)];
        let sign = lit.signum() as i8;
        if *value == 0 {
            *value = sign;
            self.trail.push(lit);
        }
        *value == sign
    }

    fn undo(&mut self, checkpoint: usize) {
        for lit in self.trail.drain(checkpoint..) {
            self.values[index(lit)] = 0;
        }
        // Every decision follows a completed propagation pass.
        self.pending = checkpoint;
    }

    fn propagate(&mut self, budget: &Budget) -> Result<bool, Stop> {
        while self.pending < self.trail.len() {
            budget.check_time()?;
            let affected = slot(-self.trail[self.pending]) - self.first_slot;
            self.pending += 1;
            'clauses: for i in self.offsets[affected]..self.offsets[affected + 1] {
                let clause = self.clauses[self.occurrences[i]];
                let mut unit = 0;
                for lit in clause {
                    let value = self.values[index(lit)];
                    if value == lit.signum() as i8 {
                        continue 'clauses;
                    }
                    if value == 0 {
                        if unit != 0 {
                            // Two distinct unassigned literals leave a choice.
                            continue 'clauses;
                        }
                        unit = lit;
                    }
                }
                if unit == 0 || !self.assign(unit) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// Branch only on reachable primary inputs. Once all are assigned, unit
/// propagation determines every gate output in topological order.
pub(crate) fn solve(
    size: usize,
    clauses: Vec<Clause>,
    inputs: &[Lit],
    roots: &[Lit],
    budget: &mut Budget,
) -> Result<Option<Vec<i8>>, Stop> {
    // Store all occurrence lists contiguously. Count each literal, then
    // fill its range backwards so the end offsets become start offsets.
    // Every reachable gate follows its inputs. Omit the entire unused
    // prefix, including the constant whose value is fixed below.
    let first_slot = inputs
        .iter()
        .map(|&lit| slot(lit))
        .min()
        .unwrap_or(2 * size);
    let mut offsets = vec![0usize; 2 * size + 1 - first_slot];
    for (i, clause) in clauses.iter().enumerate() {
        if i % 1024 == 0 {
            budget.check_time()?;
        }
        for &lit in clause {
            if lit != -1 {
                offsets[slot(lit) - first_slot] += 1;
            }
        }
    }
    let mut total = 0;
    for end in &mut offsets {
        total += *end;
        *end = total;
    }
    let mut occurrences = vec![0; total];
    for (i, clause) in clauses.iter().enumerate().rev() {
        if i % 1024 == 0 {
            budget.check_time()?;
        }
        for &lit in clause {
            if lit != -1 {
                let start = &mut offsets[slot(lit) - first_slot];
                *start -= 1;
                occurrences[*start] = i;
            }
        }
    }
    let mut search = Search {
        values: vec![0; size],
        trail: vec![],
        pending: 0,
        first_slot,
        offsets,
        occurrences,
        clauses,
    };
    // Constants are folded during gate construction. Only padding uses -1.
    search.values[1] = 1;
    for &root in roots {
        if !search.assign(root) {
            return Ok(None);
        }
    }
    let mut choices = Vec::new();
    let mut next = 0;
    loop {
        if !search.propagate(budget)? {
            let Some((checkpoint, input)) = choices.pop() else {
                return Ok(None);
            };
            search.undo(checkpoint);
            search.assign(inputs[input]);
            next = input + 1;
            continue;
        }
        while next < inputs.len() && search.values[index(inputs[next])] != 0 {
            next += 1;
        }
        if next == inputs.len() {
            return Ok(Some(search.values));
        }
        budget.decide()?;
        choices.push((search.trail.len(), next));
        search.assign(-inputs[next]);
        next += 1;
    }
}
