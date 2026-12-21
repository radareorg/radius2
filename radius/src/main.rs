use boolector::BV;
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

mod cli;
mod smt;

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
        radius2::Incomplete::UnsupportedEsil => "unsupported_esil",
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

fn usage_error(message: &str) -> ! {
    eprintln!(
        "error: {message}\n\n{}\n\nFor more information try --help",
        cli::USAGE
    );
    process::exit(1)
}

fn main() {
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .unwrap_or_else(|_| usage_error("arguments must be valid UTF-8"))
        })
        .collect();
    let matches =
        cli::Args::parse(args.iter().map(String::as_str)).unwrap_or_else(|err| usage_error(&err));
    if matches.has("help") {
        return cli::help();
    }
    if matches.has("version") {
        println!("{}", cli::VERSION);
        return;
    }
    let timeout = matches.timeout;
    if matches.has("solve") {
        if let Err(message) = smt::run(timeout.unwrap_or(Duration::from_secs(10))) {
            eprintln!("radius2 --solve: {}", message);
            process::exit(2);
        }
        return;
    }

    if let Err(message) = run(&matches) {
        eprintln!("radius2: {message}");
        process::exit(1);
    }
}

fn run(matches: &cli::Args<'_>) -> Result<(), Box<dyn std::error::Error>> {
    let timeout = matches.timeout;
    let libpaths = matches.values("libs");

    let debug = matches.has("verbose") || matches.has("color");
    let no_sims = matches.has("no-sims");
    let profile = matches.has("profile");
    let fuzz = matches.has("fuzz");
    let all_sims = !no_sims && libpaths.is_empty();
    let do_json = matches.has("json");
    let mut json_out = JsonOutput::default();

    let plugins = matches.has("plugins")
        || matches.has("ghidra")
        || matches
            .value("path")
            .unwrap_or_default()
            .starts_with("frida:"); // load plugins for r2frida

    let mut options = vec![
        RadiusOption::Debug(debug),
        RadiusOption::Lazy(matches.has("lazy")),
        RadiusOption::Strict(!matches.has("no-strict")),
        RadiusOption::SelfModify(!matches.has("no-modify")),
        RadiusOption::ColorOutput(matches.has("color")),
        RadiusOption::Permissions(matches.has("crash")),
        RadiusOption::AutoMerge(matches.has("automerge")),
        RadiusOption::Sims(!no_sims),
        RadiusOption::SimAll(all_sims),
        RadiusOption::LoadLibs(!libpaths.is_empty()),
        RadiusOption::LoadPlugins(plugins),
    ];

    if let Some(timeout) = timeout {
        options.push(RadiusOption::SolverTimeout(timeout));
    }

    for &lib in libpaths {
        options.push(RadiusOption::LibPath(lib.to_owned()));
    }

    let threads: usize = 1;
    let start = Instant::now();

    let path = matches.value("path").unwrap_or("-");
    let dir = Path::new(matches.value("fuzz").unwrap_or("."));

    // just a guardrail cuz the error otherwise is vv unclear
    if path != "-" && !path.contains(':') && fs::metadata(path).is_err() {
        println!("'{}' not found", path);
        process::exit(1);
    }

    let mut radius = Radius::try_new_with_options(matches.value("path"), &options)?;

    if !dir.exists() {
        fs::create_dir(dir)?;
    }

    let max_states = matches.value("max").unwrap_or("256").parse().unwrap_or(256);

    // translate pcode to ESIL
    if matches.has("ghidra") {
        radius.cmd("pdgp").unwrap_or_default();
    }

    // execute provided r2 commands
    for &cmd in matches.values("r2-cmd") {
        if let (Ok(output), true) = (radius.cmd(cmd), matches.has("verbose")) {
            println!("{output}");
        }
    }

    // set breakpoints, avoids, and merges
    let mut addresses = |key| {
        matches
            .values(key)
            .iter()
            .map(|x| radius.get_address(x))
            .collect::<Result<Vec<_>, _>>()
    };
    let mut bps = addresses("break")?;
    let mut avoid = addresses("avoid")?;
    let merges = addresses("merge")?;

    let mut analyzed = false;
    // get code references to strings and add them to the avoid list
    if matches.has("avoid-strings") {
        // need to analyze to get string refs
        radius.analyze(3);
        analyzed = true;
        for &string in matches.values("avoid-strings") {
            for location in radius.r2api.search_strings(string)? {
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
    if matches.has("break-strings") {
        // need to analyze to get string refs
        if !analyzed {
            radius.analyze(3);
        }
        for &string in matches.values("break-strings") {
            for location in radius.r2api.search_strings(string)? {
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

    let mut state = if let Some(address) = matches.value("address") {
        let addr = radius.get_address(address)?;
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
    let mut files = matches.values("file").to_vec();
    let mut symbol_names = vec![];
    let mut symbol_map = HashMap::new();
    let mut symbol_types = HashMap::new();
    let mut has_stdin = false;

    for &[sym_name, mut len] in matches.values("symbol").as_chunks::<2>().0 {
        symbol_names.push(sym_name);
        if len.ends_with('n') {
            len = &len[..len.len() - 1];
            symbol_types.insert(sym_name, "num");
        } else {
            symbol_types.insert(sym_name, "str");
        }

        // Let radare2 parse hexadecimal lengths and arithmetic expressions.
        let bits = radius.get_address(len)?;
        if bits == 0 || bits > u64::from(u32::MAX) {
            return Err(format!("invalid bit width {len} for {sym_name}").into());
        }
        if symbol_map.contains_key(sym_name) {
            return Err(format!("duplicate symbol {sym_name}").into());
        }
        let bv = state.bv(sym_name, bits as u32);
        state
            .context
            .insert(sym_name.to_owned(), vec![Value::Symbolic(bv.clone(), 0)]);
        symbol_map.insert(sym_name, bv);

        if sym_name.eq_ignore_ascii_case("stdin") {
            files.extend(["0", sym_name]);
            has_stdin = true;
        }
    }

    let mut argvs = matches.values("arg").to_vec();
    let envs = matches.values("env");
    let has_argv_env = !argvs.is_empty() || !envs.is_empty();

    // if theres no input, default argv[0] to first symbol
    let default_args = !has_argv_env && files.is_empty() && !has_stdin && !symbol_names.is_empty();

    if default_args || has_argv_env {
        if default_args {
            argvs = vec![path];
            argvs.extend_from_slice(&symbol_names);
        }

        let mut argv = vec![];
        let mut envv = vec![];

        for (t, args) in [argvs.as_slice(), envs].iter().copied().enumerate() {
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
    for &[name, constraint] in matches.values("constrain").as_chunks::<2>().0 {
        let bv = symbol_map
            .get(name)
            .ok_or_else(|| format!("unknown symbol {name}"))?;
        state.constrain_bytes_bv(bv, constraint.strip_prefix('@').unwrap_or(constraint));
    }

    for &[address, expression] in matches.values("hook").as_chunks::<2>().0 {
        if let Ok(addr) = radius.get_address(address) {
            radius.esil_hook(addr, expression);
        }
    }

    for &[file, name] in files.as_chunks::<2>().0 {
        if let Some(sym) = symbol_map.get(name) {
            let length = sym.get_width() as usize;
            let value = Value::Symbolic(sym.clone(), 0);
            let bytes = state.unpack(&value, length / 8);
            if let Ok(fd) = file.parse() {
                state.filesystem.fill(fd, &bytes);
            } else {
                state.filesystem.add_file(file, &bytes);
            }
        } else {
            let content = name;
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
    for &[target, raw, bits] in matches.values("set").as_chunks::<3>().0 {
        let mut length: u32 = bits
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .unwrap_or_else(|| usage_error("--set expects a positive bit width"));
        let reference = raw.strip_prefix('&');
        let is_ref = reference.is_some();
        let valstr = reference.unwrap_or(raw);

        let lit = radius.processor.get_literal(valstr);
        let mut value = if let Some(Word::Literal(val)) = lit {
            val
        } else if let Some(bv) = symbol_map.get(valstr) {
            state.solver.to_sym(&Value::Symbolic(bv.clone(), 0), length)
        } else {
            let bytes = valstr.as_bytes();
            let Some(first) = bytes.first() else {
                return Err("--set expects a nonempty value".into());
            };
            let needed = bytes.len() * 8 - first.leading_zeros() as usize;
            if needed > length as usize {
                return Err(format!("--set value does not fit {length} bits").into());
            }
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

        let lit = radius.processor.get_literal(target);
        if let Some(Word::Literal(address)) = lit {
            state.memory_write_value(&address, &value, (length / 8) as usize);
        } else if let Some(Word::Register(index)) =
            radius.processor.get_register(&mut state, target)
        {
            state.registers.set_value(index, value);
        }
    }

    // collect the ESIL strings to evaluate
    for &eval in matches.values("eval") {
        radius.processor.parse_expression(&mut state, eval);
    }

    if profile {
        eprintln!("init time:\t{}", start.elapsed().as_micros());
    }
    // run the thing
    let run_start = Instant::now();

    require_complete(&state, do_json);
    if !fuzz {
        let result = if !matches.has("merge-all") {
            radius.run(state, threads)
        } else {
            radius
                .run_all(state)
                .into_iter()
                .reduce(|mut end, mut other| {
                    end.merge(&mut other);
                    end
                })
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
            for &[name, con] in matches.values("constrain-after").as_chunks::<2>().0 {
                let cons = con.strip_prefix('@').unwrap_or(con);

                if let Some(bv) = symbol_map.get(name) {
                    end_state.constrain_bytes_bv(bv, cons);
                } else if files.contains(&name) {
                    end_state.constrain_file(name, cons);
                } else if let Ok(fd) = name.parse::<usize>() {
                    end_state.constrain_fd(fd, cons);
                } else if let Some(_reg) = end_state.registers.get_register(name) {
                    let val = radius.r2api.get_address(cons)?;
                    end_state.assert(&end_state.registers.get_with_alias(name).eq(&vc(val)));
                } else if let Ok(addr) = radius.r2api.get_address(name) {
                    let mem = end_state.memory.read_value(addr, 4);
                    let val = radius.r2api.get_address(cons)?;
                    end_state.assert(&mem.eq(&vc(val)));
                }
            }

            for inc in &["include", "not-include"] {
                for &[name, con] in matches.values(inc).as_chunks::<2>().0 {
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
            for &eval in matches.values("eval-after") {
                radius.processor.parse_expression(&mut end_state, eval);
            }
            require_complete(&end_state, do_json);
            let solve_start = Instant::now();

            if !do_json {
                println!()
            };
            for symbol in symbol_names {
                let bv = end_state
                    .translate(&symbol_map[symbol])
                    .ok_or_else(|| format!("cannot translate symbol {symbol}"))?;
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
                if matches.has(name) {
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

        while let Some(mut s) = states.pop_front() {
            let num_states = states.len() + 1;
            let cpc = s
                .registers
                .get_pc()
                .as_u64()
                .ok_or("expected a concrete program counter")?;

            radius.processor.fetch_instruction(&mut s, cpc);
            let tn = radius.processor.instructions[&cpc].instruction.type_num;

            let new_states = radius.processor.run(s, RunMode::Step);
            if let Some(state) = radius.incomplete_states().first() {
                require_complete(state, do_json);
            }

            for mut new_state in new_states {
                let pc = new_state
                    .registers
                    .get_pc()
                    .as_u64()
                    .ok_or("expected a concrete program counter")?;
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
                        let val = new_state
                            .translate(&symbol_map[symbol])
                            .ok_or_else(|| format!("cannot translate symbol {symbol}"))?;

                        let bytes = new_state.evaluate_bytes_bv(&val);
                        require_complete(&new_state, do_json);
                        if let Some(bytes) = bytes {
                            if !solutions.contains(&bytes) {
                                let c = file_counts[symbol];
                                let filename = &format!("{}{:04}", symbol, c);
                                fs::write(dir.join(filename), &bytes)?;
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
    Ok(())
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
