use crate::operations::{do_operation, pop_concrete, pop_stack_value, pop_value, Operations, OPS};
use crate::r2_api::{is_sbpf_arch, try_hex_decode, CallingConvention, Instruction, Syscall};
use crate::value::{vc, Value};

use crate::state::{
    Event, EventContext, EventTrigger, ExecMode, StackItem, State, StateStatus, DO_EVENT_HOOKS,
};

use crate::sims::syscall::syscall;
use crate::sims::{Sim, SimMethod};

use colored::*;
use std::collections::BinaryHeap;
use std::mem;

use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};

const INSTR_NUM: usize = 64;
const CALL_TYPE: u64 = 3;
const RETN_TYPE: u64 = 5;

#[derive(Debug, Clone, PartialEq)]
pub enum Word {
    Literal(Value),
    Register(usize),
    Operator(Operations),
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum RunMode {
    Single,
    Step,
    Parallel,
    Multiple,
}

pub type HookMethod = fn(&mut State) -> bool;

#[derive(Clone, Default)]
pub struct Processor {
    pub instructions: BTreeMap<u64, InstructionEntry>,
    pub hooks: HashMap<u64, Vec<HookMethod>>,
    pub esil_hooks: HashMap<u64, Vec<String>>,
    pub sims: HashMap<u64, Sim>,
    pub traps: HashMap<u64, SimMethod>,
    pub interrupts: HashMap<u64, SimMethod>,
    pub syscalls: HashMap<u64, Syscall>,
    pub breakpoints: HashSet<u64>,
    pub mergepoints: HashSet<u64>,
    pub avoidpoints: HashSet<u64>,
    pub visited: HashSet<u64>,
    pub merges: BTreeMap<u64, State>,
    pub crashes: Vec<State>,
    /// States stopped by inconclusive queries during the most recent run.
    pub incomplete: Vec<State>,
    pub selfmodify: bool,
    pub optimized: bool,
    pub debug: bool,
    pub lazy: bool,
    pub force: bool,
    pub automerge: bool,
    pub color: bool,
    pub topological: bool, // execute blocks in topological sort order
    pub steps: u64,        // number of state steps
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InstructionFlag {
    Hook,
    ESILHook,
    Sim,
    Merge,
    Avoid,
    Break,
}

#[derive(Debug, Clone)]
pub struct InstructionEntry {
    pub instruction: Instruction,
    pub tokens: Vec<Word>,
    pub flags: HashSet<InstructionFlag>,
}

impl Processor {
    /// Compatibility constructor. New code can use named fields with Processor::default().
    #[expect(
        clippy::too_many_arguments,
        reason = "preserve the public positional constructor"
    )]
    pub fn new(
        selfmodify: bool,
        optimized: bool,
        debug: bool,
        lazy: bool,
        force: bool,
        topological: bool,
        automerge: bool,
        color: bool,
    ) -> Self {
        Processor {
            selfmodify,
            optimized,
            debug,
            lazy,
            force,
            topological,
            automerge,
            color,
            ..Self::default()
        }
    }

    pub fn tokenize(&self, state: &mut State, esil: &str) -> Vec<Word> {
        let mut tokens: Vec<Word> = Vec::with_capacity(128);
        let split_esil = esil.split(',');

        for s in split_esil.filter(|s| !s.is_empty()) {
            if let Some(register) = self.get_register(state, s) {
                tokens.push(register);
            } else if let Some(literal) = self.get_literal(s) {
                tokens.push(literal);
            } else if let Some(operator) = self.get_operator(s) {
                tokens.push(operator);
            } else if self.expand_compound(s, &mut tokens).is_some() {
                continue;
            } else if let Some(values) = state.context.get(s) {
                tokens.extend(
                    values
                        .iter()
                        .map(|x| Word::Literal(state.translate_value(x))),
                );
            } else {
                tokens.push(Word::Unknown(String::from(s)));
            }
        }

        tokens
    }

    // Expand compound assignments only after validating every component.
    fn expand_compound(&self, word: &str, tokens: &mut Vec<Word>) -> Option<()> {
        let (op, suffix) = word.rsplit_once('=')?;
        if !OPS.contains(&op) {
            return None;
        }
        let operator = self.get_operator(op)?;
        if suffix.is_empty() {
            tokens.extend([
                operator,
                tokens.last()?.clone(),
                Word::Operator(Operations::Equal),
            ]);
            return Some(());
        }
        if !suffix.starts_with('[') || !suffix.ends_with(']') {
            return None;
        }
        tokens.extend([
            Word::Operator(Operations::AddressStore),
            self.get_operator(suffix)?,
            operator,
            Word::Operator(Operations::AddressRestore),
            self.get_operator(&word[op.len()..])?,
        ]);
        Some(())
    }

    /// Parse a decimal or hexadecimal literal without panicking on malformed input.
    #[inline]
    pub fn get_literal(&self, word: &str) -> Option<Word> {
        let n = if let Some(hex) = word.strip_prefix("0x") {
            u64::from_str_radix(hex, 16).ok()?
        } else {
            word.parse::<u64>()
                .or_else(|_| word.parse::<i64>().map(|n| n as u64))
                .ok()?
        };
        Some(Word::Literal(vc(n)))
    }

    /// attempt to tokenize word as register (eg. rbx)
    #[inline]
    pub fn get_register(&self, state: &mut State, word: &str) -> Option<Word> {
        let name = if let Some(alias) = state.registers.aliases.get(word) {
            alias.reg.as_str()
        } else {
            word
        };
        state
            .registers
            .get_register(name)
            .map(|reg| Word::Register(reg.index))
    }

    /// attempt to tokenize word as operation (eg. +)
    #[inline]
    pub fn get_operator(&self, word: &str) -> Option<Word> {
        match Operations::from_string(word) {
            Operations::Unknown => None,
            op => Some(Word::Operator(op)),
        }
    }

    /// print instruction if debug output is enabled
    pub fn print_instr(&self, state: &mut State, instr: &Instruction) {
        if let Some(sim) = self.sims.get(&instr.offset) {
            println!(
                "\n0x{:08x}      ( simulated {} )\n",
                instr.offset,
                sim.symbol.blue()
            );
        } else if !self.color {
            println!(
                "0x{:08x}      {:<40} |  {}",
                instr.offset, instr.disasm, instr.esil
            );
        } else {
            print!(
                "{}",
                state
                    .r2api
                    .cmd(&format!("pd 1 @ {}", instr.offset))
                    .unwrap()
            );
        }
    }

    // perform an emulated syscall using the definitions in syscall.rs
    pub fn do_syscall(&self, state: &mut State) {
        let sys_val = state.registers.get_with_alias("SN");
        let Some(sys_num) = state.solver.evalcon_to_u64(&sys_val) else {
            return;
        };

        if let Some(sys) = self.syscalls.get(&sys_num) {
            let cc = state.r2api.get_syscall_cc().unwrap();
            let mut args = Vec::with_capacity(8);
            for arg in cc.args {
                args.push(state.registers.get(arg.as_str()));
            }
            let ret = syscall(sys.name.as_str(), state, &args);
            state.registers.set(cc.ret.as_str(), ret);
        }
    }

    // for one-off parsing of strings
    pub fn parse_expression(&self, state: &mut State, esil: &str) {
        let words = self.tokenize(state, esil);
        self.parse(state, &words);
    }

    /**
     * Parse and execute the vector of tokenized ESIL words.
     * The difficult parts here are the temporary stacks for IF/ELSE
     * When a conditional is symbolic the stack needs to be copied
     * into separate stacks for the if and else portions
     * after ENDIF (}) these stacks are unwound into a single vec of
     * conditional bitvectors IF(cond, IF_VAL, ELSE_VAL)
     */
    pub fn parse(&self, state: &mut State, words: &[Word]) {
        state.stack.clear();

        let mut word_index = 0;
        let words_len = words.len();

        while word_index < words_len && !state.sync_failure() {
            let word = &words[word_index];
            word_index += 1;

            // this is weird...
            if state.esil.mode == ExecMode::NoExec {
                match &word {
                    Word::Operator(Operations::Else) | Word::Operator(Operations::EndIf) => {}
                    _ => continue,
                }
            }

            match word {
                Word::Literal(val) => {
                    state.stack.push(StackItem::StackValue(val.to_owned()));
                }
                Word::Register(index) => {
                    state.stack.push(StackItem::StackRegister(*index));
                }
                Word::Operator(op) => {
                    match op {
                        Operations::If => {
                            let arg1 = pop_value(state, false, false);

                            match (arg1, &state.esil.mode) {
                                (Value::Concrete(val1, _t), ExecMode::Uncon) => {
                                    state.esil.mode = if val1 == 0 {
                                        ExecMode::NoExec
                                    } else {
                                        ExecMode::Exec
                                    };
                                }
                                (Value::Symbolic(val1, _t), ExecMode::Uncon) => {
                                    state.esil.mode = ExecMode::If;
                                    state.esil.temp1 = state.stack.to_owned();
                                    let cond_bv = val1._eq(&state.bvv(0, val1.get_width())).not();

                                    state.condition = Some(cond_bv);
                                }
                                _ => {
                                    println!("Bad ESIL?");
                                }
                            }
                        }
                        Operations::Else => match &state.esil.mode {
                            ExecMode::Exec => state.esil.mode = ExecMode::NoExec,
                            ExecMode::NoExec => state.esil.mode = ExecMode::Exec,
                            ExecMode::If => {
                                state.esil.mode = ExecMode::Else;
                                state.condition = Some(state.condition.as_ref().unwrap().not());
                                state.esil.temp2 = mem::take(&mut state.stack);
                                state.stack = mem::take(&mut state.esil.temp1);
                            }
                            _ => {}
                        },
                        Operations::EndIf => {
                            match &state.esil.mode {
                                ExecMode::If | ExecMode::Else => {}
                                _ => {
                                    state.esil.mode = ExecMode::Uncon;
                                    continue;
                                }
                            };

                            let mut new_temp = match &state.esil.mode {
                                ExecMode::If => mem::take(&mut state.esil.temp1),
                                ExecMode::Else => mem::take(&mut state.esil.temp2),
                                _ => vec![], // won't happen
                            };

                            // this is weird but just a trick to not have to alloc a new vec
                            let mut new_stack = mem::take(&mut state.esil.temp1);
                            let mut old_stack = mem::take(&mut state.stack);
                            while !old_stack.is_empty() && !new_temp.is_empty() {
                                let if_val = pop_stack_value(state, &mut old_stack, false, false);
                                let else_val = pop_stack_value(state, &mut new_temp, false, false);
                                let cond_val = state.solver.conditional(
                                    &Value::Symbolic(
                                        state.condition.as_ref().unwrap().to_owned(),
                                        0,
                                    ),
                                    &if_val,
                                    &else_val,
                                );

                                new_stack.push(StackItem::StackValue(cond_val));
                            }

                            new_stack.reverse();
                            state.stack = new_stack;
                            state.condition = None;

                            state.esil.mode = ExecMode::Uncon;
                        }
                        Operations::GoTo => {
                            let n = pop_concrete(state, false, false);
                            if let Some(cond) = &state.condition.clone() {
                                if !state.check(&Value::Symbolic(cond.not(), 0)) {
                                    state.esil.mode = ExecMode::Uncon;
                                    word_index = n as usize;
                                } else {
                                    state.assert_bv(&cond.not());
                                }
                            } else {
                                state.esil.mode = ExecMode::Uncon;
                                word_index = n as usize;
                            }
                        }
                        Operations::Break => {
                            if let Some(cond) = &state.condition.clone() {
                                if !state.check(&Value::Symbolic(cond.not(), 0)) {
                                    state.esil.mode = ExecMode::Uncon;
                                    break;
                                } else {
                                    state.assert_bv(&cond.not());
                                }
                            } else {
                                state.esil.mode = ExecMode::Uncon;
                                break;
                            }
                        }
                        Operations::Interrupt => {
                            let _value = pop_value(state, false, false);
                        }
                        // 'code,trap,TRAP' pops two like r2, some archs only push one
                        Operations::Trap => {
                            let trap = pop_concrete(state, false, false);
                            state.stack.pop();

                            // Check if this is sBPF architecture
                            let is_sbpf = is_sbpf_arch(&state.r2api.info.bin.arch);

                            let sys_val = if is_sbpf {
                                // For sBPF syscalls, use the trap value as syscall hash
                                Value::Concrete(trap, 0)
                            } else {
                                // For other architectures, use the SN register as before
                                state.registers.get_with_alias("SN")
                            };

                            if let Some(trap_sim) = self.traps.get(&trap) {
                                // provide syscall args
                                let cc = state.r2api.get_syscall_cc().unwrap_or_default();
                                let mut args = vec![sys_val];
                                for arg in cc.args {
                                    args.push(state.registers.get(arg.as_str()));
                                }
                                let ret = trap_sim(state, &args);
                                state.registers.set(cc.ret.as_str(), ret);
                            }
                        }
                        Operations::Syscall => {
                            state.stack.pop();
                            self.do_syscall(state);
                        }
                        _ => do_operation(state, op),
                    }
                }
                Word::Unknown(s) => {
                    eprintln!("radius2: unsupported ESIL operand or operator {s:?}");
                    state.status = StateStatus::Incomplete(crate::Incomplete::UnsupportedEsil);
                    return;
                }
            }
        }
    }

    /// removes words that weak set flag values that are never read, and words that are NOPs
    /// really need to refactor this mess but every time i try it gets slower
    pub fn optimize(&mut self, state: &mut State, prev_pc: u64, curr_instr: &InstructionEntry) {
        let prev_instr = &self.instructions[&prev_pc];
        if !prev_instr
            .tokens
            .contains(&Word::Operator(Operations::WeakEqual))
            || !curr_instr
                .tokens
                .contains(&Word::Operator(Operations::WeakEqual))
        {
            return;
        }

        let mut regs_read: Vec<usize> = Vec::with_capacity(16);
        let mut regs_written: Vec<usize> = Vec::with_capacity(16);

        let len = curr_instr.tokens.len();
        for (i, word) in curr_instr.tokens.iter().enumerate() {
            if let Word::Register(index) = word {
                if i + 1 < len {
                    let next = &curr_instr.tokens[i + 1];
                    if let Word::Operator(op) = next {
                        match op {
                            Operations::WeakEqual | Operations::Equal => {
                                regs_written.push(*index);
                            }
                            _ => regs_read.push(*index),
                        }
                    } else {
                        regs_read.push(*index);
                    }
                }
            }
        }

        let mut remove: Vec<usize> = Vec::with_capacity(32);
        for (i, word) in prev_instr.tokens.iter().enumerate() {
            if let Word::Operator(op) = word {
                if let Operations::NoOperation = op {
                    remove.push(i); // remove nops
                } else if let Operations::WeakEqual = op {
                    let reg = &prev_instr.tokens[i - 1];
                    if let Word::Register(index) = reg {
                        if !regs_read.iter().any(|r| state.registers.is_sub(*r, *index))
                            && regs_written
                                .iter()
                                .any(|r| state.registers.is_sub(*r, *index))
                        {
                            let val = &prev_instr.tokens[i - 2];
                            if let Word::Operator(op) = val {
                                match op {
                                    Operations::Zero => remove.extend(vec![i - 2, i - 1, i]),
                                    Operations::Carry => {
                                        remove.extend(vec![i - 3, i - 2, i - 1, i])
                                    }
                                    Operations::Borrow => {
                                        remove.extend(vec![i - 3, i - 2, i - 1, i])
                                    }
                                    Operations::Parity => remove.extend(vec![i - 2, i - 1, i]),
                                    Operations::Overflow => {
                                        remove.extend(vec![i - 3, i - 2, i - 1, i])
                                    }
                                    Operations::S => remove.extend(vec![i - 3, i - 2, i - 1, i]),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
        }

        if !remove.is_empty() {
            let mut mut_prev_instr = prev_instr.to_owned();
            let mut new_tokens: Vec<Word> = Vec::with_capacity(128);

            for (i, word) in prev_instr.tokens.iter().enumerate() {
                if !remove.contains(&i) {
                    new_tokens.push(word.to_owned());
                }
            }
            mut_prev_instr.tokens = new_tokens;
            self.instructions.insert(prev_pc, mut_prev_instr);
        }
    }

    pub fn get_args(&self, state: &mut State, cc: &CallingConvention) -> Vec<Value> {
        let mut args = Vec::with_capacity(16);

        if !cc.args.is_empty() {
            for arg in &cc.args {
                args.push(state.registers.get_with_alias(arg));
            }
        } else {
            // read args from stack?
            let mut sp = state.registers.get_with_alias("SP");
            let length = state.memory.bits as usize / 8;

            for _ in 0..8 {
                // do 8 idk?
                sp = sp + Value::Concrete(length as u64, 0);
                let value = state.memory_read_value(&sp, length);
                args.push(value);
            }
        }

        args
    }

    /**
     * Update the status of the state and execute the instruction at PC
     * If the instruction is hooked or the method is simulated perform the
     * respective callback. Hooks returning false will skip the instruction
     */
    pub fn execute(
        &self,
        state: &mut State,
        instr: &Instruction,
        flags: &HashSet<InstructionFlag>,
        words: &[Word],
    ) {
        if state.check && state.check_crash(&vc(instr.offset), &vc(instr.size), 'x') {
            return;
        }

        let pc = instr.offset;
        state.esil.prev_pc = vc(pc);
        let new_pc = instr.offset.wrapping_add(instr.size);

        state.esil.pcs.clear();
        if instr.jump != 0 {
            state.esil.pcs.push(instr.jump);

            if instr.fail != 0 {
                state.esil.pcs.push(instr.fail);
            }
        }

        let mut new_flags = flags.clone();
        if state.status == StateStatus::PostMerge && flags.contains(&InstructionFlag::Merge) {
            state.status = StateStatus::Active;
            new_flags.remove(&InstructionFlag::Merge);
        }

        if instr.type_num == CALL_TYPE {
            state.backtrace.push((instr.jump, new_pc));
        }

        // skip executing this instruction
        let mut skip = false;
        let mut update = true;
        if !new_flags.is_empty() {
            if new_flags.contains(&InstructionFlag::Hook) {
                let hooks = &self.hooks[&pc];
                for hook in hooks {
                    skip = !hook(state) || skip;
                }
            }
            if new_flags.contains(&InstructionFlag::ESILHook) {
                let esils = &self.esil_hooks[&pc];
                for esil in esils {
                    self.parse_expression(state, esil);
                    let val = pop_concrete(state, false, false);
                    skip = (val != 0) || skip;
                }
            }
            if state.registers.get_pc() != vc(pc) {
                update = false; // hook changed pc dont update
            }
            if new_flags.contains(&InstructionFlag::Sim) {
                let sim = &self.sims[&pc];
                let cc = state.r2api.get_cc(pc).unwrap_or_default();
                let args = self.get_args(state, &cc);

                let ret = (sim.function)(state, &args);
                if state.sync_failure() {
                    return;
                }
                state.registers.set_with_alias(cc.ret.as_str(), ret);

                // don't ret if sim changes the PC value
                // this is bad hax because thats all i do
                if state.registers.get_pc() == vc(pc) {
                    self.ret(state);
                }
                skip = true;
                update = false;
            }
            if new_flags.contains(&InstructionFlag::Break) {
                state.status = StateStatus::Break;
                skip = true;
                update = false;
            }
            if new_flags.contains(&InstructionFlag::Merge) {
                state.status = StateStatus::Merge;
                skip = true;
                update = false;
            }
            if new_flags.contains(&InstructionFlag::Avoid) {
                state.status = StateStatus::Inactive;
                skip = true;
                update = false;
            }
        }

        if update {
            let pc_val = Value::Concrete(new_pc, 0);
            state.registers.set_pc(pc_val);
        }

        // a delayed branch is taken after its delay slot executes
        let in_delay = !is_zero(&state.esil.delay);
        if !skip {
            if state.strict && instr.disasm == "invalid" {
                state.set_inactive();
            } else {
                if !crate::simd::execute(state, &instr.opcode, instr.esil.trim().is_empty()) {
                    self.parse(state, words);
                }
                if state.sync_failure() {
                    return;
                }
                if in_delay {
                    self.resolve_delay(state);
                }
            }
        }
        let delay_pending = !in_delay && !is_zero(&state.esil.delay);

        if instr.type_num == RETN_TYPE {
            if delay_pending {
                state.esil.delayed_ret = Some(new_flags.is_empty());
            } else {
                self.check_ret(state, new_flags.is_empty());
            }
        } else if self.automerge && instr.type_num < 2 {
            if delay_pending {
                state.esil.delayed_merge = true;
            } else {
                state.status = StateStatus::Merge;
            }
        }
    }

    fn check_ret(&self, state: &mut State, no_flags: bool) {
        if state.backtrace.is_empty() && no_flags {
            // try to avoid returning outside valid context
            if let Value::Concrete(v, _) = state.registers.get_pc() {
                if v == 0 || !state.memory.check_permission(v, 1, 'x') {
                    // if it looks invalid
                    let avoid = !self.breakpoints.is_empty()
                        || (!self.automerge && !self.esil_hooks.is_empty());
                    if avoid {
                        state.status = StateStatus::Inactive;
                    } else {
                        // break if there are no other breakpoints/hooks
                        state.status = StateStatus::Break;
                    }
                }
            }
        } else {
            state.backtrace.pop();
        }
    }

    /// count down the delay and jump to the target when it reaches 0, like r_esil_parse
    pub fn resolve_delay(&self, state: &mut State) {
        let delay = state.esil.delay.to_owned();
        let jump_target_set = state.esil.jump_target_set.to_owned();
        let jump_target = state.esil.jump_target.to_owned();

        let pending = !delay.eq(&vc(0));
        let new_delay = state.solver.conditional(&pending, &(delay - vc(1)), &vc(0));
        let take = pending & new_delay.eq(&vc(0)) & !jump_target_set.eq(&vc(0));

        let pc = state.registers.get_pc();
        let new_pc = state.solver.conditional(&take, &jump_target, &pc);
        if new_pc.is_symbolic() {
            // give step the candidates instead of evaluating the pc
            state.esil.pcs.clear();
            if let (Some(target), Some(fallthrough)) = (jump_target.as_u64(), pc.as_u64()) {
                state.esil.pcs.push(target);
                state.esil.pcs.push(fallthrough);
            }
        }
        state.registers.set_pc(new_pc);
        state.esil.jump_target_set = state.solver.conditional(&take, &vc(0), &jump_target_set);
        // a symbolic branch leaves a symbolic delay that is 0 on every path after the slot
        state.esil.delay = if new_delay.is_symbolic() && !state.check(&!new_delay.eq(&vc(0))) {
            vc(0)
        } else {
            new_delay
        };

        if is_zero(&state.esil.delay) {
            if let Some(no_flags) = state.esil.delayed_ret.take() {
                self.check_ret(state, no_flags);
            } else if std::mem::take(&mut state.esil.delayed_merge) {
                state.status = StateStatus::Merge;
            }
        }
    }

    // weird method that just performs a return
    pub fn ret(&self, state: &mut State) {
        let ret_esil = state.r2api.get_ret().unwrap_or_default();
        if !ret_esil.is_empty() {
            self.parse_expression(state, ret_esil.as_str());
            state.backtrace.pop();
        } else if let Some(bt) = state.backtrace.pop() {
            state.registers.set_pc(vc(bt.1));
        }
    }

    // get the instruction, set its status, tokenize if necessary
    // and optimize if enabled. TODO this has become so convoluted, fix it
    pub fn fetch_instruction(&mut self, state: &mut State, pc_val: u64) {
        let has_instr = self.instructions.contains_key(&pc_val);
        if self.selfmodify || !has_instr {
            let mut pc_tmp = pc_val;
            let instrs = if self.selfmodify {
                let data = state.memory_read_bytes(pc_val, 32);
                // 1 at a time for selfmodify
                // check to see if bytes changed
                if has_instr {
                    let instr = &self.instructions[&pc_val];
                    if try_hex_decode(&instr.instruction.bytes)
                        .is_ok_and(|bytes| !bytes.is_empty() && data.starts_with(&bytes))
                    {
                        return;
                    }
                }
                state
                    .r2api
                    .disassemble_bytes(pc_val, &data, 1)
                    .unwrap_or_default()
            } else {
                state
                    .r2api
                    .disassemble(pc_val, INSTR_NUM)
                    .unwrap_or_default()
            };

            let mut prev: Option<u64> = None;
            for instr in instrs {
                let size = instr.size;
                let words = self.tokenize(state, &instr.esil);

                let mut flags = HashSet::new();
                let mut opt = self.optimized && !self.selfmodify;
                if self.hooks.contains_key(&pc_tmp) {
                    flags.insert(InstructionFlag::Hook);
                }
                if self.esil_hooks.contains_key(&pc_tmp) {
                    flags.insert(InstructionFlag::ESILHook);
                }
                if self.breakpoints.contains(&pc_tmp) {
                    flags.insert(InstructionFlag::Break);
                }
                if self.mergepoints.contains(&pc_tmp) {
                    flags.insert(InstructionFlag::Merge);
                }
                if self.avoidpoints.contains(&pc_tmp) {
                    flags.insert(InstructionFlag::Avoid);
                }
                if self.sims.contains_key(&pc_tmp) {
                    flags.insert(InstructionFlag::Sim);
                }

                // don't optimize if hooked / bp for accuracy
                if !flags.is_empty() {
                    opt = false;
                }

                let instr_entry = InstructionEntry {
                    instruction: instr,
                    tokens: words,
                    flags,
                };

                if opt {
                    if let Some(prev_pc) = prev {
                        self.optimize(state, prev_pc, &instr_entry);
                    }
                    prev = Some(pc_tmp);
                }
                self.instructions.insert(pc_tmp, instr_entry);
                pc_tmp = pc_tmp.wrapping_add(size);
            }
        }
    }

    pub fn execute_instruction(&mut self, state: &mut State, pc_val: u64) {
        self.fetch_instruction(state, pc_val);

        let Some(instr) = self.instructions.get(&pc_val) else {
            state.status = StateStatus::Incomplete(crate::Incomplete::UnsupportedEsil);
            return;
        };

        if self.debug {
            self.print_instr(state, &instr.instruction);
        }
        self.execute(state, &instr.instruction, &instr.flags, &instr.tokens);
    }

    /// Take single step with the state provided
    pub fn step(&mut self, state: &mut State) -> Vec<State> {
        if state.sync_failure() {
            return vec![];
        }
        self.steps += 1;
        state.visit();

        let pc_value = state.registers.get_pc();

        if let Some(pc_val) = pc_value.as_u64() {
            self.execute_instruction(state, pc_val);
        } else {
            panic!("got an unexpected sym PC: {:?}", pc_value);
        }

        if state.sync_failure() {
            return vec![];
        }
        let new_pc = state.registers.get_pc();

        if self.force && !state.esil.pcs.is_empty() {
            // we just use the pcs in state.esil.pcs
        } else if let Some(pc) = new_pc.as_u64() {
            state.esil.pcs.clear();
            state.esil.pcs.push(pc);
        } else if let Value::Symbolic(pc_val, _) = &new_pc {
            if self.debug {
                println!("\n{} : {:?}\n", "symbolic PC".red(), pc_val);
            }

            if DO_EVENT_HOOKS && state.has_event_hooks {
                state.do_hooked(
                    &Event::SymbolicExec(EventTrigger::Before),
                    &EventContext::ExecContext(new_pc.clone(), vec![]),
                );
            }

            if !self.lazy && !state.esil.pcs.is_empty() {
                // testing sat without modelgen is a bit faster than evaluating
                let mut pcs = mem::take(&mut state.esil.pcs);
                pcs.retain(|pc| state.check(&new_pc.eq(&vc(*pc))));
                state.esil.pcs = pcs;
            } else if state.esil.pcs.is_empty() {
                state.esil.pcs = self
                    .breakpoints
                    .iter()
                    .copied()
                    .filter(|bp| state.check(&new_pc.eq(&vc(*bp))))
                    .collect();

                if state.esil.pcs.is_empty() {
                    state.esil.pcs = state.solver.execution_values(pc_val);
                }
            }

            if DO_EVENT_HOOKS && state.has_event_hooks {
                state.do_hooked(
                    &Event::SymbolicExec(EventTrigger::After),
                    &EventContext::ExecContext(new_pc.clone(), state.esil.pcs.clone()),
                );
            }
        }

        if state.sync_failure() {
            return vec![];
        }
        if state.esil.pcs.len() > 1 || new_pc.as_u64().is_none() {
            let Some((&last, rest)) = state.esil.pcs.split_last() else {
                state.set_inactive();
                return vec![];
            };
            let bits = new_pc.as_bv();
            let set_pc = |target: &mut State, pc| {
                if let Some(bv) = &bits {
                    target.assert_bv(&bv._eq(&target.bvv(pc, bv.get_width())));
                }
                target.registers.set_pc(vc(pc));
            };
            let mut states = Vec::with_capacity(rest.len());
            for &pc in rest {
                let mut branch = state.clone();
                set_pc(&mut branch, pc);
                states.push(branch);
            }
            set_pc(state, last);
            states
        } else if self.selfmodify {
            let mut states = Vec::new();

            // this is bad, 8 bytes is not enough, but this is what it is for now
            let mem = state.memory_read_value(&new_pc, 8);
            if state.sync_failure() {
                return vec![];
            }
            if let Value::Symbolic(bv, _t) = &mem {
                let possible = state.solver.execution_values(bv);
                if state.sync_failure() {
                    return vec![];
                }
                if !possible.is_empty() {
                    let last = possible.len() - 1;
                    for pos in &possible[..last] {
                        let mut new_state = state.clone();
                        new_state.assert(&mem.eq(&vc(*pos)));
                        states.push(new_state);
                    }
                    state.assert(&mem.eq(&vc(possible[last])));
                }
            }
            states
        } else {
            vec![]
        }
    }

    fn collect_break(&mut self, mut state: State, results: &mut Vec<State>) -> bool {
        if state.is_sat() {
            results.push(state);
            return true;
        }
        if matches!(state.status, StateStatus::Incomplete(_)) {
            self.incomplete.push(state);
        }
        false
    }

    /// run the state until completion based on mode
    pub fn run(&mut self, state: State, mode: RunMode) -> Vec<State> {
        self.incomplete.clear();
        // Prioritize states with fewer visits to their current PC.
        let mut states = BinaryHeap::new();
        let mut results = vec![];
        states.push(Box::new(state));

        // run until empty for single, until split for parallel
        // or until every state is at the breakpoint for multiple
        let split = mode == RunMode::Parallel;
        let step = mode == RunMode::Step;

        loop {
            let mut current_state = if let Some(state) = states.pop() {
                state
            } else if let Some((_, mut merge)) = self.merges.pop_first() {
                merge.status = StateStatus::PostMerge;
                Box::new(merge)
            } else {
                return results;
            };
            #[cfg(test)]
            crate::benchmark::PEAK.update(|n| n.max(states.len() + 1));
            current_state.sync_failure();
            match current_state.status {
                StateStatus::Active | StateStatus::PostMerge => {
                    let new_states = self.step(&mut current_state);
                    // Preserve the original first-hit order and avoid rechecking breaks.
                    for mut candidate in
                        std::iter::once(current_state).chain(new_states.into_iter().map(Box::new))
                    {
                        candidate.sync_failure();
                        match candidate.status {
                            StateStatus::Break if mode != RunMode::Multiple => {
                                if self.collect_break(*candidate, &mut results) {
                                    return results;
                                }
                            }
                            StateStatus::Incomplete(_) => self.incomplete.push(*candidate),
                            StateStatus::Unsat => {}
                            _ => states.push(candidate),
                        }
                    }
                }
                StateStatus::Merge => self.merge(*current_state),
                StateStatus::Break => {
                    if self.collect_break(*current_state, &mut results) && mode != RunMode::Multiple
                    {
                        return results;
                    }
                }
                StateStatus::Incomplete(_) => self.incomplete.push(*current_state),
                StateStatus::Crash(..) => self.crashes.push(*current_state),
                _ => {}
            }

            // single step mode always returns states
            if step || (split && states.len() > 1) {
                while let Some(state) = states.pop() {
                    results.push(*state);
                }
                return results;
            }
        }
    }

    pub fn merge(&mut self, mut state: State) {
        let pc = state.registers.get_pc().as_u64().unwrap();
        if let Some(merge_state) = self.merges.get_mut(&pc) {
            merge_state.merge(&mut state);
        } else {
            self.merges.insert(pc, state);
        }
    }
}

#[inline]
fn is_zero(value: &Value) -> bool {
    matches!(value, Value::Concrete(0, _))
}

#[test]
fn malformed_tokens_do_not_panic_or_partially_expand() {
    let p = Processor::default();
    for token in ["0x", "0xg", "0x10000000000000000", "€"] {
        assert_eq!(p.get_literal(token), None);
    }
    assert_eq!(p.get_literal("-1"), Some(Word::Literal(vc(u64::MAX))));
    let mut tokens = Vec::new();
    assert!(p.expand_compound("+=", &mut tokens).is_none());
    assert!(p.expand_compound("++=[9]", &mut tokens).is_none());
    assert!(tokens.is_empty());
    assert!(p.expand_compound("++=[8]", &mut tokens).is_some());
    assert_eq!(tokens.len(), 5);
}
