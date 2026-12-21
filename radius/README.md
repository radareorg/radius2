## radius2 - fast symbolic execution with r2

[![Linux](https://img.shields.io/badge/Linux-passing-brightgreen.svg)](https://github.com/radareorg/radius2/actions/workflows/rust.yml)
[![macOS](https://img.shields.io/badge/macOS-passing-brightgreen.svg)](https://github.com/radareorg/radius2/actions/workflows/rust.yml)
[![Windows](https://img.shields.io/badge/Windows-passing-brightgreen.svg)](https://github.com/radareorg/radius2/actions/workflows/rust.yml)

This repository is a continuation of the work from [@aemmitt-ns](https://github.com/aemmitt-ns/radius2) maintained by the [radareorg](https://github.com/radareorg) community.

<img border=0 src="./doc/images/radius2.png" alt="logo" align="left" width="200px">

**radius2** is a fast symbolic execution and taint analysis framework using *radare2* that is focused on covering many different architectures and executable formats. It also strives to be easy to use and has a CLI tool that makes some reversing tasks as easy as adding a symbolic value and setting a string to reach or avoid. Reversing challenges can be solved as easily as the example below. 

```console
$ radius2 -p ais3 -s flag 184 -X sorry
flag : "ais3{I_tak3_g00d_n0t3s}"
```

### Building

Install radare2 from git, then Radius2 can be installed from r2pm:

```console
$ r2pm -ci radius2
```

Or do it with `cargo install radius2` or include radius2 as a dependency using `radius2 = "1.0.27"`

To build this checkout with the maintained Boolector fork, run `cargo install --locked --path radius` from the workspace root. Linux and macOS builds use the included native sources. See the [solver maintenance guide](../vendor/README.md) for offline builds, tests and Windows requirements.

### Supported Architectures

- **x86**
- **amd64**
- **ARM**
- **AArch64**

### "Supported" Architectures

radius2 also "supports" **MIPS**, **PowerPC**, and **Gameboy** but they are almost entirely untested. Additionally radius2 supports execution of **cBPF** and **eBPF** programs.

radius2 can execute **Dalvik** bytecode only involving static methods and variables. 

Finally there is also a varying amount of support for **6502**, **8051**, **AVR**, **h8300**, **PIC**, **RISCV**, **SH-4**, **V810**, **V850**, **Xtensa**.

Also PCode can be translated to ESIL with r2ghidra with `pdgp` (currently broken, actually maybe fixed now) so potentially more archs could be supported that way.

### Example

```rust
use radius2::{Radius, Value};

fn main() {
    let mut radius = Radius::new("tests/r100");
    let mut state = radius.call_state(0x004006fd);
    let addr: u64 = 0x100000;
    let flag_val = state.symbolic_value("flag", 12 * 8);
    state.memory_write_value(&Value::Concrete(addr, 0), &flag_val, 12);
    state.registers.set("rdi", state.concrete_value(addr, 64));

    radius.breakpoint(0x004007a1);
    radius.avoid(&[0x00400790]);
    let mut new_state = radius.run(state, 1).unwrap();
    let flag = new_state.evaluate_string(&flag_val).unwrap();
    println!("FLAG: {}", flag);
    assert_eq!(flag, "Code_Talkers");
}
```

### State copies

Cloning a state shares register metadata and memory pages until mutation.
Register values remain independent. The first memory write copies the page
table and the affected pages. Use `state.duplicate()` for an independent
solver. It can still share concrete pages.

Code using `Registers::get`, `Registers::set`, `Memory::read` and
`Memory::write` needs no changes. Code that names the public field types
should use `shared::Shared<T>` for `Registers::{aliases, regs, indexes}`
and `memory::Pages` for `Memory::mem`. The latter stores shared vectors.
Use `.into()` when assigning an owned collection to a shared field.
The `mem.insert(address, values)` helper accepts an owned vector.

### Solver outcomes

Use `RadiusOption::SolverTimeout(Duration::from_millis(500))` to set a
per-check timeout for new states. Call `state.solver.set_timeout(None)`
to disable the timeout on a shared solver. After `run` or `run_all`, inspect
`radius.incomplete_states()` for diagnostic snapshots from the latest run.
They can be partway through an instruction. Retry from a saved initial
state. Only `StateStatus::Unsat` certifies infeasibility.

Use `solver.check()` or `solver.check_with(&condition)` for the three
outcomes `Sat`, `Unsat` and `Unknown`. Prefer `try_min` and `try_max` over
the legacy scalar methods, which return zero and record failures in
`solver.failure()`. Use `solver.enumerate(&bits)` to check completeness
before using a list of values. Enumeration leaves constraints unchanged.
Call `solver.assert_in(&bits, &values)` to explicitly restrict a path.
Scalar queries require at most 64 bits. For wider terms use `model` or
`solution_bytes`. Select a slice explicitly when only some bits are needed.

### radius2 CLI tool

radius2 can also be installed from crates.io and easily included in packages. radius2 also has a CLI tool that can be installed with `cargo install radius2`

```
radius2 1.2.0
Austin Emmitt (@alkalinesec) <alkali@alkalinesecurity.com>
A symbolic execution tool using r2 and boolector

USAGE:
    radius2 [FLAGS] [OPTIONS] --path <path>
    radius2 --solve < queries.smt2

FLAGS:
    -M, --automerge    Automatically merge states
    -V, --color        Use color output
        --crash        Execution stops on invalid memory access
    -G, --ghidra       Use r2ghidra to translate pcode to ESIL
    -h, --help         Prints help information
    -j, --json         Output JSON
    -z, --lazy         Evaluate symbolic PC values lazily
    -K, --merge-all    Merge all finished states
        --no-sims      Do not simulate imports
    -N, --no-modify    Disallow self-modifying code (faster sometimes)
        --no-strict    Don't avoid invalid instructions and ESIL
        --plugins      Load r2 plugins
    -P, --profile      Get performance and runtime information
        --solve        Solve QF_BV queries from stdin and print JSON results
    -2, --stderr       Show stderr output
    -0, --stdin        Use stdin for target program
    -1, --stdout       Show stdout output
        --version      Prints version information
    -v, --verbose      Show verbose / debugging output

OPTIONS:
    -a, --address <address>                   Address to begin execution at
    -A, --arg <arg>...                        Argument for the target program
    -x, --avoid <avoid>...                    Avoid addresses
    -X, --avoid-strings <avoid_strings>...    Avoid code xrefs to strings
    -B, --break-strings <break_strings>...    Breakpoint code xrefs to strings
    -b, --break <breakpoint>...               Breakpoint at some target address
    -c, --constrain <SYMBOL> <EXPR>           Constrain symbol values with string or pattern
    -C, --constrain-after <SYMBOL> <EXPR>     Constrain symbol or file values after execution
        --env <env>...                        Environment variable for the target program
    -e, --eval <ESIL>...                      Evaluate ESIL expression
    -E, --eval-after <ESIL>...                Evaluate ESIL expression after execution
    -f, --file <PATH> <SYMBOL>                Add a symbolic file
    -F, --fuzz <fuzz>                         Generate testcases and write to supplied dir
    -H, --hook <ADDR> <EXPR>                  Hook the provided address with an ESIL expression
    -i, --include <SYMBOL> <EXPR>             Assert symbol contains a string
    -L, --libs <libs>...                      Load libraries from path
        --max <max>                           Maximum number of states to keep at a time
    -m, --merge <merge>...                    Set address as a mergepoint
    -I, --not-include <SYMBOL> <EXPR>         Assert symbol does not contain a string
    -p, --path <path>                         Path to the target binary
    -r, --r2-cmd <CMD>...                     Run r2 command on launch
    -S, --set <REG/ADDR> <VALUE> <BITS>       Set memory or register values
        --solver-timeout-ms <MS>              Timeout per SAT check in milliseconds (0 returns unknown immediately)
    -s, --symbol <NAME> <BITS>                Create a symbolic value
```

This tool can be used to solve the same `r100` crackme as above like 

```
$ radius2 -p tests/r100 -a 0x4006fd -x 0x400790 -s flag 96 -S A0 0x100000 64 -S 0x100000 flag 96
  flag : "Code_Talkers"
```
Or even more quickly with strings using 

```
$ radius2 -p tests/r100 -s stdin 96 -X Incorrect
  stdin : "Code_Talkers"
```
