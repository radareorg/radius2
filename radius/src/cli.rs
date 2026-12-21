use std::collections::HashMap;
use std::time::Duration;

pub const VERSION: &str = concat!("radius2 ", env!("CARGO_PKG_VERSION"));
pub const USAGE: &str = "USAGE:
    radius2 [FLAGS] [OPTIONS] --path <path>
    radius2 --solve < queries.smt2";

#[derive(Clone, Copy)]
enum Kind {
    Flag,
    One(&'static str),
    List(&'static str),
    Pair(&'static str),
    Triple(&'static str),
}

use Kind::*;

// Short name, long name, value shape and help text.
type Spec = (&'static str, &'static str, Kind, &'static str);
#[rustfmt::skip]
const OPTIONS: &[Spec] = &[
    ("M", "automerge", Flag, "Automatically merge states"),
    ("V", "color", Flag, "Use color output"),
    ("", "crash", Flag, "Execution stops on invalid memory access"),
    ("G", "ghidra", Flag, "Use r2ghidra to translate pcode to ESIL"),
    ("h", "help", Flag, "Prints help information"),
    ("j", "json", Flag, "Output JSON"),
    ("z", "lazy", Flag, "Evaluate symbolic PC values lazily"),
    ("K", "merge-all", Flag, "Merge all finished states"),
    ("", "no-sims", Flag, "Do not simulate imports"),
    ("N", "no-modify", Flag, "Disallow self-modifying code (faster sometimes)"),
    ("", "no-strict", Flag, "Don't avoid invalid instructions and ESIL"),
    ("", "plugins", Flag, "Load r2 plugins"),
    ("P", "profile", Flag, "Get performance and runtime information"),
    ("", "solve", Flag, "Solve QF_BV queries from stdin and print JSON results"),
    ("2", "stderr", Flag, "Show stderr output"),
    ("0", "stdin", Flag, "Use stdin for target program"),
    ("1", "stdout", Flag, "Show stdout output"),
    ("", "version", Flag, "Prints version information"),
    ("v", "verbose", Flag, "Show verbose / debugging output"),
    ("a", "address", One("<address>"), "Address to begin execution at"),
    ("A", "arg", List("<arg>..."), "Argument for the target program"),
    ("x", "avoid", List("<avoid>..."), "Avoid addresses"),
    ("X", "avoid-strings", List("<avoid_strings>..."), "Avoid code xrefs to strings"),
    ("B", "break-strings", List("<break_strings>..."), "Breakpoint code xrefs to strings"),
    ("b", "break", List("<breakpoint>..."), "Breakpoint at some target address"),
    ("c", "constrain", Pair("<SYMBOL> <EXPR>"), "Constrain symbol values with string or pattern"),
    ("C", "constrain-after", Pair("<SYMBOL> <EXPR>"), "Constrain symbol or file values after execution"),
    ("", "env", List("<env>..."), "Environment variable for the target program"),
    ("e", "eval", List("<ESIL>..."), "Evaluate ESIL expression"),
    ("E", "eval-after", List("<ESIL>..."), "Evaluate ESIL expression after execution"),
    ("f", "file", Pair("<PATH> <SYMBOL>"), "Add a symbolic file"),
    ("F", "fuzz", One("<fuzz>"), "Generate testcases and write to supplied dir"),
    ("H", "hook", Pair("<ADDR> <EXPR>"), "Hook the provided address with an ESIL expression"),
    ("i", "include", Pair("<SYMBOL> <EXPR>"), "Assert symbol contains a string"),
    ("L", "libs", List("<libs>..."), "Load libraries from path"),
    ("", "max", One("<max>"), "Maximum number of states to keep at a time"),
    ("m", "merge", List("<merge>..."), "Set address as a mergepoint"),
    ("I", "not-include", Pair("<SYMBOL> <EXPR>"), "Assert symbol does not contain a string"),
    ("p", "path", One("<path>"), "Path to the target binary"),
    ("r", "r2-cmd", List("<CMD>..."), "Run r2 command on launch"),
    ("S", "set", Triple("<REG/ADDR> <VALUE> <BITS>"), "Set memory or register values"),
    ("", "solver-timeout-ms", One("<MS>"), "Timeout per SAT check in milliseconds (0 returns unknown immediately)"),
    ("s", "symbol", Pair("<NAME> <BITS>"), "Create a symbolic value"),
];

pub fn help() {
    println!("{VERSION}\nAustin Emmitt (@alkalinesec) <alkali@alkalinesecurity.com>\nA symbolic execution tool using r2 and boolector\n\n{USAGE}");
    for (heading, flags, width) in [("FLAGS", true, 19), ("OPTIONS", false, 42)] {
        println!("\n{heading}:");
        for &(short, long, kind, description) in OPTIONS {
            if flags != matches!(kind, Flag) {
                continue;
            }
            let mut label = if short.is_empty() {
                format!("    --{long}")
            } else {
                format!("-{short}, --{long}")
            };
            if let One(args) | List(args) | Pair(args) | Triple(args) = kind {
                label.push(' ');
                label.push_str(args);
            }
            println!("    {label:width$}{description}");
        }
    }
}

#[derive(Default)]
pub struct Args<'a> {
    options: HashMap<&'static str, Vec<&'a str>>,
    pub timeout: Option<Duration>,
}

fn is_value(s: &str) -> bool {
    s == "-" || !s.starts_with('-')
}

impl<'a> Args<'a> {
    pub fn has(&self, name: &str) -> bool {
        self.options.contains_key(name)
    }

    pub fn values(&self, name: &str) -> &[&'a str] {
        self.options.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn value(&self, name: &str) -> Option<&'a str> {
        self.values(name).first().copied()
    }

    pub fn parse(args: impl Iterator<Item = &'a str>) -> Result<Self, String> {
        let mut parsed = Self::default();
        let mut args = args.peekable();
        while let Some(token) = args.next() {
            if token == "--" && args.peek().is_none() {
                break;
            }
            if is_value(token) || token == "--" {
                return Err(format!("unexpected argument '{token}'"));
            }
            let long = token.starts_with("--");
            let mut rest = if long { &token[2..] } else { &token[1..] };
            while !rest.is_empty() {
                let (name, tail) = if long {
                    rest.split_at(rest.find('=').unwrap_or(rest.len()))
                } else {
                    rest.split_at(rest.chars().next().unwrap().len_utf8())
                };
                let &(_, key, kind, _) = OPTIONS
                    .iter()
                    .find(|&&(short, full, ..)| if long { full == name } else { short == name })
                    .ok_or_else(|| format!("unknown option '{token}'"))?;
                if matches!(kind, Flag | One(_)) && parsed.has(key) {
                    return Err(format!("--{key} cannot be repeated"));
                }
                let values = parsed.options.entry(key).or_default();
                let count = match kind {
                    Flag => {
                        if long && !tail.is_empty() {
                            return Err(format!("--{key} takes no value"));
                        }
                        if matches!(key, "help" | "version") {
                            return Ok(parsed);
                        }
                        rest = tail;
                        continue;
                    }
                    One(_) | List(_) => 1,
                    Pair(_) => 2,
                    Triple(_) => 3,
                };
                // A value-taking short option consumes the rest of its cluster.
                let attached = tail.strip_prefix('=');
                let mut first = (!tail.is_empty()).then_some(attached.unwrap_or(tail));
                for _ in 0..count {
                    let value = first
                        .take()
                        .or_else(|| args.next_if(|s| is_value(s)))
                        .ok_or_else(|| {
                            format!(
                                "--{key} requires {count} {}",
                                if count == 1 { "value" } else { "values" }
                            )
                        })?;
                    values.push(value);
                }
                if matches!(kind, List(_)) && attached.is_none() {
                    while let Some(value) = args.next_if(|s| is_value(s)) {
                        values.push(value);
                    }
                }
                break;
            }
        }
        match (parsed.has("path"), parsed.has("solve")) {
            (false, false) => return Err("provide --path or --solve".into()),
            (true, true) => return Err("--path cannot be used with --solve".into()),
            _ => {}
        }
        if let Some(ms) = parsed.value("solver-timeout-ms") {
            parsed.timeout =
                Some(Duration::from_millis(ms.parse().map_err(|_| {
                    "--solver-timeout-ms expects unsigned milliseconds"
                })?));
        }
        Ok(parsed)
    }
}

#[test]
fn repeated_options_keep_values_in_order() {
    let args = [
        "--path=target",
        "-jVP12",
        "-sfirst",
        "8",
        "--symbol",
        "second",
        "16",
        "-S",
        "rax",
        "first",
        "8",
        "--set",
        "rbx",
        "second",
        "16",
        "-b",
        "1",
        "2",
        "--break",
        "3",
        "-A=-option",
        "--arg",
        "two words",
        "λ",
        "--env=K=v",
        "-e",
        "1,2,+",
        "--solver-timeout-ms=25",
        "--",
    ];
    let parsed = Args::parse(args.iter().copied()).unwrap();
    for flag in ["json", "color", "profile", "stdout", "stderr"] {
        assert!(parsed.has(flag));
    }
    assert_eq!(parsed.value("path"), Some("target"));
    assert_eq!(parsed.values("symbol"), ["first", "8", "second", "16"]);
    assert_eq!(
        parsed.values("set"),
        ["rax", "first", "8", "rbx", "second", "16"]
    );
    assert_eq!(parsed.values("break"), ["1", "2", "3"]);
    assert_eq!(parsed.values("arg"), ["-option", "two words", "λ"]);
    assert_eq!(parsed.values("env"), ["K=v"]);
    assert_eq!(parsed.values("eval"), ["1,2,+"]);
    assert_eq!(parsed.timeout, Some(Duration::from_millis(25)));
}
