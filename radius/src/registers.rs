use crate::r2_api::{is_sbpf_arch, AliasInfo, R2Api, RegisterInfo};
use crate::shared::Shared;
use crate::solver::Solver;
use crate::value::{vc, Value};
use std::collections::HashMap;

// sBPF custom register offsets, these avoid collision with regular registers
const SBPF_SF_REGISTER_OFFSET: u64 = 0xf000;
const SBPF_SF_REGISTER_END: u64 = SBPF_SF_REGISTER_OFFSET + 0x8;
const SBPF_SHADOW_REGISTER_OFFSET: u64 = SBPF_SF_REGISTER_END;
const SBPF_SHADOW_REGISTER_END: u64 = SBPF_SHADOW_REGISTER_OFFSET + 0x8;
// Shadow stack base address in sBPF memory space
const SBPF_SHADOW_STACK_BASE: u64 = 0x500000000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Bounds {
    tstr: String,
    start: u64,
    end: u64,
    size: u64,
}

#[derive(Debug, Clone)]
pub struct Register {
    pub reg_info: RegisterInfo,
    pub bounds: Bounds,
    pub index: usize,
    pub value_index: usize,
}

#[derive(Clone)]
pub struct Registers {
    pub solver: Solver,
    pub r2api: R2Api,
    pub aliases: Shared<HashMap<String, AliasInfo>>,
    pub regs: Shared<HashMap<String, Register>>,
    pub indexes: Shared<Vec<Register>>,
    pub values: Vec<Value>,
    pub pc: Option<Register>,
}

impl Registers {
    /// Helper to add a custom register
    fn add_custom_register(
        &mut self,
        bounds_map: &mut HashMap<Bounds, usize>,
        name: &str,
        offset: u64,
        end: u64,
        initial_value: Value,
    ) {
        let bounds = Bounds {
            tstr: "gpr".to_string(),
            start: offset,
            end,
            size: 64,
        };

        let value_index = self.values.len();
        self.values.push(initial_value);
        bounds_map.insert(bounds.clone(), value_index);

        let reg = Register {
            reg_info: RegisterInfo {
                name: name.to_string(),
                r#type: 0,
                type_str: "gpr".to_string(),
                size: 64,
                offset,
            },
            bounds,
            value_index,
            index: self.indexes.len(),
        };

        self.indexes.push(reg.clone());
        self.regs.insert(name.to_string(), reg);
    }

    pub fn new(r2api: &mut R2Api, btor: Solver, blank: bool) -> Self {
        Self::load(r2api, btor, blank).0
    }

    pub(crate) fn load(r2api: &mut R2Api, btor: Solver, blank: bool) -> (Self, bool) {
        let mut read_failed = false;
        let mut reg_info = r2api.get_registers().unwrap();
        reg_info.reg_info.sort_by_key(|r| std::cmp::Reverse(r.size));

        let mut registers = Registers {
            solver: btor.clone(),
            r2api: r2api.clone(),
            aliases: Shared::default(),
            regs: Shared::default(),
            indexes: Shared::default(),
            values: vec![],
            pc: None,
        };

        let mut bounds_map: HashMap<Bounds, usize> = HashMap::new();
        for reg in reg_info.reg_info {
            let mut bounds = Bounds {
                // x86 vector views and the MMX aliases of x87 registers live
                // in the floating-point arena, even with separate profile types.
                tstr: if r2api.info.bin.arch == "x86"
                    && matches!(
                        reg.type_str.as_str(),
                        "vec64" | "vec128" | "vec256" | "vec512"
                    ) {
                    "fpu".into()
                } else {
                    reg.type_str.clone()
                },
                start: reg.offset,
                end: reg.offset.wrapping_add(reg.size),
                size: reg.size,
            };

            let old_bounds = bounds_map.keys();
            let mut in_bounds = false;
            for bound in old_bounds {
                let inside = bounds.start >= bound.start && bounds.end <= bound.end;
                if bound.tstr == bounds.tstr && inside {
                    in_bounds = true;
                    bounds = bound.clone();
                }
            }

            if !in_bounds {
                let val = if !blank {
                    if reg.size <= 64 {
                        vc(r2api.get_register_value(&reg.name).unwrap_or_default())
                    } else {
                        let bits = r2api
                            .cmd(&format!("aer {}", reg.name))
                            .ok()
                            .and_then(|hex| btor.bv_hex(hex.trim(), reg.size as u32));
                        let bits = bits.unwrap_or_else(|| {
                            read_failed = true;
                            btor.bvv(0, reg.size as u32)
                        });
                        Value::Symbolic(bits, 0)
                    }
                } else {
                    let sym_name = format!("reg_{}", reg.name);
                    Value::Symbolic(btor.bv(sym_name.as_str(), reg.size as u32), 0)
                };

                bounds_map.insert(bounds.clone(), registers.values.len());
                registers.values.push(val);
            }

            let reg_obj = Register {
                reg_info: reg,
                bounds: bounds.clone(),
                value_index: bounds_map[&bounds],
                index: registers.indexes.len(),
            };

            registers.indexes.push(reg_obj.clone());
            registers
                .regs
                .insert(reg_obj.reg_info.name.clone(), reg_obj);
        }

        registers.add_vector_lanes();

        for alias in &reg_info.alias_info {
            registers
                .aliases
                .insert(alias.role_str.to_owned(), alias.clone());

            if alias.role_str == "PC" {
                registers.pc = Some(registers.get_register(&alias.reg).unwrap().clone());
            }
        }

        // Add custom registers for sBPF shadow stack
        if is_sbpf_arch(&r2api.info.bin.arch) {
            // Add sf (shadow frame counter) register - 64-bit
            registers.add_custom_register(
                &mut bounds_map,
                "sf",
                SBPF_SF_REGISTER_OFFSET,
                SBPF_SF_REGISTER_END,
                vc(0),
            );

            // Add shadow (shadow stack pointer) register - 64-bit
            registers.add_custom_register(
                &mut bounds_map,
                "shadow",
                SBPF_SHADOW_REGISTER_OFFSET,
                SBPF_SHADOW_REGISTER_END,
                vc(SBPF_SHADOW_STACK_BASE),
            );
        }

        (registers, read_failed)
    }

    // Indexed ESIL operands are 64-bit views, not independent registers.
    // Append them after real registers so writeback sees the owner first.
    fn add_vector_lanes(&mut self) {
        for i in 0..self.indexes.len() {
            let info = &self.indexes[i].reg_info;
            if !matches!(
                info.type_str.as_str(),
                "vec64" | "vec128" | "vec256" | "vec512"
            ) {
                continue;
            }
            let lanes = info.size / 64;
            for lane in 0..lanes {
                let mut view = self.indexes[i].clone();
                view.reg_info.name = format!("{}[{lane}]", view.reg_info.name);
                if self.regs.contains_key(&view.reg_info.name) {
                    continue;
                }
                view.reg_info.offset += 64 * lane;
                view.reg_info.size = 64;
                view.index = self.indexes.len();
                self.indexes.push(view.clone());
                self.regs.insert(view.reg_info.name.clone(), view);
            }
        }
    }

    /// Get the value of the register `reg`
    #[inline]
    pub fn get(&self, reg: &str) -> Value {
        self.get_value(self.regs[reg].index)
    }

    /// Set the value of the register `reg`
    #[inline]
    pub fn set(&mut self, reg: &str, value: Value) {
        self.set_value(self.regs[reg].index, value)
    }

    #[inline]
    pub fn get_register(&self, reg: &str) -> Option<&Register> {
        self.regs.get(reg)
    }

    /// Get register with name OR alias, eg. `PC`, `SP`
    #[inline]
    pub fn get_with_alias(&self, alias: &str) -> Value {
        self.get(self.resolve_alias(alias))
    }

    fn resolve_alias<'a>(&'a self, name: &'a str) -> &'a str {
        self.aliases.get(name).map_or(name, |alias| &alias.reg)
    }

    /// Set a register by name or alias. Ignore unknown names.
    #[inline]
    pub fn set_with_alias(&mut self, alias: &str, value: Value) {
        if let Some(reg) = self.regs.get(self.resolve_alias(alias)) {
            self.set_value(reg.index, value);
        }
    }

    /// Get the value of `PC`
    #[inline]
    pub fn get_pc(&self) -> Value {
        self.get_value(self.pc.as_ref().unwrap().index)
    }

    /// Set the value of `PC`
    #[inline]
    pub fn set_pc(&mut self, value: Value) {
        self.set_value(self.pc.as_ref().unwrap().index, value)
    }

    #[inline]
    pub fn is_sub(&mut self, r1: usize, r2: usize) -> bool {
        let reg1 = &self.indexes[r1];
        let reg2 = &self.indexes[r2];

        if reg1.value_index != reg2.value_index {
            return false;
        }
        let start1 = reg1.reg_info.offset;
        let start2 = reg2.reg_info.offset;
        let end1 = start1.saturating_add(reg1.reg_info.size);
        let end2 = start2.saturating_add(reg2.reg_info.size);

        start2 >= start1 && end2 <= end1
    }

    pub fn get_value(&self, index: usize) -> Value {
        let register = &self.indexes[index];
        if register.reg_info.offset == -1i64 as u64 {
            return Value::Concrete(0, 0); // this is a zero register
        }
        let value = &self.values[register.value_index];
        if register.reg_info.size == register.bounds.size {
            value.to_owned()
        } else {
            let offset = register.reg_info.offset - register.bounds.start;
            value.slice(register.reg_info.size + offset - 1, offset)
        }
    }

    pub(crate) fn set_vector(&mut self, index: usize, value: Value, clear_upper: bool) {
        let reg = &self.indexes[index];
        if clear_upper && reg.reg_info.offset == reg.bounds.start {
            self.values[reg.value_index] = self.solver.to_sym(&value, reg.bounds.size as u32);
        } else {
            self.set_value(index, value);
        }
    }

    pub fn set_value(&mut self, index: usize, value: Value) {
        let register = &self.indexes[index];

        if register.reg_info.offset == -1i64 as u64 {
            return; // this is a zero register
        }

        let size = register.reg_info.size;
        let width = register.bounds.size;
        let offset = register.reg_info.offset - register.bounds.start;
        let slot = &mut self.values[register.value_index];
        let clear_upper = size == 32
            && width == 64
            && offset == 0
            && register.reg_info.type_str == "gpr"
            && matches!(self.r2api.info.bin.arch.as_str(), "x86" | "arm");
        if size == width || clear_upper {
            *slot = match value {
                Value::Concrete(n, t) if width <= 64 => Value::Concrete(n, t).slice(size - 1, 0),
                _ => {
                    let bits = self.solver.to_bv(&value, size as u32);
                    let bits = if clear_upper { bits.uext(32) } else { bits };
                    Value::Symbolic(bits, value.get_taint())
                }
            };
            return;
        }

        // A partial write retains the untouched fields, including their taint.
        let taint = slot.get_taint() | value.get_taint();
        if let (Value::Concrete(old, _), Value::Concrete(new, _)) = (&*slot, &value) {
            let mask = (1u64 << size) - 1;
            *slot = Value::Concrete((old & !(mask << offset)) | ((new & mask) << offset), taint);
            return;
        }
        let old = self.solver.to_bv(slot, width as u32);
        let mut updated = self.solver.to_bv(&value, size as u32);
        if offset != 0 {
            updated = updated.concat(&old.slice(offset as u32 - 1, 0));
        }
        let end = offset + size;
        if end < width {
            updated = old.slice(width as u32 - 1, end as u32).concat(&updated);
        }
        *slot = Value::Symbolic(updated, taint);
    }
}
