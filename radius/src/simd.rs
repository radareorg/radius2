//! Register forms for which radare2 may supply scalar or empty ESIL.
//! Snapshot all operands before writing any destination or upper lane.
use crate::float::{Format, Op};
use crate::solver::BitVec;
use crate::{State, Value};

#[derive(Clone, Copy)]
enum Packed {
    Float(Op),
    Xor,
    And,
    Or,
    AndNot,
}

fn x86(op: &str) -> Option<(Packed, u32)> {
    let (name, width) = if let Some(name) = op.strip_suffix("ps") {
        (name, 32)
    } else if let Some(name) = op.strip_suffix("pd") {
        (name, 64)
    } else {
        (op.strip_suffix("ph")?, 16)
    };
    let operation = match name {
        "add" => Packed::Float(Op::Add),
        "sub" => Packed::Float(Op::Sub),
        "mul" => Packed::Float(Op::Mul),
        "div" => Packed::Float(Op::Div),
        "xor" => Packed::Xor,
        "and" => Packed::And,
        "or" => Packed::Or,
        "andn" => Packed::AndNot,
        _ => return None,
    };
    Some((operation, width))
}

struct Plan<'a> {
    operation: Packed,
    dst: &'a str,
    lhs: &'a str,
    rhs: &'a str,
    width: u32,
    lane: u32,
    clear: bool,
    mask: Option<&'a str>,
    zero: bool,
}

impl<'a> Plan<'a> {
    fn parse(opcode: &'a str, arm: bool) -> Option<Self> {
        let (op, operands) = opcode.split_once(' ')?;
        let mut args = operands.split(',').map(str::trim);
        let dest = args.next()?;
        let src = args.next()?;
        let third = args.next();
        if args.next().is_some() {
            return None;
        }
        if arm {
            let operation = Packed::Float(match op {
                "fadd" => Op::Add,
                "fsub" => Op::Sub,
                "fmul" => Op::Mul,
                "fdiv" => Op::Div,
                _ => return None,
            });
            let (dst, shape) = dest.split_once('.')?;
            let (lhs, a) = src.split_once('.')?;
            let (rhs, b) = third?.split_once('.')?;
            if shape != a || shape != b || ![dst, lhs, rhs].iter().all(|v| v.starts_with('v')) {
                return None;
            }
            let (width, lane) = match shape {
                "8h" => (128, 16),
                "4h" => (64, 16),
                "4s" => (128, 32),
                "2s" => (64, 32),
                "2d" => (128, 64),
                _ => return None,
            };
            return Some(Self {
                operation,
                dst,
                lhs,
                rhs,
                width,
                lane,
                clear: true,
                mask: None,
                zero: false,
            });
        }
        let clear = op.starts_with('v');
        let (operation, lane) = x86(op.strip_prefix('v').unwrap_or(op))?;
        let mut fields = dest.split_whitespace();
        let dst = fields.next()?;
        let width = if dst.starts_with("xmm") {
            128
        } else if dst.starts_with("ymm") {
            256
        } else if dst.starts_with("zmm") {
            512
        } else {
            return None;
        };
        let mask = match fields.next() {
            Some(m) => Some(m.strip_prefix('{')?.strip_suffix('}')?),
            None => None,
        };
        let zero = match fields.next() {
            Some("{z}") => true,
            None => false,
            _ => return None,
        };
        if fields.next().is_some() || mask.is_some_and(|k| !k.starts_with('k')) {
            return None;
        }
        let (lhs, rhs) = match (clear, third) {
            (true, Some(rhs)) => (src, rhs),
            (false, None) => (dst, src),
            _ => return None,
        };
        Some(Self {
            operation,
            dst,
            lhs,
            rhs,
            width,
            lane,
            clear,
            mask,
            zero,
        })
    }

    fn evaluate(&self, s: &State, arm: bool) -> Option<(usize, Value)> {
        let reg = |name: &str| {
            let r = s.registers.get_register(name)?;
            (r.reg_info.size == if arm { 128 } else { self.width.into() })
                .then(|| s.registers.get_value(r.index))
        };
        let dst = s.registers.get_register(self.dst)?.index;
        let old = reg(self.dst)?;
        let a = reg(self.lhs)?;
        let b = reg(self.rhs)?;
        let mut taint = a.get_taint() | b.get_taint();
        let x = s.solver.to_bv(&a, self.width);
        let y = s.solver.to_bv(&b, self.width);
        let prev = s.solver.to_bv(&old, self.width);
        let mask = if let Some(k) = self.mask {
            let m = s.registers.get_value(s.registers.get_register(k)?.index);
            taint |= m.get_taint();
            if !self.zero {
                taint |= old.get_taint();
            }
            Some(s.solver.to_bv(&m, 64))
        } else {
            None
        };
        let control = if arm { "fpcr" } else { "mxcsr" };
        let control = s
            .registers
            .get_register(control)
            .map(|r| s.registers.get_value(r.index))
            .unwrap_or_default();
        let raw = s.solver.to_bv(&control, 32);
        let mode = if arm {
            raw.slice(22, 22).concat(&raw.slice(23, 23))
        } else {
            raw.slice(14, 13)
        };
        let format = Format::new(self.lane)?;
        let mut result: Option<BitVec> = None;
        for i in 0..self.width / self.lane {
            let low = i * self.lane;
            let high = low + self.lane - 1;
            let a = x.slice(high, low);
            let b = y.slice(high, low);
            let mut out = match self.operation {
                Packed::Float(op) => {
                    taint |= control.get_taint();
                    let flush = if arm && self.lane == 16 {
                        19
                    } else if arm {
                        24
                    } else {
                        15
                    };
                    let daz = if arm { flush } else { 6 };
                    let clean = |x: &BitVec| format.flush(x, &raw.slice(daz, daz));
                    let value = format.binary(op, &clean(&a), &clean(&b), &mode);
                    format.flush(&value, &raw.slice(flush, flush))
                }
                Packed::Xor => a.xor(&b),
                Packed::And => a.and(&b),
                Packed::Or => a.or(&b),
                Packed::AndNot => a.not().and(&b),
            };
            if let Some(m) = &mask {
                let inactive = if self.zero {
                    s.bvv(0, self.lane)
                } else {
                    prev.slice(high, low)
                };
                out = m.slice(i, i).cond_bv(&out, &inactive);
            }
            result = Some(match result {
                None => out,
                Some(lower) => out.concat(&lower),
            });
        }
        Some((dst, Value::Symbolic(result?, taint)))
    }
}

/// Return true when the instruction has been handled, including an explicit
/// unsupported result for forms that would otherwise run incorrect scalar ESIL.
pub(crate) fn execute(s: &mut State, opcode: &str, missing_esil: bool) -> bool {
    let arm = match s.info.bin.arch.as_str() {
        "arm" => true,
        "x86" => false,
        _ => return false,
    };
    let Some(plan) = Plan::parse(opcode, arm) else {
        // An empty translation of a vector instruction must not silently
        // advance the program counter while leaving the destination unchanged.
        let vector = missing_esil
            && (opcode.starts_with("vzero")
                || opcode.split([' ', ',']).skip(1).any(|word| {
                    let names: &[&str] = if arm {
                        &["v", "q"]
                    } else {
                        &["xmm", "ymm", "zmm", "mm"]
                    };
                    names.iter().any(|name| {
                        word.strip_prefix(name)
                            .is_some_and(|suffix| suffix.starts_with(|c: char| c.is_ascii_digit()))
                    })
                }));
        if vector {
            eprintln!("radius2: missing vector semantics for {opcode}");
            s.status = crate::StateStatus::Incomplete(crate::Incomplete::UnsupportedEsil);
        }
        return vector;
    };
    s.stack.clear();
    if let Some((index, value)) = plan.evaluate(s, arm) {
        s.registers.set_vector(index, value, plan.clear);
    } else {
        s.status = crate::StateStatus::Incomplete(crate::Incomplete::UnsupportedEsil);
    }
    true
}
