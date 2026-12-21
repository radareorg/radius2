#[test]
fn hello() {
    use crate::radius::{Radius, RadiusOption};
    let options = [RadiusOption::Debug(true)];
    let mut radius = Radius::new_with_options(Some("../tests/hello"), &options);
    let state = radius.call_state(0x00001149);
    let new_state = radius.run_until(state, 0x1163, &[]).unwrap();
    println!("{:?}", new_state.registers.get("eax"))
}

#[test]
fn strstuff() {
    use crate::radius::Radius;
    use crate::value::Value;

    let mut radius = Radius::new("../tests/strstuff");
    let main = radius.r2api.get_address("main").unwrap();
    let mut state = radius.call_state(main);

    let bv = state.bv("flag", 10 * 8);
    let addr: u64 = 0x100000;
    let len = 10;
    state
        .memory
        .write_value(addr + 8, &Value::Concrete(addr + 24, 0), 8);
    state
        .memory
        .write_value(addr + 24, &Value::Symbolic(bv.clone(), 0), len);
    state
        .memory
        .write_value(addr + 34, &Value::Concrete(0, 0), 8);
    state.registers.set("rsi", Value::Concrete(addr, 0));

    let mut new_state = radius.run_until(state, 0x1208, &[0x120f]).unwrap();
    println!("{:?}", new_state.evaluate_string_bv(&bv))
}

#[test]
fn simple() {
    use crate::radius::Radius;
    use crate::value::Value;

    let mut radius = Radius::new("../tests/simple");
    let mut state = radius.call_state(0x5fa);

    let bv = state.bv("num", 32);
    state.registers.set("edi", Value::Symbolic(bv.clone(), 0));
    let mut new_state = radius.run_until(state, 0x60b, &[0x612]).unwrap();

    if let Value::Concrete(val, _t) = new_state.evaluate(&bv).unwrap() {
        assert_eq!(val, 2);
    }
}

// this takes a really long time now (3s)
// cuz its doing the atoi also
#[test]
fn multi() {
    use crate::radius::{Radius, RadiusOption};

    let options = [RadiusOption::Debug(true)];
    let mut radius = Radius::new_with_options(Some("../tests/multi"), &options);
    let mut state = radius.entry_state();

    let arg1 = state.symbolic_value("arg1", 40);
    let name = state.concrete_value(0, 0);

    radius.set_argv_env(&mut state, &[name, arg1], &[]);
    let mut new_state = radius.run_until(state, 0x11c2, &[0x11c9]).unwrap();

    let arg = new_state.registers.get_with_alias("A0");
    println!("arg: {}", new_state.eval(&arg).unwrap().as_u64().unwrap());
}

#[test]
fn r100() {
    use crate::radius::{Radius, RadiusOption};
    use crate::value::Value;

    let options = vec![RadiusOption::Debug(false)];
    let mut radius = Radius::new_with_options(Some("../tests/r100"), &options);
    let mut state = radius.call_state(0x004006fd);
    let bv = state.bv("flag", 12 * 8);
    let addr: u64 = 0x100000;
    state
        .memory
        .write_value(addr, &Value::Symbolic(bv.clone(), 0), 12);
    state.registers.set("rdi", Value::Concrete(addr, 0));

    radius.breakpoint(0x004007a1);
    radius.avoid(&[0x00400790]);
    let mut new_state = radius.run(state, 1).unwrap();
    let flag = new_state.evaluate_string_bv(&bv).unwrap();
    println!("FLAG: {}", flag);
    assert_eq!(flag, "Code_Talkers");
}

#[test]
fn r200() {
    use crate::radius::{Radius, RadiusOption};
    use crate::value::Value;

    let options = vec![RadiusOption::Debug(false)];
    let mut radius = Radius::new_with_options(Some("../tests/r200"), &options);
    let mut state = radius.call_state(0x00400886);
    let bv = state.bv("flag", 6 * 8);

    let addr = state.registers.get("rsp").as_u64().unwrap();
    state
        .memory
        .write_value(addr - 0x18, &Value::Symbolic(bv.clone(), 0), 6);

    radius.breakpoint(0x00400843);
    radius.mergepoint(0x004007fd);
    radius.avoid(&[0x00400832]);

    let mut new_state = radius.run(state, 1).unwrap();
    let flag = new_state.evaluate_string_bv(&bv).unwrap();
    println!("FLAG: {}", flag);
    assert_eq!(flag, "rotors");
}

#[test]
fn unbreakable() {
    use crate::radius::Radius;
    use crate::value::Value;

    let mut radius = Radius::new("../tests/unbreakable");
    let mut state = radius.call_state(0x004005bd);
    let len: usize = 0x33;
    let bv = state.bv("flag", 8 * len as u32);

    // add "CTF{" constraint
    let assertion = bv.slice(31, 0)._eq(&state.bvv(0x7b465443, 32));
    state.assert_bv(&assertion);

    let addr: u64 = 0x6042c0;
    state
        .memory
        .write_value(addr, &Value::Symbolic(bv.clone(), 0), len);
    let mut new_state = radius.run_until(state, 0x00400830, &[0x00400850]).unwrap();

    let flag = new_state.evaluate_string_bv(&bv).unwrap();
    println!("FLAG: {}", flag);
    assert_eq!(flag, "CTF{0The1Quick2Brown3Fox4Jumped5Over6The7Lazy8Fox9}");
}

#[test]
fn fileread() {
    use crate::radius::{Radius, RadiusOption};
    use crate::value::byte_values;

    let options = vec![RadiusOption::Debug(true)];
    let mut radius = Radius::new_with_options(Some("../tests/fileread"), &options);
    radius.analyze(2); // necessary for sims for some reason
    let mut state = radius.call_state(0x100003e7c);
    let data = byte_values("hmmmmmm");
    state.filesystem.add_file("test.txt", &data);
    let mut new_state = radius.run_until(state, 0x100003f14, &[]).unwrap();

    // dump stdout
    let data = new_state.filesystem.dump(1);

    let mut str_bytes = vec![];
    for d in data {
        str_bytes.push(new_state.solver.eval_to_u64(&d).unwrap() as u8);
    }
    let string = String::from_utf8(str_bytes).unwrap();
    assert_eq!(string, "hmmm\n");
}

#[test]
fn format() {
    use crate::radius::Radius;
    use crate::sims::format;
    use crate::value::vc;

    let mut radius = Radius::new("../tests/hello");
    let main = radius.r2api.get_address("main").unwrap();
    let mut state = radius.call_state(main);

    let fmt_addr = state.memory_alloc(&vc(100));

    let dx = state.symbolic_value("dx", 8);

    // symbolic format
    let fmt = [vc('%' as u64), dx, vc(0)];
    state.memory_write(&fmt_addr, &fmt, &vc(8));

    let data = format::format(&mut state, &[fmt_addr, vc(17499)]);
    let value = state.pack(&data);
    state.assert(&value.slice(31, 0).eq(&vc(0x62353434)));
    let result = state.evaluate_string(&value).unwrap();
    println!("result: {}", result);
    assert_eq!(&result[0..4], "445b");
}

#[test]
fn symmem() {
    use crate::radius::{Radius, RadiusOption};
    use crate::sims::format::{atoi_helper, itoa_helper};
    use crate::state::{Event, EventTrigger};
    use crate::value::Value;
    use std::rc::Rc;

    let mut radius =
        Radius::new_with_options(Some("../tests/symmem"), &[RadiusOption::Debug(false)]);

    let main = radius.r2api.get_address("main").unwrap();
    let mut state = radius.call_state(main);
    state.hook_event(
        Event::SymbolicRead(EventTrigger::Before),
        Rc::new(|_s, _e| {
            println!("hit event hook");
        }),
    );

    let x = state.bv("x", 64);

    let sentence = String::from("this is my string it is a good string I think");
    state.memory.write_string(0x100000, sentence.as_str());
    state
        .memory
        .write_value(0x100008, &Value::Symbolic(x.clone(), 0), 8);

    let index = state.memory_search(
        &Value::Concrete(0x100000, 0),
        &Value::Concrete(0x646f6f67, 0),
        &Value::Concrete(64, 0),
        false,
    );

    if let Value::Symbolic(ind, _t) = index {
        state.solver.push();
        ind._eq(&state.bvv(0x10000a, 64)).assert();
        state.solver.pop();
    }

    let sentence1 = "elephant";
    let _sentence2 = "alephant";

    state.memory.write_string(0x100000, sentence1);
    state
        .memory
        .write_value(0x100010, &Value::Symbolic(x.clone(), 0), 8);

    let cmp = state.memory_compare(
        &Value::Concrete(0x100000, 0),
        &Value::Concrete(0x100010, 0),
        &Value::Concrete(8, 0),
    );

    if let Value::Symbolic(c, _t) = cmp {
        c._eq(&state.bvv(0, 64)).assert();
        println!("{}", state.evaluate_string_bv(&x).unwrap());
    }

    let len = 8;
    state.memory.write_string(0x200000, "00000110");
    let atoi_addr = Value::Concrete(0x200000, 0);
    let numstr = state.symbolic_value("numstr", 8 * len);
    state.memory_write_value(&atoi_addr, &numstr, len as usize);
    let num = atoi_helper(&mut state, &atoi_addr, &Value::Concrete(2, 0), 32); //numstr);
    state.assert(&num.sgt(&Value::Concrete(110i64 as u64, 0)));
    println!("atoi: {:?}", state.evaluate_string(&numstr));

    let itoa_addr = Value::Concrete(0x300000, 0);
    let citoa_val = Value::Concrete(0x003239343731, 0);
    let itoa_val = state.symbolic_value("itoa", 32);
    itoa_helper(
        &mut state,
        &itoa_val,
        &itoa_addr,
        &Value::Concrete(10, 0),
        true,
        32,
    );
    let ibv = state.memory_read_value(&itoa_addr, 7);
    state.assert(&ibv.eq(&citoa_val));
    println!("itoa: {:?}", state.eval(&itoa_val));

    let len: usize = 8;
    let bv = state.bv("flag", 8 * len as u32);

    state.registers.set("rdi", Value::Symbolic(bv.clone(), 0));

    let mut new_state = radius.run_until(state, 0x119c, &[0x119e]).unwrap();

    let eax = new_state.registers.get("rax");

    println!("val: {:?} {:?}", new_state.eval(&eax), eax);

    radius.r2api.close();
}

#[test]
fn ioscrackme() {
    use crate::radius::{Radius, RadiusOption};
    use crate::value::Value;

    let mut radius = Radius::new_with_options(
        Some("ipa://../tests/ioscrackme.ipa"),
        &[RadiusOption::Debug(true)],
    );

    let len: usize = 16;

    let validate = radius.r2api.get_address("sym._validate").unwrap();
    let mut state = radius.call_state(validate);
    let bv = state.bv("flag", 8 * len as u32);

    // add "[a-zA-Z]" constraint
    state.constrain_bytes_bv(&bv, "[a-zA-Z]");

    let buf_addr: u64 = 0xfff00000;
    state.registers.set("x0", Value::Concrete(buf_addr, 0));
    state
        .memory
        .write_value(buf_addr, &Value::Symbolic(bv.clone(), 0), len);

    let mut new_state = radius
        .run_until(state, 0x10000600c, &[0x100006044])
        .unwrap();

    let flag = new_state.evaluate_string_bv(&bv);
    println!("FLAG: {}", flag.unwrap());
    radius.r2api.close();
}

#[test]
fn register_offsets() {
    use crate::r2_api::RegisterInfo;

    // Released radare2 writes negative offsets as u64, while master writes i64.
    for (offset, expected) in [
        ("0", 0),
        ("640", 640),
        ("-1", u64::MAX),
        ("9223372036854775808", 1u64 << 63),
        ("18446744073709551615", u64::MAX),
    ] {
        let json = format!(
            r#"{{"name":"riz","type":0,"type_str":"gpr","size":64,"offset":{}}}"#,
            offset
        );
        let reg: RegisterInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(reg.offset, expected, "offset = {}", offset);

        let json = serde_json::to_string(&reg).unwrap();
        let reg: RegisterInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(reg.offset, expected);
    }
}

// expected values are the output of `'ae <esil>` in radare2 master (x86, 64 bits)
#[test]
fn esil_ops() {
    use crate::radius::Radius;
    use crate::state::{StackItem, State};
    use crate::value::Value;

    fn eval(radius: &mut Radius, state: &mut State, esil: &str) -> Vec<u64> {
        radius.processor.parse_expression(state, esil);
        let stack = std::mem::take(&mut state.stack);
        stack
            .into_iter()
            .map(|item| {
                let value = match item {
                    StackItem::StackValue(v) => v,
                    StackItem::StackRegister(i) => state.registers.get_value(i),
                };
                state.solver.evalcon_to_u64(&value).unwrap()
            })
            .collect()
    }

    let mut radius = Radius::new("../tests/hello");
    let mut state = radius.blank_state();
    let tests: &[(&str, &[u64])] = &[
        ("16,0x81,CLZ", &[8]),
        ("64,0,CLZ", &[64]),
        ("0x8000000000000001,POPCNT", &[2]),
        ("8,0x81,~", &[0xffffffffffffff81]),
        ("0,0x81,~", &[0]),
        ("64,0x81,~", &[0x81]),
        ("1,2,3,ROT", &[2, 3, 1]),
        ("0,5,/", &[0]),
        ("0,5,%", &[0]),
        ("0,5,~/", &[0]),
        ("0,5,~%", &[0]),
        (
            "0x8000000000000000,0xffffffffffffffff,SWAP,~/",
            &[0x8000000000000000],
        ),
        ("1,0x80000000,ASR", &[0x40000000]),
        ("4,0x12345678,ROR", &[0x8000000001234567]),
        ("4,0x12345678,ROL", &[0x123456780]),
        ("0x10,0x8,<", &[1]),
        ("0x8,0x10,<", &[0]),
        ("0xffffffffffffffff,0,<", &[0]),
        ("1,rax,=,0xffffffff,eax,=,0,eax,<", &[1]),
        ("0,rax,=,0,eax,==,$z", &[1]),
        ("0x7ff8000000000000,0x7ff8000000000000,F!=", &[1]),
        ("0x3ff0000000000000,0x3ff0000000000000,F<=", &[1]),
        (
            "0x4000000000000000,0x4008000000000000,0x3ff0000000000000,F*+",
            &[0x4014000000000000],
        ),
        ("32,0x3f800000,F2D", &[0x3ff0000000000000]),
        ("16,0x3c00,F2D", &[0x3ff0000000000000]),
        ("16,0x4000000000000000,D2F", &[0x4000]),
        ("0xc3e0000000000000,D2I", &[0]),
        ("0x1234,SETJT,$jt,$js", &[0x1234, 1]),
        ("1,SETD,$ds", &[1]),
        ("0x80,al,=,1,al,-=,8,$b", &[0]),
        ("0x10,al,=,1,al,-=,4,$b", &[1]),
        ("3,al,=,$p", &[1]),
        (
            "0x100000,rbx,=,0x7f,rbx,=[1],1,rbx,+=[1],7,$o,$z,8,$b,rbx,[1]",
            &[1, 0, 1, 0x80],
        ),
        ("0x100000,rbx,=,0xaabbcc,rbx,=[3],rbx,[3]", &[0xaabbcc]),
        ("0xff,rcx,=,8,rcx,~=,rcx", &[0xffffffffffffffff]),
        ("1,2,TRAP,BITS,7", &[7]),
    ];
    for (esil, expected) in tests {
        assert_eq!(&eval(&mut radius, &mut state, esil), expected, "{}", esil);
    }

    // symbolic operands must agree with the concrete results
    let x = state.bv("x", 64);
    state.assert_bv(&x._eq(&state.bvv(0x81, 64)));
    state.registers.set("rdx", Value::Symbolic(x, 0));
    assert_eq!(
        eval(&mut radius, &mut state, "16,rdx,CLZ,rdx,POPCNT"),
        [8, 2]
    );
}

// branches, calls and returns on mips execute their delay slot first
#[test]
fn delay_slots() {
    use crate::radius::{Radius, RadiusOption};
    use crate::value::Value;

    let check = 0x202ec;
    let ret = 0x20324;
    let run = |a0: Option<u64>| {
        let options = [RadiusOption::Debug(false)];
        let mut radius = Radius::new_with_options(Some("../tests/delay"), &options);
        let mut state = radius.call_state(check);
        let x = state.bv("x", 32);
        let arg = a0.map_or(Value::Symbolic(x.clone(), 0), |a| Value::Concrete(a, 0));
        state.registers.set("a0", arg);
        state.registers.set("ra", Value::Concrete(ret, 0));
        let sp = state.registers.get("sp").as_u64();
        radius.breakpoint(ret);
        let states = radius.run_all(state);
        (states, x, sp)
    };

    // sum(10) == 135 only works if the andi in the jal delay slot ran
    for (a0, expected) in [(0x1a, 1), (10, 1), (0, 0), (3, 0)] {
        let (mut states, _, sp) = run(Some(a0));
        assert_eq!(states.len(), 1, "a0 = {}", a0);
        let state = &mut states[0];
        assert_eq!(state.registers.get_pc().as_u64(), Some(ret));
        let v0 = state.registers.get("v0");
        assert_eq!(
            state.solver.evalcon_to_u64(&v0),
            Some(expected),
            "a0 = {}",
            a0
        );
        // the stack is restored in the delay slot of jr ra
        assert_eq!(state.registers.get("sp").as_u64(), sp);
    }

    // the symbolic blez forks after its delay slot
    let (states, x, _) = run(None);
    assert_eq!(states.len(), 2);
    let mut found = false;
    for mut state in states {
        let v0 = state.registers.get("v0");
        if state.check(&v0.eq(&Value::Concrete(1, 0))) {
            state.assert(&v0.eq(&Value::Concrete(1, 0)));
            let x = state.evaluate(&x).unwrap().as_u64().unwrap();
            assert_eq!(x & 0xf, 10);
            found = true;
        }
    }
    assert!(found);
}

#[test]
fn esil_stack_widths() {
    use crate::operations::{pop_stack_value, pop_value};
    use crate::state::StackItem;
    use crate::{Radius, Value};

    let mut state = Radius::new("../tests/hello").entry_state();
    for width in [8, 64, 128] {
        let bits = state.solver.bv(&format!("bits{width}"), width);
        let item = StackItem::StackValue(Value::Symbolic(bits, 7));
        for signed in [false, true] {
            state.stack.push(item.clone());
            let mut other = vec![item.clone()];
            let a = pop_value(&mut state, false, signed);
            let b = pop_stack_value(&mut state, &mut other, false, signed);
            assert_eq!(a.get_taint(), 7);
            assert_eq!(a.as_bv().unwrap().get_width(), width.max(64));
            assert_eq!(a.as_bv(), b.as_bv());
        }
    }
}

#[test]
fn signed_unsigned_word_boundaries_preserve_taint() {
    use crate::{solver::Solver, Value};
    let solver = Solver::default();
    for width in [1, 8, 16, 32, 64] {
        let input = 1u64 << (width - 1);
        let size = Value::Concrete(width as u64, 2);
        for value in [
            Value::Concrete(input, 1),
            Value::Symbolic(solver.bvv(input, width), 1),
        ] {
            let signed = value.sext(&size);
            let unsigned = value.uext(&size);
            assert_eq!(
                solver.eval(&signed),
                Some(Value::Concrete(0u64.wrapping_sub(input), 3))
            );
            assert_eq!(solver.eval(&unsigned), Some(Value::Concrete(input, 3)));
            assert_eq!(signed.size(), 64);
            assert_eq!(unsigned.size(), 64);
        }
    }
}

#[test]
fn wide_values_round_trip_in_both_byte_orders() {
    use crate::{r2_api::Endian, solver::Incomplete, Radius, Value};
    let mut state = Radius::new("../tests/hello").entry_state();
    let wide = state.bvv(1, 1).concat(&state.bvv(0x0203040506070809, 64));
    let value = Value::Symbolic(wide.clone(), 5);
    assert_eq!(state.solver.evalcon(&wide), None);
    assert!(state.solver.assertions.is_empty());
    assert_eq!(
        state.solver.enumerate(&wide).incomplete,
        Some(Incomplete::Width(65))
    );
    assert_eq!(
        state.solver.hex_solution(&wide).unwrap(),
        "010203040506070809"
    );
    let mut expected = (1..=9).collect::<Vec<u8>>();
    for endian in [Endian::Big, Endian::Little] {
        state.memory.endian = endian;
        let scalar = Value::Concrete(0x0102030405060708, 7);
        let bytes = state.evaluate_bytes(&scalar).unwrap();
        let unpacked: Vec<_> = bytes
            .into_iter()
            .map(|b| Value::Concrete(b.into(), 7))
            .collect();
        assert_eq!(state.memory.pack(&unpacked), scalar);
        assert_eq!(state.evaluate_bytes_bv(&wide).unwrap(), expected);
        let mut bytes = vec![Value::default(); 10];
        state.memory.unpack(&value, 9, &mut bytes);
        assert_eq!(bytes[9], Value::default());
        for (byte, &n) in bytes.iter().zip(&expected) {
            assert_eq!(byte.as_u64(), Some(n.into()));
            assert_eq!(byte.get_taint(), 5);
        }
        let packed = state.memory.pack(&bytes[..9]).as_bv().unwrap();
        assert_eq!(state.evaluate_bytes_bv(&packed).unwrap(), expected);
        expected.reverse();
    }
}

#[test]
fn scheduler_separates_unknown_unsat_and_truncated_states() {
    use crate::{Incomplete, Radius, StateStatus, Value};
    use boolector::option::BtorOption;
    use std::time::Duration;

    let mut radius = Radius::new("../tests/hello");
    let mut state = radius.entry_state();
    let x = state.bv("condition", 8);
    state.assert_bv(&x._eq(&state.bvv(1, 8)));
    state.set_break();
    state
        .solver
        .btor
        .set_opt(BtorOption::SolverTimeout(Some(Duration::ZERO)));
    assert!(radius.run(state.clone(), 1).is_none());
    assert_eq!(
        radius.processor.incomplete[0].status,
        StateStatus::Incomplete(Incomplete::Unknown)
    );
    assert_eq!(
        state.solver.enumerate(&x).incomplete,
        Some(Incomplete::Unknown)
    );
    let mut branch = state.clone();
    assert!(!branch.check(&Value::Symbolic(x.clone(), 0)));
    assert_eq!(branch.status, StateStatus::Incomplete(Incomplete::Unknown));
    state.solver.btor.set_opt(BtorOption::SolverTimeout(None));
    assert!(radius.run(state.clone(), 1).is_some());
    assert!(radius.processor.incomplete.is_empty());
    state.assert_bv(&x._eq(&state.bvv(2, 8)));
    assert!(!state.is_sat());
    assert_eq!(state.status, StateStatus::Unsat);
    let mut limited = radius.entry_state();
    limited.solver.eval_max = 0;
    let addr = limited.bv("address", 64);
    limited.memory_read_value(&Value::Symbolic(addr, 0), 1);
    assert!(radius.run_all(limited).is_empty());
    assert_eq!(
        radius.processor.incomplete[0].status,
        StateStatus::Incomplete(Incomplete::Limit)
    );
}

#[test]
fn unresolved_syscall_argument_stops_before_io() {
    use crate::{sims::syscall, Incomplete, Radius, StateStatus};
    use boolector::option::BtorOption;
    use std::time::Duration;

    let mut state = Radius::new("../tests/hello").entry_state();
    let fd = state.symbolic_value("fd", 64);
    state
        .solver
        .btor
        .set_opt(BtorOption::SolverTimeout(Some(Duration::ZERO)));
    state.filesystem.files[0].position = 7;
    syscall::close(&mut state, &[fd]);
    assert_eq!(state.filesystem.files[0].position, 7);
    assert_eq!(state.status, StateStatus::Incomplete(Incomplete::Unknown));
    assert!(state.solver.assertions.is_empty());
}

#[test]
fn arithmetic_wraps_at_operand_width_and_combines_taint() {
    use crate::{solver::Solver, Value};
    let solver = Solver::default();
    for width in [1, 8, 16, 32, 64] {
        let max = u64::MAX >> (64 - width);
        let one = Value::Concrete(1, 2);
        let full = Value::Symbolic(solver.bvv(max, width), 1);
        let zero = Value::Symbolic(solver.bvv(0, width), 1);
        assert_eq!(
            solver.eval(&(full + one.clone())),
            Some(Value::Concrete(0, 3))
        );
        assert_eq!(solver.eval(&(zero - one)), Some(Value::Concrete(max, 3)));
    }
    let full = Value::Concrete(u64::MAX, 1);
    let one = Value::Concrete(1, 2);
    assert_eq!(full + one.clone(), Value::Concrete(0, 3));
    assert_eq!(Value::Concrete(0, 1) - one, Value::Concrete(u64::MAX, 3));
}

#[test]
fn duplicate_translates_symbolic_storage_into_an_independent_solver() {
    use crate::{vc, Radius, Value};
    let mut state = Radius::new("../tests/hello").entry_state();
    let x = state.bv("stored", 64);
    let value = Value::Symbolic(x.clone(), 7);
    state.registers.set("rax", value.clone());
    state.memory.mem.insert(0x1000, vec![value.clone(), vc(8)]);
    state.context.insert("key".into(), vec![value.clone()]);
    state.filesystem.fill(0, std::slice::from_ref(&value));
    state.esil.prev_pc = value;
    let mut copy = state.duplicate();
    let y = copy.solver.translate(&x).unwrap();
    copy.assert_bv(&y._eq(&copy.bvv(9, 64)));
    state.assert_bv(&x._eq(&state.bvv(3, 64)));
    for v in [
        &copy.registers.get("rax"),
        &copy.memory.mem[&0x1000][0],
        &copy.context["key"][0],
        &copy.filesystem.files[0].content[0],
        &copy.esil.prev_pc,
    ] {
        assert_eq!(copy.solver.eval(v), Some(Value::Concrete(9, 7)));
    }
    assert_eq!(copy.memory.mem[&0x1000][1], vc(8));
    assert_eq!(
        state.solver.eval(&state.esil.prev_pc),
        Some(Value::Concrete(3, 7))
    );
}

#[test]
fn unsigned_operations_keep_operand_order_width_and_taint() {
    use crate::{solver::Solver, vc, Value};
    let solver = Solver::default();
    let a = Value::Symbolic(solver.bvv(255, 8), 1);
    let b = Value::Symbolic(solver.bvv(256, 16), 2);
    assert_eq!(solver.eval(&a.ult(&b)), Some(Value::Concrete(1, 3)));
    assert_eq!(solver.eval(&b.sub(&a)), Some(Value::Concrete(1, 3)));
    assert_eq!(solver.eval(&a.sub(&b)), Some(Value::Concrete(65535, 3)));
    assert_eq!(solver.eval(&vc(1).sub(&a)), Some(Value::Concrete(2, 1)));
    assert_eq!(solver.eval(&a.div(&vc(0))), Some(Value::Concrete(255, 1)));
    assert_eq!(vc(3).div(&vc(0)), vc(u64::MAX));
    assert_eq!(vc(3).rem(&vc(0)), vc(3));
    let tagged = Value::Concrete(5, 1);
    assert_eq!(tagged.clone() ^ tagged.clone(), vc(0));
    assert_eq!(tagged.xor(&tagged), Value::Concrete(0, 1));
}

#[test]
fn signed_comparisons_extend_either_operand() {
    use crate::{solver::Solver, Value};
    let solver = Solver::default();
    let narrow = Value::Symbolic(solver.bvv(255, 8), 1);
    let wide = Value::Symbolic(solver.bvv(65535, 16), 2);
    let positive = Value::Symbolic(solver.bvv(1, 16), 2);
    for (a, b) in [(&narrow, &wide), (&wide, &narrow)] {
        assert_eq!(solver.eval(&a.slte(b)), Some(Value::Concrete(1, 3)));
        assert_eq!(solver.eval(&a.sgt(b)), Some(Value::Concrete(0, 3)));
    }
    assert_eq!(
        solver.eval(&narrow.slt(&positive)),
        Some(Value::Concrete(1, 3))
    );
    assert_eq!(
        solver.eval(&positive.sgt(&narrow)),
        Some(Value::Concrete(1, 3))
    );
    assert_eq!(
        solver.eval(&narrow.ugt(&positive)),
        Some(Value::Concrete(1, 3))
    );
    assert_eq!(
        solver.eval(&positive.ugte(&narrow)),
        Some(Value::Concrete(0, 3))
    );
}

#[test]
fn signed_division_matches_boolector_at_zero_and_overflow() {
    use crate::{solver::Solver, Value};
    let solver = Solver::default();
    for (a, b) in [(-7, 0), (7, 0), (i64::MIN, -1), (-7, 3), (7, -3)] {
        let left = Value::Concrete(a as u64, 1);
        let right = Value::Concrete(b as u64, 2);
        let symbolic = Value::Symbolic(solver.bvv(a as u64, 64), 1);
        for op in [Value::sdiv, Value::srem] {
            let result = op(symbolic.clone(), right.clone());
            assert_eq!(solver.eval(&result), Some(op(left.clone(), right.clone())));
        }
    }
}

#[test]
fn breakpoints_check_each_result_once_and_preserve_pending_merges() {
    use crate::{benchmark::SAT, processor::RunMode, Radius, StateStatus};
    let mut radius = Radius::new("../tests/hello");
    radius.breakpoint(0x1149);
    let initial = radius.call_state(0x1149);
    for mode in [RunMode::Step, RunMode::Single, RunMode::Multiple] {
        SAT.set(0);
        let results = radius.processor.run(initial.clone(), mode);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status, StateStatus::Break);
        assert_eq!(SAT.get(), 1);
    }
    let mut first = initial.clone();
    first.set_break();
    first.pid = 1;
    radius.processor.merge(initial);
    assert_eq!(radius.run(first.clone(), 1).unwrap().pid, 1);
    assert_eq!(radius.processor.merges.len(), 1);
    let all = radius.run_all(first);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].pid, 1);
    assert!(radius.processor.merges.is_empty());
}

#[test]
fn cloned_registers_share_metadata_until_edited() {
    use crate::{vc, Radius};
    let mut state = Radius::new("../tests/hello").entry_state();
    state.registers.set("rax", vc(12));
    let mut copy = state.clone();
    assert!(std::ptr::eq(
        &*state.registers.indexes,
        &*copy.registers.indexes
    ));
    copy.registers.set("rax", vc(34));
    assert_eq!(state.registers.get("rax"), vc(12));
    assert!(std::ptr::eq(&*state.registers.regs, &*copy.registers.regs));
    copy.registers.regs.remove("rax");
    copy.registers.aliases.clear();
    assert!(state.registers.regs.contains_key("rax"));
    assert!(state.registers.aliases.contains_key("PC"));
}

#[test]
fn memory_stops_at_page_boundaries() {
    use crate::{memory::READ_CACHE, vc, Radius};
    let mut memory = Radius::new("../tests/hello").entry_state().memory;
    let base = 0x100000;
    let next = base + READ_CACHE as u64;
    memory.write(base, &mut vec![vc(42); READ_CACHE]);
    assert!(!memory.in_memory(next));
    memory.write(next + 1, &mut []);
    let mut data = [vc(0)];
    memory.read(next - 1, 2, &mut data);
    assert_eq!(data, [vc(42)]);
    assert!(!memory.in_memory(next));
}

#[test]
fn memory_detaches_only_pages_that_change() {
    use crate::{memory::READ_CACHE, vc, Radius};
    let mut state = Radius::new("../tests/hello").entry_state();
    let base = 0x100000;
    let next = base + READ_CACHE as u64;
    state.memory.write(base, &mut vec![vc(42); READ_CACHE * 3]);
    let mut copy = state.clone();
    assert!(std::ptr::eq(&*copy.memory.mem, &*state.memory.mem));
    copy.memory.write(next - 1, &mut [vc(1), vc(2)]);
    let untouched = next + READ_CACHE as u64;
    assert!(std::ptr::eq(
        &*copy.memory.mem[&untouched],
        &*state.memory.mem[&untouched]
    ));
    assert_eq!(copy.memory_read_bytes(next - 1, 2), [1, 2]);
    assert_eq!(state.memory_read_bytes(next - 1, 2), [42, 42]);
    let independent = state.duplicate();
    assert!(std::ptr::eq(
        &*independent.memory.mem[&base],
        &*state.memory.mem[&base]
    ));
}

#[test]
fn byte_reads_share_one_assignment_without_constraining_it() {
    use crate::{benchmark::SAT, solver::Solver, vc, Incomplete, QueryError, Value};
    use std::time::Duration;
    let solver = Solver::default();
    let x = solver.bv("byte", 8);
    let bytes = [
        Value::Symbolic(x.clone(), 0),
        vc(9),
        Value::Symbolic(x.not(), 0),
    ];
    SAT.set(0);
    let result = solver.read_bytes(&bytes).unwrap();
    assert_eq!(result, [result[0], 9, !result[0]]);
    assert_eq!(SAT.get(), 1);
    assert!(solver.assertions.is_empty());
    assert_eq!(solver.try_min(&x), Ok(0));
    assert_eq!(solver.try_max(&x), Ok(255));
    solver.set_timeout(Some(Duration::ZERO));
    SAT.set(0);
    assert_eq!(solver.read_bytes(&[vc(3)]), Some(vec![3]));
    assert_eq!(SAT.get(), 0);
    assert_eq!(solver.read_bytes(&bytes), None);
    assert_eq!(
        solver.failure(),
        Some(QueryError::Incomplete(Incomplete::Unknown))
    );
}

#[test]
fn arithmetic_identities_keep_symbolic_width_and_both_taints() {
    use crate::{solver::Solver, Value};
    let solver = Solver::default();
    let zero = Value::Concrete(0, 2);
    let one = Value::Concrete(1, 2);
    for width in [1, 8, 64, 128] {
        let v = Value::Symbolic(solver.bv(&format!("v{width}"), width), 1);
        for result in [
            v.add(&zero),
            zero.add(&v),
            v.sub(&zero),
            v.mul(&one),
            one.mul(&v),
            v.div(&one),
            zero.or(&v),
            v.or(&zero),
            v.xor(&zero),
            zero.xor(&v),
        ] {
            assert_eq!(result, v.with_taint(2));
        }
    }
}
