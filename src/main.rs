//! MITOS Shell: a fast, low-memory shell with bash-compatible scripting.

#![allow(dead_code, unused_imports, unused_variables)]

mod bytes;
mod expansion;
mod ldouble;
mod parser;
mod quote;
mod shell;
mod sys;
mod unparse;

use shell::startup::{parse_cli, Cli};
use shell::Shell;

/// Runs the shell on a thread with a large stack, so that deeply nested scripts and recursive
/// functions do not overflow the stack of the main thread. Signals are blocked on the main
/// thread so that they arrive on (and interrupt the system calls of) the worker.
fn run_on_big_stack(cli: Cli) -> i32 {
    let saved = sys::block_all_signals();
    // the stack is only reserved, not used, until a script recurses deeply
    for mib in [256usize, 64, 16] {
        let c = cli.clone();
        let handle = std::thread::Builder::new()
            .name("mitos".into())
            .stack_size(mib * 1024 * 1024)
            .spawn(move || {
                sys::sigmask(sys::SIG_SETMASK, &saved);
                Shell::run_main(c)
            });
        if let Ok(h) = handle {
            return h.join().unwrap_or(1);
        }
    }
    // no thread at all: run on the main stack
    sys::sigmask(sys::SIG_SETMASK, &saved);
    Shell::run_main(cli)
}

fn main() {
    let args: Vec<String> = std::env::args_os()
        .map(|a| bytes::os_to_string(&a))
        .collect();
    let cli = match parse_cli(args) {
        Ok(c) => c,
        Err(e) => {
            if e.to_stdout {
                print!("{}", e.text);
            } else {
                eprint!("{}", e.text);
            }
            std::process::exit(e.code);
        }
    };
    sys::init_locale();
    let code = run_on_big_stack(cli);
    std::process::exit(code);
}
