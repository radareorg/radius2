use crate::{solver::Solver, vc, Radius};
use std::{cell::Cell, hint::black_box, time::Instant};

thread_local! {
    pub static SAT: Cell<usize> = const { Cell::new(0) };
    pub static PEAK: Cell<usize> = const { Cell::new(0) };
    static COPIES: Cell<usize> = const { Cell::new(0) };
}

pub struct CountCopy;
impl Clone for CountCopy {
    fn clone(&self) -> Self {
        COPIES.update(|n| n + 1);
        Self
    }
}

fn measure(name: &str, mut work: impl FnMut()) {
    work();
    let mut samples = [0; 11];
    let mut previous = None;
    for elapsed in &mut samples {
        SAT.set(0);
        COPIES.set(0);
        PEAK.set(0);
        let start = Instant::now();
        work();
        *elapsed = start.elapsed().as_micros();
        let counts = (SAT.get(), COPIES.get(), PEAK.get());
        if let Some(expected) = previous.replace(counts) {
            assert_eq!(counts, expected);
        }
    }
    samples.sort_unstable();
    println!(
        "{name}: {} us (SAT, clones, peak queue) {:?}",
        samples[5],
        previous.unwrap()
    );
}

#[test]
#[ignore = "release performance measurements"]
fn baseline() {
    let mut radius = Radius::new("../tests/hello");
    let mut state = radius.call_state(0x1149);
    measure("hello x20", || {
        for _ in 0..20 {
            let mut end = radius.run_until(state.clone(), 0x1163, &[]).unwrap();
            assert_eq!(end.registers.get_pc().as_u64(), Some(0x1163));
            assert_eq!(
                end.filesystem.dump(1),
                crate::value::byte_values("hello\n\n")
            );
            assert!(radius.incomplete_states().is_empty());
        }
    });
    measure("registers x50000", || {
        let regs = &mut state.registers;
        for i in 0..50000 {
            regs.set_with_alias("A0", vc(black_box(i)));
            regs.set_with_alias("rax", vc(i));
            assert_eq!(regs.get("eax").as_u64(), Some(i));
            assert_eq!(regs.get_with_alias("A0").as_u64(), Some(i));
        }
    });
    for page in 0..64 {
        state
            .memory
            .mem
            .insert(0x100000 + page * 4096, vec![vc(page); 256]);
    }
    measure("duplicate x10", || {
        for _ in 0..10 {
            let copy = black_box(state.duplicate());
            assert_eq!(copy.memory.mem, state.memory.mem);
        }
    });
    let mut solver = Solver::default();
    let x = solver.bv("input", 16);
    solver.assert_bv(&x._eq(&solver.bvv(42, 16)));
    measure("arithmetic x128", || {
        for i in 0..128 {
            let sum = x.add(&solver.bvv(i, 16));
            assert_eq!(solver.evaluate(&sum), Some(vc(i + 42)));
        }
    });
}
