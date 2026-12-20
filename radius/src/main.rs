use boolector::BV;
use clap::{App, Arg};
use colored::*;
use radius2::processor::Word;
use radius2::r2_api::hex_encode;
use radius2::radius::{Radius, RadiusOption, RunMode};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, process};

use radius2::state::StateStatus;
use radius2::value::{vc, Value};

use std::ascii::escape_default;
use std::collections::{HashMap, HashSet};
use std::str;

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

mod smt;

macro_rules! occurs {
    ($m:expr, $s:expr) => {
        $m.occurrences_of($s) > 0
    };
}

macro_rules! collect {
    ($m:expr, $s:expr) => {
        $m.values_of($s).unwrap_or_default().collect::<Vec<_>>()
    };
}

fn show(bytes: &[u8], quoted: bool) -> String {
    match (str::from_utf8(bytes), quoted) {
        (Ok(text), true) => format!("{text:?}"),
        (Ok(text), false) => text.to_owned(),
        (Err(_), _) => {
            let escaped: String = bytes
                .iter()
                .copied()
                .flat_map(escape_default)
                .map(char::from)
                .collect();
            if quoted {
                format!(r#""{escaped}""#)
            } else {
                escaped
            }
        }
    }
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct JsonOutput {
    pub symbols: HashMap<String, String>,
    pub stdout: String,
    pub stderr: String,
}

fn require_complete(state: &radius2::State, json: bool) {
    let Some(reason) = state.incomplete_reason() else {
        return;
    };
    let reason = match reason {
        radius2::Incomplete::Unknown => "solver_unknown",
        radius2::Incomplete::Limit => "enumeration_limit",
        radius2::Incomplete::Width(_) => "unsupported_width",
    };
    if json {
        println!(
            "{}",
            serde_json::json!({"status":"unknown", "reason":reason})
        );
    }
    eprintln!("radius2: incomplete execution ({reason})");
    process::exit(3);
}

fn main() {
    let matches = App::new("radius2")
        .global_settings(&[clap::AppSettings::ColoredHelp])
        .usage("radius2 [FLAGS] [OPTIONS] --path <path>\n    radius2 --solve < queries.smt2")
        .version(env!("CARGO_PKG_VERSION"))
        .author("Austin Emmitt (@alkalinesec) <alkali@alkalinesecurity.com>")
        .about("A symbolic execution tool using r2 and boolector")
        .arg(
            Arg::with_name("solve")
                .long("solve")
                .conflicts_with("path")
                .help("Solve QF_BV queries from stdin and print JSON results"),
        )
        .arg(
            Arg::with_name("solver_timeout")
                .long("solver-timeout-ms")
                .value_name("MS")
                .validator(|s| {
                    s.parse::<u64>()
                        .map(|_| ())
                        .map_err(|_| "expected unsigned milliseconds".to_owned())
                })
                .help("Timeout per SAT check in milliseconds (0 returns unknown immediately)"),
        )
        .arg(
            Arg::with_name("path")
                .short("p")
                .long("path")
                .takes_value(true)
                .required_unless("solve")
                .help("Path to the target binary"),
        )
        .arg(
            Arg::with_name("libs")
                .short("L")
                .long("libs")
                .takes_value(true)
                .multiple(true)
                .help("Load libraries from path"),
        )
        .arg(
            Arg::with_name("file")
                .short("f")
                .long("file")
                .value_names(&["PATH", "SYMBOL"])
                .multiple(true)
                .help("Add a symbolic file"),
        )
        .arg(
            Arg::with_name("json")
                .short("j")
                .long("json")
                .help("Output JSON"),
        )
        .arg(
            Arg::with_name("verbose")
                .short("v")
                .long("verbose")
                .help("Show verbose / debugging output"),
        )
        .arg(
            Arg::with_name("plugins")
                .long("plugins")
                .help("Load r2 plugins"),
        )
        .arg(
            Arg::with_name("lazy")
                .short("z")
                .long("lazy")
                .help("Evaluate symbolic PC values lazily"),
        )
        .arg(
            Arg::with_name("crash")
                .long("crash")
                .help("Execution stops on invalid memory access"),
        )
        .arg(
            Arg::with_name("noselfmodify")
                .short("N")
                .long("no-modify")
                .help("Disallow self-modifying code (faster sometimes)"),
        )
        .arg(
            Arg::with_name("nostrict")
                .long("no-strict")
                .help("Don't avoid invalid instructions and ESIL"),
        )
        .arg(
            Arg::with_name("no_sims")
                .long("no-sims")
                .help("Do not simulate imports"),
        )
        .arg(
            Arg::with_name("fuzz")
                .short("F")
                .long("fuzz")
                .takes_value(true)
                .help("Generate testcases and write to supplied dir"),
        )
        .arg(
            Arg::with_name("max")
                .long("max")
                .takes_value(true)
                .help("Maximum number of states to keep at a time"),
        )
        .arg(
            Arg::with_name("profile")
                .short("P")
                .long("profile")
                .help("Get performance and runtime information"),
        )
        .arg(
            Arg::with_name("color")
                .short("V")
                .long("color")
                .help("Use color output"),
        )
        .arg(
            Arg::with_name("stdin")
                .short("0")
                .long("stdin")
                .help("Use stdin for target program"),
        )
        .arg(
            Arg::with_name("stdout")
                .short("1")
                .long("stdout")
                .help("Show stdout output"),
        )
        .arg(
            Arg::with_name("stderr")
                .short("2")
                .long("stderr")
                .help("Show stderr output"),
        )
        .arg(
            Arg::with_name("ghidra")
                .short("G")
                .long("ghidra")
                .help("Use r2ghidra to translate pcode to ESIL"),
        )
        .arg(
            Arg::with_name("address")
                .short("a")
                .long("address")
                .takes_value(true)
                .help("Address to begin execution at"),
        )
        .arg(
            Arg::with_name("breakpoint")
                .short("b")
                .long("break")
                .takes_value(true)
                .multiple(true)
                .help("Breakpoint at some target address"),
        )
        .arg(
            Arg::with_name("break_strings")
                .short("B")
                .long("break-strings")
                .takes_value(true)
                .multiple(true)
                .help("Breakpoint code xrefs to strings"),
        )
        .arg(
            Arg::with_name("avoid")
                .short("x")
                .long("avoid")
                .takes_value(true)
                .multiple(true)
                .help("Avoid addresses"),
        )
        .arg(
            Arg::with_name("avoid_strings")
                .short("X")
                .long("avoid-strings")
                .takes_value(true)
                .multiple(true)
                .help("Avoid code xrefs to strings"),
        )
        .arg(
            Arg::with_name("merge")
                .short("m")
                .long("merge")
                .takes_value(true)
                .multiple(true)
                .help("Set address as a mergepoint"),
        )
        .arg(
            Arg::with_name("automerge")
                .short("M")
                .long("automerge")
                .help("Automatically merge states"),
        )
        .arg(
            Arg::with_name("merge_all")
                .short("K")
                .long("merge-all")
                .help("Merge all finished states"),
        )
        .arg(
            Arg::with_name("arg")
                .short("A")
                .long("arg")
                .takes_value(true)
                .multiple(true)
                .help("Argument for the target program"),
        )
        .arg(
            Arg::with_name("env")
                .long("env")
                .takes_value(true)
                .multiple(true)
                .help("Environment variable for the target program"),
        )
        .arg(
            Arg::with_name("symbol")
                .short("s")
                .long("symbol")
                .value_names(&["NAME", "BITS"])
                .multiple(true)
                .help("Create a symbolic value"),
        )
        .arg(
            Arg::with_name("set")
                .short("S")
                .long("set")
                .value_names(&["REG/ADDR", "VALUE", "BITS"])
                .multiple(true)
                .help("Set memory or register values"),
        )
        .arg(
            Arg::with_name("constrain")
                .short("c")
                .long("constrain")
                .value_names(&["SYMBOL", "EXPR"])
                .multiple(true)
                .help("Constrain symbol values with string or pattern"),
        )
        .arg(
            Arg::with_name("constrain_after")
                .short("C")
                .long("constrain-after") // post-constrain
                .value_names(&["SYMBOL", "EXPR"])
                .multiple(true)
                .help("Constrain symbol or file values after execution"),
        )
        .arg(
            Arg::with_name("include")
                .short("i")
                .long("include")
                .value_names(&["SYMBOL", "EXPR"])
                .multiple(true)
                .help("Assert symbol contains a string"),
        )
        .arg(
            Arg::with_name("not_include")
                .short("I")
                .long("not-include")
                .value_names(&["SYMBOL", "EXPR"])
                .multiple(true)
                .help("Assert symbol does not contain a string"),
        )
        .arg(
            Arg::with_name("hook")
                .short("H")
                .long("hook")
                .value_names(&["ADDR", "EXPR"])
                .multiple(true)
                .help("Hook the provided address with an ESIL expression"),
        )
        .arg(
            Arg::with_name("r2_command")
                .short("r")
                .long("r2-cmd")
                .value_names(&["CMD"])
                .multiple(true)
                .help("Run r2 command on launch"),
        )
        .arg(
            Arg::with_name("evaluate")
                .short("e")
                .long("eval")
                .value_names(&["ESIL"])
                .multiple(true)
                .help("Evaluate ESIL expression"),
        )
        .arg(
            Arg::with_name("evaluate_after")
                .short("E")
                .long("eval-after")
                .value_names(&["ESIL"])
                .multiple(true)
                .help("Evaluate ESIL expression after execution"),
        )
        .get_matches();

    let timeout = matches
        .value_of("solver_timeout")
        .map(|s| Duration::from_millis(s.parse().unwrap()));
    if matches.is_present("solve") {
        if let Err(message) = smt::run(timeout.unwrap_or(Duration::from_secs(10))) {
            eprintln!("radius2 --solve: {}", message);
            process::exit(2);
        }
        return;
    }

    let libpaths: Vec<&str> = collect!(matches, "libs");

    let debug = occurs!(matches, "verbose") || occurs!(matches, "color");
    let no_sims = occurs!(matches, "no_sims");
    let profile = occurs!(matches, "profile");
    let fuzz = occurs!(matches, "fuzz");
    let all_sims = !no_sims && libpaths.is_empty();
    let do_json = occurs!(matches, "json");
    let mut json_out = JsonOutput::default();

    let plugins = occurs!(matches, "plugins")
        || occurs!(matches, "ghidra")
        || matches
            .value_of("path")
            .unwrap_or_default()
            .starts_with("frida:"); // load plugins for r2frida

    let mut options = vec![
        RadiusOption::Debug(debug),
        RadiusOption::Lazy(occurs!(matches, "lazy")),
        RadiusOption::Strict(!occurs!(matches, "nostrict")),
        RadiusOption::SelfModify(!occurs!(matches, "noselfmodify")),
        RadiusOption::ColorOutput(occurs!(matches, "color")),
        RadiusOption::Permissions(occurs!(matches, "crash")),
        RadiusOption::AutoMerge(occurs!(matches, "automerge")),
        RadiusOption::Sims(!no_sims),
        RadiusOption::SimAll(all_sims),
        RadiusOption::LoadLibs(!libpaths.is_empty()),
        RadiusOption::LoadPlugins(plugins),
    ];

    if let Some(timeout) = timeout {
        options.push(RadiusOption::SolverTimeout(timeout));
    }

    for lib in libpaths {
        options.push(RadiusOption::LibPath(lib.to_owned()));
    }

    let threads: usize = 1;
    let start = Instant::now();

    let path = matches.value_of("path").unwrap_or("-");
    let dir = Path::new(matches.value_of("fuzz").unwrap_or("."));

    // just a guardrail cuz the error otherwise is vv unclear
    if path != "-" && !path.contains(':') && fs::metadata(path).is_err() {
        println!("'{}' not found", path);
        process::exit(1);
    }

    let mut radius = Radius::new_with_options(matches.value_of("path"), &options);

    if !dir.exists() {
        fs::create_dir(dir).unwrap();
    }

    let max_states = matches
        .value_of("max")
        .unwrap_or("256")
        .parse()
        .unwrap_or(256);

    // translate pcode to ESIL
    if occurs!(matches, "ghidra") {
        radius.cmd("pdgp").unwrap_or_default();
    }

    // execute provided r2 commands
    let cmds: Vec<&str> = collect!(matches, "r2_command");
    for cmd in cmds {
        if let (Ok(output), true) = (radius.cmd(cmd), occurs!(matches, "verbose")) {
            println!("{output}");
        }
    }

    // set breakpoints, avoids, and merges
    let mut bps: Vec<u64> = collect!(matches, "breakpoint")
        .iter()
        .map(|x| radius.get_address(x).unwrap())
        .collect();
    let mut avoid: Vec<u64> = collect!(matches, "avoid")
        .iter()
        .map(|x| radius.get_address(x).unwrap())
        .collect();
    let merges: Vec<u64> = collect!(matches, "merge")
        .iter()
        .map(|x| radius.get_address(x).unwrap())
        .collect();

    let mut analyzed = false;
    // get code references to strings and add them to the avoid list
    if occurs!(matches, "avoid_strings") {
        // need to analyze to get string refs
        radius.analyze(3);
        analyzed = true;
        for string in collect!(matches, "avoid_strings") {
            for location in radius.r2api.search_strings(string).unwrap() {
                avoid.extend(
                    radius
                        .r2api
                        .get_references(location)
                        .unwrap_or_default()
                        .iter()
                        .map(|x| x.from),
                );
            }
        }
    }

    // get code references to strings and add them to the breakpoints
    if occurs!(matches, "break_strings") {
        // need to analyze to get string refs
        if !analyzed {
            radius.analyze(3);
        }
        for string in collect!(matches, "break_strings") {
            for location in radius.r2api.search_strings(string).unwrap() {
                bps.extend(
                    radius
                        .r2api
                        .get_references(location)
                        .unwrap_or_default()
                        .iter()
                        .map(|x| x.from),
                );
            }
        }
    }

    for bp in bps {
        radius.breakpoint(bp);
    }

    radius.avoid(&avoid);

    for merge in merges {
        radius.mergepoint(merge);
    }

    let mut state = if let Some(address) = matches.value_of("address") {
        let addr = radius.get_address(address).unwrap_or(0);
        if path.starts_with("frida:") {
            radius.frida_state(addr)
        } else if path.starts_with("gdb:") || path.starts_with("dbg:") {
            radius.debug_state(addr, &[])
        } else {
            radius.call_state(addr)
        }
    } else {
        radius.entry_state()
    };

    // collect the symbol declarations
    let mut files: Vec<&str> = collect!(matches, "file");
    let mut symbol_names = vec![];
    let mut symbol_map = HashMap::new();
    let mut symbol_types = HashMap::new();
    let mut has_stdin = false;

    let symbols: Vec<&str> = collect!(matches, "symbol");
    for i in 0..matches.occurrences_of("symbol") as usize {
        let sym_name = symbols[2 * i];
        symbol_names.push(sym_name);
        let mut len = symbols[2 * i + 1];

        if len.ends_with('n') {
            len = &len[..len.len() - 1];
            symbol_types.insert(sym_name, "num");
        } else {
            symbol_types.insert(sym_name, "str");
        }

        // Let radare2 parse hexadecimal lengths and arithmetic expressions.
        let length = radius.get_address(len).unwrap_or(8) as u32;
        let sym_value = state.symbolic_value(sym_name, length);
        symbol_map.insert(sym_name, sym_value.as_bv().unwrap());
        state.context.insert(sym_name.to_owned(), vec![sym_value]);

        if sym_name.to_lowercase() == "stdin" {
            files.extend(vec!["0", sym_name]);
            has_stdin = true;
        }
    }

    let mut argvs: Vec<&str> = collect!(matches, "arg");
    let envs: Vec<&str> = collect!(matches, "env");
    let has_argv_env = !argvs.is_empty() || !envs.is_empty();

    // if theres no input, default argv[0] to first symbol
    let default_args = !has_argv_env && files.is_empty() && !has_stdin && !symbols.is_empty();

    if default_args || has_argv_env {
        if default_args {
            argvs = vec![path];
            argvs.extend_from_slice(&symbol_names);
        }

        let mut argv = vec![];
        let mut envv = vec![];

        for (t, args) in [argvs, envs].iter().enumerate() {
            for arg in args {
                let value = if let Some(sym) = symbol_map.get(arg) {
                    Value::Symbolic(sym.clone(), 0)
                } else {
                    // @ signs to prevent parsing as radius args
                    let narg = arg.strip_prefix('@').unwrap_or(arg);

                    let bytes: Vec<Value> = narg
                        .as_bytes()
                        .iter()
                        .map(|b| Value::Concrete(*b as u64, 0))
                        .collect();

                    state.memory.pack(&bytes)
                };

                if t == 0 {
                    argv.push(value);
                } else {
                    envv.push(value);
                }
            }
        }

        radius.set_argv_env(&mut state, &argv, &envv);
    }

    // collect the symbol constraints
    let cons: Vec<&str> = collect!(matches, "constrain");
    for i in 0..matches.occurrences_of("constrain") as usize {
        let bv = &symbol_map[cons[2 * i]];
        let constraint = cons[2 * i + 1];
        state.constrain_bytes_bv(bv, constraint.strip_prefix('@').unwrap_or(constraint));
    }

    // collect the ESIL hooks
    let hooks: Vec<&str> = collect!(matches, "hook");
    for i in 0..matches.occurrences_of("hook") as usize {
        if let Ok(addr) = radius.get_address(hooks[2 * i]) {
            radius.esil_hook(addr, hooks[2 * i + 1]);
        }
    }

    // collect the added files
    for i in 0..files.len() / 2usize {
        let file = files[2 * i];
        let name = files[2 * i + 1];
        if let Some(sym) = symbol_map.get(name) {
            let length = symbol_map[name].get_width() as usize;
            let value = Value::Symbolic(sym.clone(), 0);
            let bytes = state.unpack(&value, length / 8);
            if let Ok(fd) = files[2 * i].parse() {
                state.filesystem.fill(fd, &bytes);
            } else {
                state.filesystem.add_file(files[2 * i], &bytes);
            }
        } else {
            let content = files[2 * i + 1];
            if let Ok(fd) = file.parse() {
                state.fill_file_string(fd, content)
            } else {
                let bytes: Vec<Value> = content
                    .as_bytes()
                    .iter()
                    .map(|b| Value::Concrete(*b as u64, 0))
                    .collect();

                state.filesystem.add_file(file, &bytes);
            }
        }
    }

    // set provided address and register values
    let sets: Vec<&str> = collect!(matches, "set");
    for i in 0..matches.occurrences_of("set") as usize {
        // easiest way to interpret the stuff is just to use
        let ind = 3 * i;
        let mut length: u32 = sets[ind + 2].parse().unwrap();

        let raw = sets[ind + 1];
        let reference = raw.strip_prefix('&');
        let is_ref = reference.is_some();
        let valstr = reference.unwrap_or(raw);

        let lit = radius.processor.get_literal(valstr);
        let mut value = if let Some(Word::Literal(val)) = lit {
            val
        } else if let Some(bv) = symbol_map.get(valstr) {
            Value::Symbolic(bv.slice(length - 1, 0), 0)
        } else {
            // this is a real workaround of the system
            // i need a better place for these kinds of utils
            let bytes = valstr.as_bytes();
            let bv = BV::from_hex_str(
                state.solver.btor.clone(),
                hex_encode(bytes).as_str(),
                length,
            );

            Value::Symbolic(bv, 0)
        };

        if is_ref {
            let addr = state.memory_alloc(&Value::Concrete(length as u64 / 8, 0));
            state.memory_write_value(&addr, &value, length as usize / 8);
            value = addr;
            length = state.memory.bits as u32;
        }

        let lit = radius.processor.get_literal(sets[ind]);
        if let Some(Word::Literal(address)) = lit {
            state.memory_write_value(&address, &value, (length / 8) as usize);
        } else if let Some(Word::Register(index)) =
            radius.processor.get_register(&mut state, sets[ind])
        {
            state.registers.set_value(index, value);
        }
    }

    // collect the ESIL strings to evaluate
    let evals: Vec<&str> = collect!(matches, "evaluate");
    for eval in evals {
        radius.processor.parse_expression(&mut state, eval);
    }

    if profile {
        eprintln!("init time:\t{}", start.elapsed().as_micros());
    }
    // run the thing
    let run_start = Instant::now();

    require_complete(&state, do_json);
    if !fuzz {
        let result = if !occurs!(matches, "merge_all") {
            radius.run(state, threads)
        } else {
            let mut states = radius.run_all(state);
            let count = states.len();

            if !states.is_empty() {
                let mut end = states.remove(0);
                for _ in 1..count {
                    end.merge(&mut states.remove(0));
                }
                Some(end)
            } else {
                None
            }
        };

        if let Some(state) = radius.incomplete_states().first() {
            require_complete(state, do_json);
        }
        if profile {
            let usecs = run_start.elapsed().as_micros();
            let steps = radius.get_steps();
            eprintln!(
                "run time:\t{}\ninstructions:\t{}\ninstr/usec:\t{:0.6}",
                usecs,
                steps,
                (steps as f64 / usecs as f64)
            );
        }

        if let Some(mut end_state) = result {
            // collect the ESIL strings to evaluate after running
            let constraints: Vec<&str> = collect!(matches, "constrain_after");
            for i in 0..matches.occurrences_of("constrain_after") as usize {
                let name = constraints[2 * i];
                let con = constraints[2 * i + 1];

                let cons = con.strip_prefix('@').unwrap_or(con);

                if symbol_map.contains_key(name) {
                    let bv = &symbol_map[name];
                    end_state.constrain_bytes_bv(bv, cons);
                } else if files.contains(&name) {
                    end_state.constrain_file(name, cons);
                } else if let Ok(fd) = name.parse::<usize>() {
                    end_state.constrain_fd(fd, cons);
                } else if let Some(_reg) = end_state.registers.get_register(name) {
                    let val = radius.r2api.get_address(cons).unwrap();
                    end_state.assert(&end_state.registers.get_with_alias(name).eq(&vc(val)));
                } else if let Ok(addr) = radius.r2api.get_address(name) {
                    let mem = end_state.memory.read_value(addr, 4);
                    let val = radius.r2api.get_address(cons).unwrap();
                    end_state.assert(&mem.eq(&vc(val)));
                }
            }

            for inc in &["include", "not_include"] {
                let constraints: Vec<&str> = collect!(matches, inc);

                for i in 0..matches.occurrences_of(inc) as usize {
                    let name = constraints[2 * i];
                    let con = constraints[2 * i + 1];

                    let index = if files.contains(&name) {
                        end_state.search_file(name, con)
                    } else if let Ok(fd) = name.parse::<usize>() {
                        end_state.search_fd(fd, con)
                    } else {
                        vc(-1i64 as u64)
                    };

                    if *inc == "include" {
                        end_state.assert(&!index.eq(&vc(-1i64 as u64)));
                    } else {
                        end_state.assert(&index.eq(&vc(-1i64 as u64)));
                    }
                }
            }

            // collect the ESIL strings to evaluate after running
            let evals: Vec<&str> = collect!(matches, "evaluate_after");
            for eval in evals {
                radius.processor.parse_expression(&mut end_state, eval);
            }
            require_complete(&end_state, do_json);
            let solve_start = Instant::now();

            if !do_json {
                println!()
            };
            for symbol in symbol_names {
                let bv = end_state.translate(&symbol_map[symbol]).unwrap();
                if do_json {
                    let hex = end_state
                        .solver
                        .hex_solution(&bv)
                        .unwrap_or_else(|| "unsat".into());
                    require_complete(&end_state, do_json);
                    json_out.symbols.insert(symbol.to_owned(), hex);
                    continue;
                }
                let display = if symbol_types[symbol] == "str" {
                    end_state
                        .evaluate_bytes_bv(&bv)
                        .map(|bytes| show(&bytes, true))
                } else {
                    end_state
                        .solver
                        .hex_solution(&bv)
                        .map(|hex| format!("0x{hex}"))
                };
                require_complete(&end_state, do_json);
                match display {
                    Some(text) => println!("  {} : {}", symbol.green(), text),
                    None => println!("  {} : no satisfiable value", symbol.red()),
                }
            }
            if !do_json {
                println!()
            };

            if profile {
                eprintln!("solve time:\t{}", solve_start.elapsed().as_micros());
            }

            for (name, fd, color, destination) in [
                ("stdout", 1, Color::Blue, &mut json_out.stdout),
                ("stderr", 2, Color::Red, &mut json_out.stderr),
            ] {
                if occurs!(matches, name) {
                    let text = show(&end_state.dump_file_bytes(fd), false);
                    require_complete(&end_state, do_json);
                    if do_json {
                        *destination = text;
                    } else {
                        let head = "=".repeat(37).color(color);
                        let foot = "=".repeat(80).color(color);
                        println!("{head}{name}{head}\n{text}\n{foot}");
                    }
                }
            }
        }

        if do_json {
            println!("{}", serde_json::to_string(&json_out).unwrap_or_default());
        }
    } else {
        // TODO this is temporary until I integrate a real testcase gen mode in processor
        let mut pcs: HashMap<u64, usize> = HashMap::new();
        let mut states = VecDeque::new();
        let mut solutions: HashSet<Vec<u8>> = HashSet::new();
        states.push_back(state);

        let mut file_counts: HashMap<&str, usize> = HashMap::new();

        for symbol in symbol_map.keys() {
            file_counts.insert(symbol, 0);
        }

        while !states.is_empty() {
            let num_states = states.len();
            let mut s = states.pop_front().unwrap();
            let cpc = s.registers.get_pc().as_u64().unwrap();

            radius.processor.fetch_instruction(&mut s, cpc);
            let tn = radius.processor.instructions[&cpc].instruction.type_num;

            let new_states = radius.processor.run(s, RunMode::Step);
            if let Some(state) = radius.incomplete_states().first() {
                require_complete(state, do_json);
            }

            for mut new_state in new_states {
                let pc = new_state.registers.get_pc().as_u64().unwrap();
                let active = new_state.status == StateStatus::Active;
                if pcs.entry(pc).and_modify(|c| *c += 1).or_insert(1) > &mut 1 {
                    if active && num_states <= max_states {
                        states.push_back(new_state);
                    }
                    continue;
                }
                // after (conditional) calls and jumps
                if tn & 0xf == 1 || tn & 0xf == 4 {
                    for symbol in symbol_map.keys() {
                        let val = new_state.translate(&symbol_map[symbol]).unwrap();

                        let bytes = new_state.evaluate_bytes_bv(&val);
                        require_complete(&new_state, do_json);
                        if let Some(bytes) = bytes {
                            if !solutions.contains(&bytes) {
                                let c = file_counts[symbol];
                                let filename = &format!("{}{:04}", symbol, c);
                                fs::write(dir.join(filename), &bytes).unwrap();
                                file_counts.insert(symbol, c + 1);
                                solutions.insert(bytes);
                            }
                        }
                    }
                }
                if active {
                    states.push_front(new_state);
                }
            }
        }

        if profile {
            let usecs = run_start.elapsed().as_micros();
            let steps = radius.get_steps();
            eprintln!(
                "run time:\t{}\ninstructions:\t{}\ninstr/usec:\t{:0.6}\ngenerated:\t{}",
                usecs,
                steps,
                (steps as f64 / usecs as f64),
                file_counts.values().sum::<usize>()
            );
        }
    }

    if profile {
        eprintln!("total time:\t{}", start.elapsed().as_micros());
    }

    radius.close();
}

#[test]
fn cli_output_preserves_text_and_escapes_binary() {
    assert_eq!(show(b"hello\n", false), "hello\n");
    assert_eq!(show(b"hello\n", true), r#""hello\n""#);
    assert_eq!(show(&[255, 0], false), r"\xff\x00");
    assert_eq!(show(&[255, 0], true), r#""\xff\x00""#);
    let output = JsonOutput {
        stdout: show(&[255], false),
        ..Default::default()
    };
    assert_eq!(
        serde_json::to_value(output).unwrap(),
        serde_json::json!({
            "symbols": {}, "stdout": r"\xff", "stderr": ""
        })
    );
}
