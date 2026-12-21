//! Small, typed QF_BV input for the radius2 solver. No target, emulation or
//! state pruning is involved. Width 1 is reserved for predicates.
use boolector::option::{BtorOption, ModelGen};
use boolector::{Btor, SolverResult, BV};
use radius2::WideValue;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{self, Read};
use std::rc::Rc;
use std::time::Duration;

const MAX_WIDTH: u32 = 512;

type Term = BV<Rc<Btor>>;
type Result<T> = std::result::Result<T, String>;

struct Query<'a> {
    tokens: std::str::SplitWhitespace<'a>,
    solver: Rc<Btor>,
    names: BTreeMap<&'a str, Term>,
    inputs: Vec<&'a str>,
}

impl<'a> Query<'a> {
    fn new(tokens: std::str::SplitWhitespace<'a>, timeout: Duration) -> Self {
        let solver = Rc::new(Btor::new());
        solver.set_opt(BtorOption::ModelGen(ModelGen::All));
        solver.set_opt(BtorOption::SolverTimeout(Some(timeout)));
        Self {
            tokens,
            solver,
            names: BTreeMap::new(),
            inputs: vec![],
        }
    }
    fn next(&mut self) -> Result<&'a str> {
        self.tokens.next().ok_or_else(|| "unexpected EOF".into())
    }
    fn eat(&mut self, expected: &str) -> Result<()> {
        let got = self.next()?;
        if got == expected {
            Ok(())
        } else {
            Err(format!("expected {}, got {}", expected, got))
        }
    }
    fn number(&mut self) -> Result<u32> {
        self.next()?
            .parse()
            .map_err(|_| "expected unsigned integer".into())
    }
    fn width(&mut self) -> Result<u32> {
        let bits = self.number()?;
        if (2..=MAX_WIDTH).contains(&bits) {
            Ok(bits)
        } else {
            Err(format!("expected width 2..{MAX_WIDTH}"))
        }
    }
    fn sort(&mut self) -> Result<u32> {
        self.eat("(")?;
        self.eat("_")?;
        self.eat("BitVec")?;
        let bits = self.width()?;
        self.eat(")")?;
        Ok(bits)
    }

    fn term(&mut self, depth: usize) -> Result<Term> {
        if depth > 512 {
            return Err("expression too deep".into());
        }
        let token = self.next()?;
        if token != "(" {
            return match token {
                "true" | "false" => Ok(BV::from_bool(self.solver.clone(), token == "true")),
                _ => self
                    .names
                    .get(token)
                    .cloned()
                    .ok_or_else(|| format!("unknown name {}", token)),
            };
        }
        let op = self.next()?;
        let value = match op {
            "_" => {
                let digits = self.next()?.strip_prefix("bv").ok_or("invalid numeral")?;
                let w = self.width()?;
                let n =
                    WideValue::from_decimal(w, digits).ok_or("invalid or out-of-range numeral")?;
                BV::from_hex_str(self.solver.clone(), &n.hex(), w)
            }
            "(" => {
                self.eat("_")?;
                let kind = self.next()?;
                let n = self.number()?;
                let low = if kind == "extract" { self.number()? } else { 0 };
                self.eat(")")?;
                let a = self.term(depth + 1)?;
                let w = a.get_width();
                match kind {
                    "extract" if low < n && n < w => a.slice(n, low),
                    "zero_extend" if w > 1 && n <= MAX_WIDTH - w => a.uext(n),
                    _ => return Err("invalid indexed operator".into()),
                }
            }
            _ => {
                let a = self.term(depth + 1)?;
                let w = a.get_width();
                match op {
                    "not" if w == 1 => a.not(),
                    "bvnot" if w > 1 => a.not(),
                    "bvneg" if w > 1 => a.neg(),
                    "ite" if w == 1 => {
                        let b = self.term(depth + 1)?;
                        let c = self.term(depth + 1)?;
                        if b.get_width() != c.get_width() {
                            return Err("ite sort mismatch".into());
                        }
                        a.cond_bv(&b, &c)
                    }
                    _ => {
                        let b = self.term(depth + 1)?;
                        let v = b.get_width();
                        match op {
                            "concat" if w > 1 && v > 1 && w + v <= MAX_WIDTH => a.concat(&b),
                            _ if w != v => return Err("sort mismatch".into()),
                            "=" => a._eq(&b),
                            "distinct" => a._ne(&b),
                            "and" if w == 1 => a.and(&b),
                            "or" if w == 1 => a.or(&b),
                            _ if w == 1 => return Err("expected bit vectors".into()),
                            "bvadd" => a.add(&b),
                            "bvsub" => a.sub(&b),
                            "bvmul" => a.mul(&b),
                            "bvand" => a.and(&b),
                            "bvor" => a.or(&b),
                            "bvxor" => a.xor(&b),
                            "bvult" => a.ult(&b),
                            "bvule" => a.ulte(&b),
                            "bvugt" => a.ugt(&b),
                            "bvuge" => a.ugte(&b),
                            "bvslt" => a.slt(&b),
                            "bvsle" => a.slte(&b),
                            "bvsgt" => a.sgt(&b),
                            "bvsge" => a.sgte(&b),
                            _ => return Err(format!("invalid operator {}", op)),
                        }
                    }
                }
            }
        };
        self.eat(")")?;
        Ok(value)
    }

    fn check(&mut self) -> Result<Value> {
        self.eat("(")?;
        self.eat("set-logic")?;
        self.eat("QF_BV")?;
        self.eat(")")?;
        loop {
            self.eat("(")?;
            match self.next()? {
                "check-sat" => {
                    self.eat(")")?;
                    break;
                }
                cmd @ ("declare-const" | "define-fun") => {
                    let name = self.next()?;
                    if !name.starts_with(|c: char| c.is_ascii_alphabetic())
                        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        || matches!(name, "true" | "false")
                        || self.names.contains_key(name)
                    {
                        return Err("invalid or duplicate symbol".into());
                    }
                    let node = if cmd == "declare-const" {
                        let w = self.sort()?;
                        self.inputs.push(name);
                        BV::new(self.solver.clone(), w, Some(name))
                    } else {
                        self.eat("(")?;
                        self.eat(")")?;
                        let w = self.sort()?;
                        let value = self.term(0)?;
                        if w != value.get_width() {
                            return Err("definition sort mismatch".into());
                        }
                        value
                    };
                    self.names.insert(name, node);
                }
                "assert" => {
                    let p = self.term(0)?;
                    if p.get_width() != 1 {
                        return Err("expected Boolean assertion".into());
                    }
                    p.assert();
                }
                cmd => return Err(format!("unsupported command {}", cmd)),
            }
            self.eat(")")?;
        }
        Ok(match self.solver.sat() {
            SolverResult::Unknown => json!({"status":"unknown"}),
            SolverResult::Unsat => json!({"status":"unsat"}),
            SolverResult::Sat => {
                let mut model = BTreeMap::new();
                for name in &self.inputs {
                    let x = &self.names[name];
                    let solution = x.get_a_solution();
                    let mut hex = String::from("0x");
                    for nibble in solution.as_01x_str().as_bytes().rchunks(4).rev() {
                        let n = nibble
                            .iter()
                            .fold(0usize, |n, b| (n << 1) | usize::from(*b == b'1'));
                        hex.push(b"0123456789abcdef"[n] as char);
                    }
                    model.insert(name, hex);
                }
                json!({"status":"sat","model":model})
            }
        })
    }
}

fn solve_with_timeout(input: &str, timeout: Duration) -> Result<Vec<Value>> {
    let source = input
        .lines()
        .map(|line| line.split(';').next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
        .replace('(', " ( ")
        .replace(')', " ) ");
    let mut tokens = source.split_whitespace();
    let mut results = vec![];
    loop {
        let mut query = Query::new(tokens, timeout);
        results.push(query.check()?);
        if query.tokens.clone().next().is_none() {
            break;
        }
        query.eat("(")?;
        query.eat("reset")?;
        query.eat(")")?;
        tokens = query.tokens;
        if tokens.clone().next().is_none() {
            break;
        }
    }
    Ok(results)
}

pub fn run(timeout: Duration) -> Result<()> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| e.to_string())?;
    for result in solve_with_timeout(&input, timeout)? {
        println!("{}", result);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solve(input: &str) -> Result<Vec<Value>> {
        solve_with_timeout(input, Duration::from_secs(10))
    }

    #[test]
    fn exact_model_and_fresh_solver_after_reset() {
        let answers = solve(
            "
          (set-logic QF_BV)
          (declare-const x (_ BitVec 64))
          (assert (= (bvadd x (_ bv1 64)) (_ bv0 64)))
          (check-sat) (reset)
          ; same name, different width
          (set-logic QF_BV)
          (declare-const x (_ BitVec 32))
          (assert (distinct x x))
          (check-sat) (reset)",
        )
        .unwrap();
        assert_eq!(
            answers,
            vec![
                json!({"status":"sat","model":{"x":"0xffffffffffffffff"}}),
                json!({"status":"unsat"})
            ]
        );
    }

    #[test]
    fn signed_and_unsigned() {
        let answers = solve(
            "(set-logic QF_BV)
          (define-fun a () (_ BitVec 8) (_ bv255 8))
          (assert (and (bvslt a (_ bv0 8)) (bvugt a (_ bv0 8))))
          (check-sat)",
        )
        .unwrap();
        assert_eq!(answers[0]["status"], "sat");
    }

    #[test]
    fn wide_literals_and_models_keep_all_bits() {
        for w in [65, 128, 256, 512] {
            let query = format!("(set-logic QF_BV) (declare-const x (_ BitVec {w})) (assert (= (bvadd x (_ bv1 {w})) (_ bv0 {w}))) (check-sat)");
            let answers = solve(&query).unwrap();
            let digits = if w == 65 {
                format!("1{}", "f".repeat(16))
            } else {
                "f".repeat(w / 4)
            };
            assert_eq!(answers[0]["model"]["x"], format!("0x{digits}"));
        }
        let query = format!("(set-logic QF_BV) (declare-const x (_ BitVec 128)) (assert (= x (_ bv{} 128))) (check-sat)",u128::MAX);
        assert_eq!(
            solve(&query).unwrap()[0]["model"]["x"],
            format!("0x{:x}", u128::MAX)
        );
    }

    #[test]
    fn malformed_queries_are_errors() {
        for body in [
            "(declare-const x (_ BitVec 513))",
            "(assert (_ bv1 32))",
            "(assert (= (_ bv1 32) (_ bv1 64)))",
            "(assert (= true (_ bv1 2)))",
            "(assert (= unknown unknown))",
            "(assert (= (_ bv256 8) (_ bv0 8)))",
            "(assert (= ((_ extract 8 0) (_ bv0 8)) (_ bv0 9)))",
            "(assert (ite true true (_ bv1 32)))",
            "(declare-const x (_ BitVec 32)) (declare-const x (_ BitVec 32))",
            "(check-sat) (assert false)",
        ] {
            assert!(
                solve(&format!("(set-logic QF_BV) {} (check-sat)", body)).is_err(),
                "{}",
                body
            );
        }
    }
}
