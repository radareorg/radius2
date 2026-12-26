//! Fixed-storage CFabric backend. Literal 1 is true and negation flips the sign.
//! All literals passed to an arena must come from that arena.
pub const CAPACITY: usize = 1024;

pub type Lit = i32;

pub struct Arena {
    left: [Lit; 1024],
    right: [Lit; 1024],
    xor_gate: [bool; 1024],
    next: usize,
}

impl Arena {
    pub fn new() -> Arena {
        Arena {
            left: [0; 1024],
            right: [0; 1024],
            xor_gate: [false; 1024],
            next: 2,
        }
    }

    fn intern_pair(&mut self, xor: bool, a: Lit, b: Lit) -> Lit {
        assert!(a != 0 && (a.abs() as usize) < self.next);
        assert!(b != 0 && (b.abs() as usize) < self.next);
        for i in 2..self.next {
            if self.left[i] == a && self.right[i] == b && self.xor_gate[i] == xor {
                return i as Lit;
            }
        }
        let id = self.next;
        assert!(id < CAPACITY);
        self.next += 1;
        self.left[id] = a;
        self.right[id] = b;
        self.xor_gate[id] = xor;
        id as Lit
    }
}
mod gates;

struct Search {
    // At most four ternary clauses per gate. CFabric requires literal array lengths.
    clauses: [Lit; 12288],
    end: usize,
    values: [i32; 1024],
    trail: [usize; 1024],
    size: usize,
}

mod clauses;

impl Search {
    fn add(&mut self, a: Lit, b: Lit, c: Lit) {
        self.clauses[self.end] = a;
        self.clauses[self.end + 1] = b;
        self.clauses[self.end + 2] = c;
        self.end += 3;
    }

    fn value(&self, lit: Lit) -> i32 {
        let v = self.values[lit.abs() as usize];
        if lit < 0 {
            -v
        } else {
            v
        }
    }

    fn assign(&mut self, lit: Lit) -> bool {
        let i = lit.abs() as usize;
        if self.values[i] == 0 {
            self.values[i] = if lit < 0 { -1 } else { 1 };
            self.trail[self.size] = i;
            self.size += 1;
        }
        self.value(lit) == 1
    }

    // Scan to a fixed point. Binary clauses use the false literal as padding.
    fn propagate(&mut self) -> bool {
        loop {
            let before = self.size;
            let mut k = 0;
            while k < self.end {
                let a = self.clauses[k];
                let b = self.clauses[k + 1];
                let c = self.clauses[k + 2];
                k += 3;
                let x = self.value(a);
                let y = self.value(b);
                let z = self.value(c);
                if x + y + z == -3 {
                    return false;
                }
                if x + y + z == -2 {
                    let unit = if x == 0 {
                        a
                    } else if y == 0 {
                        b
                    } else {
                        c
                    };
                    self.assign(unit);
                }
            }
            if self.size == before {
                return true;
            }
        }
    }
}

impl Arena {
    pub fn input(&mut self) -> Lit {
        let id = self.next;
        assert!(id < CAPACITY);
        self.next += 1;
        id as Lit
    }

    /// Return 1 for SAT, 0 for UNSAT, or -1 if the decision limit was reached.
    /// On SAT, model[id] is 1 for true and -1 for false.
    pub fn solve(&self, roots: &[Lit], model: &mut [i32], limit: usize) -> i32 {
        assert!(model.len() >= self.next);
        let mut s = Search {
            clauses: [0; 12288],
            end: 0,
            values: [0; 1024],
            trail: [0; 1024],
            size: 0,
        };
        s.assign(1);
        for i in 0..roots.len() {
            let lit = roots[i];
            assert!(lit != 0 && (lit.abs() as usize) < self.next);
            if !s.assign(lit) {
                return 0;
            }
        }
        for i in 2..self.next {
            let a = self.left[i];
            let b = self.right[i];
            if a != 0 {
                if self.xor_gate[i] {
                    s.encode_xor(i as Lit, a, b);
                } else {
                    s.encode_and(i as Lit, a, b);
                }
            }
        }
        // Each checkpoint precedes a negative decision. On conflict undo
        // its implications and try the positive branch exactly once.
        let mut checkpoints: [usize; 1024] = [0; 1024];
        let mut depth = 0;
        let mut decisions = 0;
        loop {
            if !s.propagate() {
                if depth == 0 {
                    return 0;
                }
                depth -= 1;
                let checkpoint = checkpoints[depth];
                let retry = s.trail[checkpoint];
                while s.size > checkpoint {
                    s.size -= 1;
                    s.values[s.trail[s.size]] = 0;
                }
                s.assign(retry as Lit);
                continue;
            }
            let mut next = 2;
            while next < self.next && s.values[next] != 0 {
                next += 1;
            }
            if next == self.next {
                for j in 1..self.next {
                    model[j] = s.values[j];
                }
                return 1;
            }
            if decisions == limit {
                return -1;
            }
            decisions += 1;
            checkpoints[depth] = s.size;
            depth += 1;
            s.assign(-(next as Lit));
        }
    }
}

#[test]
fn wrapping_add() {
    let mut arena = Arena::new();
    let mut x: [i32; 8] = [0; 8];
    for i in 0..8 {
        x[i] = arena.input();
    }
    let one: [i32; 8] = [1, -1, -1, -1, -1, -1, -1, -1];
    let zero: [i32; 8] = [-1; 8];
    let mut sum: [i32; 8] = [0; 8];
    let carry = arena.sum_into(&x, &one, false, &mut sum);
    let same = arena.equal(&sum, &zero);
    let mut model: [i32; 1024] = [0; 1024];
    assert_eq!(arena.solve(&[same], &mut model, 100), 1);
    for j in 0..8 {
        assert_eq!(model[x[j] as usize], 1);
    }
    assert_eq!(arena.solve(&[same, -carry], &mut model, 100), 0);
}

#[test]
fn decisions() {
    let mut arena = Arena::new();
    let a = arena.input();
    let b = arena.input();
    let either = arena.or(a, b);
    let both = arena.and(a, b);
    let different = arena.xor(a, b);
    let mut model: [i32; 1024] = [0; 1024];
    assert_eq!(arena.solve(&[either, -different], &mut model, 0), -1);
    assert_eq!(arena.solve(&[either, -different], &mut model, 8), 1);
    assert_eq!(model[both as usize], 1);
    assert_eq!(arena.solve(&[either, -different, -both], &mut model, 8), 0);
}

#[test]
fn subtraction_and_selection() {
    let mut arena = Arena::new();
    let a = arena.input();
    let b = arena.input();
    let mut diff: [i32; 1] = [0];
    let no_borrow = arena.sum_into(&[a], &[b], true, &mut diff);
    let implication = arena.select(b, a, 1);
    let mismatch = arena.xor(no_borrow, implication);
    let mut model: [i32; 1024] = [0; 1024];
    assert_eq!(arena.solve(&[mismatch], &mut model, 8), 0);
    assert_eq!(arena.solve(&[-a, b, diff[0], -no_borrow], &mut model, 0), 1);
}
