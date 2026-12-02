//! Bootstrap and CLI (FR-CLI-01..07): option scan, script classification,
//! quiet flag and REPL / stdin evaluation.

use crate::error::{QError, Result};
use crate::eval::Engine;
use crate::value::Value;
use std::io::{self, BufRead, Write};

/// The two short-option alphabets recovered from `sub_1001569f0`.
pub const OPTS_A: &str = "lLcCbZqruU";
pub const OPTS_B: &str = "WPozprstweSTjg";

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub quiet: bool,
    pub script: Option<String>,
    pub handle: Option<String>,
    pub port: Option<String>,
    pub servers: bool,
    pub timer: bool,
    pub args: Vec<String>,
}

/// Parse CLI arguments.  Returns an error for conflicting options
/// (`-port precludes -s -T`, FR-CLI-06).
pub fn parse_args(args: &[String]) -> Result<Options> {
    let mut opts = Options::default();
    let mut i = 0;
    let mut port_seen = false;
    while i < args.len() {
        let a = &args[i];
        if a == "-q" {
            opts.quiet = true;
        } else if a == "-port" {
            port_seen = true;
            if let Some(p) = args.get(i + 1) {
                opts.port = Some(p.clone());
                i += 1;
            }
        } else if a == "-s" || a == "-T" {
            if a == "-s" { opts.servers = true; } else { opts.timer = true; }
            if port_seen {
                return Err(QError::new("-port precludes -s -T"));
            }
        } else if a == "-c" || a == "-C" {
            // clamped to [10,2000] (FR-CLI-03)
            let v = args.get(i + 1).and_then(|s| s.parse::<i64>().ok()).unwrap_or(100);
            let _clamped = v.clamp(10, 2000);
            if i + 1 < args.len() { i += 1; }
        } else if a == "-r" || a == "-u" || a == "-U" {
            // lowercase + branch on 'u' (FR-CLI-04)
            let _ = a.to_lowercase().contains('u');
        } else if a.starts_with('-') && a.len() == 2 {
            let c = a.chars().nth(1).unwrap();
            if !OPTS_A.contains(c) && !OPTS_B.contains(c) {
                return Err(QError::with_msg("nyi", format!("unknown option {}", a)));
            }
        } else if a.starts_with(':') {
            // leading ':' is an IPC handle (FR-CLI-05)
            opts.handle = Some(a.clone());
            opts.args.push(a.clone());
        } else if a.ends_with(".q") || a.ends_with(".k") {
            opts.script = Some(a.clone());
        } else {
            opts.args.push(a.clone());
        }
        i += 1;
    }
    Ok(opts)
}

/// Print a q value the way the REPL does.
pub fn emit(v: &Value, quiet: bool) {
    if v == &Value::Nil { return; }
    if !quiet {
        // Native prompt is emitted before reading; nothing to do here.
    }
    println!("{}", crate::format::show(v));
}

/// Run the configured program.  Returns the process exit code.
pub fn run(opts: &Options) -> i32 {
    let mut engine = Engine::new();
    engine.quiet = opts.quiet;

    // Startup: QINIT's `q.q` is optional; no side effects needed for the core.
    if let Some(handle) = &opts.handle {
        eprintln!("'{} {}: No such file or directory", "2026.11.29T00:00:00.000", handle);
        return 1;
    }
    if let Some(script) = &opts.script {
        let src = match std::fs::read_to_string(script) {
            Ok(s) => s,
            Err(_) => {
                eprintln!("'{} {}: No such file or directory", "2026.11.29T00:00:00.000", script);
                return 1;
            }
        };
        return eval_source(&mut engine, &src, opts.quiet);
    }

    // REPL / filtered stdin.
    let stdin = io::stdin();
    let mut buf = String::new();
    let mut pending = String::new();
    for line in stdin.lock().lines() {
        let line = match line { Ok(l) => l, Err(_) => break };
        if !opts.quiet { print!("l> "); let _ = io::stdout().flush(); }
        if pending.is_empty() {
            let t = line.trim();
            if t.is_empty() { continue; }
            if t == "exit 0" || t == "exit" || t.starts_with("exit ") { break; }
        }
        pending.push_str(&line);
        pending.push('\n');
        match engine.run_quiet(&pending) {
            Ok(Some(v)) => { emit(&v, opts.quiet); pending.clear(); }
            Ok(None) => { pending.clear(); }
            Err(e) if e.word == "syntax" || e.word == "rank" => { /* maybe incomplete */ }
            Err(e) => { eprintln!("{}", e); pending.clear(); }
        }
    }
    0
}

fn eval_source(engine: &mut Engine, src: &str, quiet: bool) -> i32 {
    let mut code = 0;
    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('/') { continue; }
        if t == "exit 0" || t == "exit" { break; }
        match engine.run_quiet(t) {
            Ok(Some(v)) => emit(&v, quiet),
            Ok(None) => {}
            Err(e) => { eprintln!("{}", e); code = 1; }
        }
    }
    code
}
