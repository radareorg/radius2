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
