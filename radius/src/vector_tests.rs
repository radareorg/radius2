use crate::{vc, Incomplete, Radius};

#[test]
fn unknown_operands_stop_only_executed_paths() {
    let mut r = Radius::new("../tests/hello");
    let mut s = r.entry_state();
    r.processor
        .parse_expression(&mut s, "0,?{,bad_token,},42,rax,=");
    assert_eq!(s.registers.get("rax"), vc(42));
    assert_eq!(s.incomplete_reason(), None);
    r.processor.parse_expression(&mut s, "bad_token,rax,=");
    assert_eq!(s.incomplete_reason(), Some(Incomplete::UnsupportedEsil));
    assert_eq!(s.registers.get("rax"), vc(42));
}

#[test]
fn vector_views_share_storage_and_preserve_unwritten_bits() {
    use crate::Value;
    let mut r = Radius::new("../tests/hello");
    let mut s = r.entry_state();
    let high = s.bv("upper", 384);
    let low = s.bvv(0x55, 64).concat(&s.bvv(42, 64));
    s.registers
        .set("zmm0", Value::Symbolic(high.concat(&low), 1));
    assert_eq!(s.registers.get("xmm0l").as_u64(), Some(42));
    assert_eq!(s.registers.get("xmm0h").as_u64(), Some(0x55));
    s.registers.set("xmm0l", Value::Concrete(9, 2));
    let full = s.registers.get("zmm0");
    assert_eq!(full.get_taint(), 3);
    assert_eq!(full.slice(63, 0).as_u64(), Some(9));
    s.registers.set("xmm0", vc(23));
    assert_eq!(s.registers.get("ymm0").slice(127, 64).as_u64(), Some(0));
    let top = s.registers.get("zmm0").slice(511, 128).as_bv().unwrap();
    assert_eq!(
        s.solver
            .check_with(&Value::Symbolic(top._eq(&high).not(), 0)),
        crate::SolverResult::Unsat
    );
    s.registers.set("mm0", vc(81));
    assert_eq!(s.registers.get("st0").as_u64(), Some(81));
    s.registers.set("rax", vc(u64::MAX));
    s.registers.set("eax", vc(3));
    assert_eq!(s.registers.get("rax").as_u64(), Some(3));
}

#[test]
fn indexed_vector_operands_and_avx_upper_clears() {
    let mut r = Radius::new("../tests/hello");
    let mut s = r.entry_state();
    for (name, lanes) in [("mm", 1), ("xmm", 2), ("ymm", 4), ("zmm", 8)] {
        for lane in 0..lanes {
            let a = format!("{name}0[{lane}]");
            let b = format!("{name}1[{lane}]");
            r.processor
                .parse_expression(&mut s, &format!("0x55,{a},=,0xaa,{b},=,{b},{a},^,{a},="));
            assert_eq!(s.incomplete_reason(), None);
            assert_eq!(s.registers.get(&a).as_u64(), Some(255));
        }
    }
    r.processor
        .parse_expression(&mut s, "0,zmm0[4],=,0,zmm0[5],=,0,zmm0[6],=,0,zmm0[7],=");
    assert_eq!(s.registers.get("zmm0").slice(255, 192).as_u64(), Some(255));
    assert_eq!(s.registers.get("zmm0").slice(511, 448).as_u64(), Some(0));
    r.processor.parse_expression(&mut s, "1,xmm0[2],=");
    assert_eq!(s.incomplete_reason(), Some(Incomplete::UnsupportedEsil));
}

#[test]
fn wide_register_io_round_trip() {
    let mut r = Radius::new("../tests/hello");
    let input = "f0123456789abcde".repeat(8);
    r.r2api.cmd(&format!("aer zmm0=0x{input}")).unwrap();
    let mut s = r.init_state();
    let z = s.registers.get("zmm0").as_bv().unwrap();
    assert_eq!(s.solver.hex_solution(&z), Some(input.clone()));
    let high = s.bv("lane", 64);
    s.assert_bv(&high._eq(&s.bvv(0xffeeddcc, 64)));
    s.registers.set("zmm0[7]", crate::Value::Symbolic(high, 0));
    s.apply();
    assert_eq!(s.incomplete_reason(), None);
    let read = r.r2api.cmd("aer zmm0").unwrap();
    assert_eq!(read.trim(), format!("0x00000000ffeeddcc{}", &input[16..]));
}

#[test]
fn wide_bounds_and_enumeration_distinguish_high_bits() {
    use crate::{solver::Solver, WideValue};
    let mut s = Solver::new(2);
    let x = s.bv("wide_input", 129);
    let low = WideValue::from_be_bytes(129, &[7]).unwrap();
    let mut bytes = [0; 17];
    bytes[0] = 1;
    bytes[16] = 7;
    let high = WideValue::from_be_bytes(129, &bytes).unwrap();
    s.assert_bv(
        &x._eq(&s.wide_constant(&low))
            .or(&x._eq(&s.wide_constant(&high))),
    );
    assert_eq!(s.try_min_wide(&x), Ok(low.clone()));
    assert_eq!(s.try_max_wide(&x), Ok(high.clone()));
    let results = s.enumerate_wide(&x);
    assert_eq!(results.incomplete, None);
    assert_eq!(results.values.len(), 2);
    assert!(results.values.contains(&low) && results.values.contains(&high));
    s.eval_max = 1;
    assert_eq!(s.enumerate_wide(&x).incomplete, Some(Incomplete::Limit));
    s.set_timeout(Some(std::time::Duration::ZERO));
    assert_eq!(
        s.try_min_wide(&x),
        Err(crate::QueryError::Incomplete(Incomplete::Unknown))
    );
}

fn decoded(s: &mut crate::State, hex: &str) -> crate::r2_api::Instruction {
    let output = s.r2api.cmd(&format!("aoj 1 @x:{hex}")).unwrap();
    serde_json::from_str::<Vec<crate::r2_api::Instruction>>(&output)
        .unwrap()
        .remove(0)
}

fn execute(r: &Radius, s: &mut crate::State, hex: &str) {
    let op = decoded(s, hex);
    let words = r.processor.tokenize(s, &op.esil);
    r.processor.execute(s, &op, &Default::default(), &words);
    assert_eq!(s.incomplete_reason(), None, "{}", op.disasm);
}

#[test]
fn decoded_x86_packed_integer_results_match_native_lanes() {
    let mut r = Radius::new("../tests/hello");
    let mut s = r.init_state();
    for i in 0..8 {
        s.registers
            .set(&format!("zmm0[{i}]"), vc(0x80000000ffffffff));
        s.registers
            .set(&format!("zmm1[{i}]"), vc(0x0000000100000002));
    }
    execute(&r, &mut s, "660ffec1"); // paddd xmm0, xmm1
    for i in 0..2 {
        assert_eq!(
            s.registers.get(&format!("xmm0[{i}]")).as_u64(),
            Some(0x8000000100000001)
        );
    }
    assert_eq!(
        s.registers.get("zmm0[2]").as_u64(),
        Some(0x80000000ffffffff)
    );
    execute(&r, &mut s, "c5fdefc1"); // vpxor ymm0, ymm0, ymm1
    assert_eq!(
        s.registers.get("ymm0[0]").as_u64(),
        Some(0x8000000000000003)
    );
    assert_eq!(s.registers.get("zmm0[4]").as_u64(), Some(0));
    s.registers.set("mm0", vc(23));
    s.registers.set("mm1", vc(42));
    execute(&r, &mut s, "0fefc1");
    assert_eq!(s.registers.get("mm0").as_u64(), Some(23 ^ 42));
}

#[test]
fn avx512_mask_selects_each_dword() {
    let mut r = Radius::new("../tests/hello");
    let mut s = r.init_state();
    let mask = s.bv("lane_mask", 64);
    s.registers
        .set("k1", crate::Value::Symbolic(mask.clone(), 0));
    for (hex, zero) in [("62f17d49fec1", false), ("62f17dc9fec1", true)] {
        for i in 0..8 {
            s.registers
                .set(&format!("zmm0[{i}]"), vc(0xffffffffffffffff));
            s.registers
                .set(&format!("zmm1[{i}]"), vc(0x0000000300000002));
        }
        execute(&r, &mut s, hex);
        for m in [0x5555, 0xaaaa] {
            s.solver.push();
            s.assert_bv(&mask._eq(&s.bvv(m, 64)));
            let off = if zero { 0 } else { u32::MAX as u64 };
            let expected = if m == 0x5555 {
                (off << 32) | 1
            } else {
                (2 << 32) | off
            };
            for i in 0..8 {
                assert_eq!(
                    s.solver
                        .eval_to_u64(&s.registers.get(&format!("zmm0[{i}]"))),
                    Some(expected)
                );
            }
            s.solver.pop();
        }
    }
}

#[test]
fn neon_add_wraps_each_byte() {
    let mut r = Radius::new("../tests/hello");
    r.r2api.cmd("e asm.arch=arm;e asm.bits=64").unwrap();
    r.r2api.info.bin.arch = "arm".into();
    let mut s = r.init_state();
    for suffix in ["l", "h"] {
        s.registers
            .set(&format!("v1{suffix}"), vc(0xfeff017f80fffeff));
        s.registers
            .set(&format!("v2{suffix}"), vc(0x0102ff0102010102));
    }
    execute(&r, &mut s, "2084224e");
    for name in ["q0l", "q0h"] {
        assert_eq!(s.registers.get(name).as_u64(), Some(0xff0100808200ff01));
    }
}

fn pair(a: f32, b: f32) -> u64 {
    u64::from(a.to_bits()) | (u64::from(b.to_bits()) << 32)
}

#[test]
fn packed_float_legacy_avx_and_masked_results() {
    let mut r = Radius::new("../tests/hello");
    let mut s = r.init_state();
    for i in 0..8 {
        s.registers.set(&format!("zmm0[{i}]"), vc(pair(1., -0.5)));
        s.registers.set(&format!("zmm1[{i}]"), vc(pair(2., 0.25)));
    }
    execute(&r, &mut s, "0f58c1");
    assert_eq!(s.registers.get("xmm0h").as_u64(), Some(pair(3., -0.25)));
    assert_eq!(s.registers.get("ymm0[2]").as_u64(), Some(pair(1., -0.5)));
    execute(&r, &mut s, "c5fc58c1");
    assert_eq!(s.registers.get("ymm0[0]").as_u64(), Some(pair(5., 0.)));
    assert_eq!(s.registers.get("ymm0[3]").as_u64(), Some(pair(3., -0.25)));
    assert_eq!(s.registers.get("zmm0[7]").as_u64(), Some(0));
    s.registers.set("k1", vc(0x5555));
    execute(&r, &mut s, "62f17cc958c1");
    assert_eq!(s.registers.get("zmm0[0]").as_u64(), Some(pair(7., 0.)));
    assert_eq!(s.registers.get("zmm0[7]").as_u64(), Some(pair(2., 0.)));
}

#[test]
fn neon_float_and_symbolic_sse_rounding() {
    let mut r = Radius::new("../tests/hello");
    let mut s = r.init_state();
    let x = s.bv("single", 32);
    let lhs = s.bvv(0, 32).concat(&x);
    s.registers.set("xmm0l", crate::Value::Symbolic(lhs, 0));
    s.registers.set("xmm1l", vc(pair(2f32.powi(-24), 0.)));
    s.registers.set("mxcsr", vc(2 << 13));
    execute(&r, &mut s, "0f58c1");
    assert!(s.solver.assertions.is_empty());
    s.assert_bv(&x._eq(&s.bvv(0x3f800000, 32)));
    assert_eq!(
        s.solver.eval_to_u64(&s.registers.get("xmm0l")),
        Some(0x3f800001)
    );
    r.r2api.cmd("e asm.arch=arm;e asm.bits=64").unwrap();
    r.r2api.info.bin.arch = "arm".into();
    let mut s = r.init_state();
    for suffix in ["l", "h"] {
        s.registers.set(&format!("v1{suffix}"), vc(pair(2., -3.)));
        s.registers.set(&format!("v2{suffix}"), vc(pair(4., 0.5)));
    }
    execute(&r, &mut s, "20d4224e");
    for name in ["v0l", "v0h"] {
        assert_eq!(s.registers.get(name).as_u64(), Some(pair(6., -2.5)));
    }
}
