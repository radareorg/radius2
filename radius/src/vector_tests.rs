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
