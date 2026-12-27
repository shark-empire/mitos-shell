//! Starting the shell: command line, environment, special variables, signals and the main loop.

use super::run::Partial;
use super::*;
use crate::parser::is_name;
use std::os::unix::fs::MetadataExt;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// What the command line asked for.
#[derive(Clone, Default, Debug)]
pub struct Cli {
    /// `argv[0]` as the shell was started.
    pub argv0: String,
    pub command: Option<String>,
    pub script: Option<String>,
    /// Positional parameters (after the script name or `-c` command and its `$0`).
    pub args: Vec<String>,
    /// `$0` when it was given with `-c`.
    pub name: Option<String>,
    pub interactive: bool,
    pub login: bool,
    pub restricted: bool,
    pub stdin_mode: bool,
    pub privileged: bool,
    pub posix: bool,
    pub norc: bool,
    pub noprofile: bool,
    pub noediting: bool,
    pub rcfile: Option<String>,
    pub set_letters: Vec<(char, bool)>,
    pub set_names: Vec<(String, bool)>,
    pub shopts: Vec<(String, bool)>,
}

/// Printed text and exit code for invocations that end before any command runs.
pub struct CliExit {
    pub text: String,
    pub to_stdout: bool,
    pub code: i32,
}

pub fn version_text() -> String {
    format!(
        "MITOS Shell, version {}({})-release ({})\nA fast, low-memory shell for MITOS with bash-compatible scripting.\n",
        VERSION,
        1,
        "x86_64-pc-linux-gnu"
    )
}

fn usage_text(name: &str) -> String {
    format!(
        "Usage:\t{n} [GNU long option] [option] ...\n\t{n} [GNU long option] [option] script-file ...\nGNU long options:\n\t--debug\n\t--help\n\t--init-file\n\t--login\n\t--noediting\n\t--noprofile\n\t--norc\n\t--posix\n\t--rcfile\n\t--restricted\n\t--verbose\n\t--version\nShell options:\n\t-ilrsD or -c command or -O shopt_option\t\t(invocation only)\n\t-abefhkmnptuvxBCHP or -o option\n",
        n = name
    )
}

/// Parses the command line the way bash does: options, then `-c string [name]` or a script.
pub fn parse_cli(argv: Vec<String>) -> Result<Cli, CliExit> {
    let mut cli = Cli {
        argv0: argv.first().cloned().unwrap_or_else(|| "mitos".to_string()),
        ..Cli::default()
    };
    let name = basename(cli.argv0.trim_start_matches('-')).to_string();
    let fail = |text: String| CliExit {
        text,
        to_stdout: false,
        code: 2,
    };
    if cli.argv0.starts_with('-') {
        cli.login = true;
    }
    if name.starts_with('r') && (name == "rmitos" || name == "rmitos-shell" || name == "rbash") {
        cli.restricted = true;
    }
    if name == "sh" {
        cli.posix = true;
    }
    let mut want_command = false;
    let mut i = 1;
    let mut rest_from: Option<usize> = None;
    while i < argv.len() {
        let a = &argv[i];
        if a == "--" {
            rest_from = Some(i + 1);
            break;
        }
        if a == "-" {
            rest_from = Some(i + 1);
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            match long {
                "version" => {
                    return Err(CliExit {
                        text: version_text(),
                        to_stdout: true,
                        code: 0,
                    })
                }
                "help" => {
                    return Err(CliExit {
                        text: usage_text(&name),
                        to_stdout: true,
                        code: 0,
                    })
                }
                "login" => cli.login = true,
                "noediting" => cli.noediting = true,
                "noprofile" => cli.noprofile = true,
                "norc" => cli.norc = true,
                "posix" => cli.posix = true,
                "restricted" => cli.restricted = true,
                "verbose" => cli.set_letters.push(('v', true)),
                "debug" | "debugger" | "dump-strings" | "dump-po-strings" => {}
                "rcfile" | "init-file" => {
                    i += 1;
                    match argv.get(i) {
                        Some(f) => cli.rcfile = Some(f.clone()),
                        None => {
                            return Err(fail(format!(
                                "{}: --{}: option requires an argument\n{}",
                                name,
                                long,
                                usage_text(&name)
                            )))
                        }
                    }
                }
                _ => {
                    return Err(fail(format!(
                        "{}: --{}: invalid option\n{}",
                        name,
                        long,
                        usage_text(&name)
                    )))
                }
            }
            i += 1;
            continue;
        }
        if (a.starts_with('-') || a.starts_with('+')) && a.len() > 1 {
            let on = a.starts_with('-');
            let chars: Vec<char> = a.chars().skip(1).collect();
            for c in chars {
                match c {
                    'c' if on => want_command = true,
                    'i' if on => cli.interactive = true,
                    'l' if on => cli.login = true,
                    'r' if on => cli.restricted = true,
                    's' if on => cli.stdin_mode = true,
                    'D' if on => {}
                    'p' => {
                        cli.privileged = on;
                        cli.set_letters.push(('p', on));
                    }
                    'o' | 'O' => {
                        i += 1;
                        match argv.get(i) {
                            Some(v) => {
                                if c == 'o' {
                                    cli.set_names.push((v.clone(), on));
                                } else {
                                    cli.shopts.push((v.clone(), on));
                                }
                            }
                            None => {
                                return Err(fail(format!(
                                    "{}: {}{}: option requires an argument\n{}",
                                    name,
                                    if on { '-' } else { '+' },
                                    c,
                                    usage_text(&name)
                                )))
                            }
                        }
                    }
                    c if "abefhkmntuvxBCEHPT".contains(c) => cli.set_letters.push((c, on)),
                    _ => {
                        return Err(fail(format!(
                            "{}: {}{}: invalid option\n{}",
                            name,
                            if on { '-' } else { '+' },
                            c,
                            usage_text(&name)
                        )))
                    }
                }
            }
            i += 1;
            continue;
        }
        break;
    }
    let start = rest_from.unwrap_or(i).min(argv.len());
    let operands: Vec<String> = argv[start..].to_vec();
    if want_command {
        match operands.first() {
            Some(cmd) => {
                cli.command = Some(cmd.clone());
                if let Some(n0) = operands.get(1) {
                    cli.name = Some(n0.clone());
                    cli.args = operands[2..].to_vec();
                }
            }
            None => {
                return Err(fail(format!(
                    "{}: -c: option requires an argument\n{}",
                    name,
                    usage_text(&name)
                )))
            }
        }
    } else if !operands.is_empty() && !cli.stdin_mode {
        cli.script = Some(operands[0].clone());
        cli.args = operands[1..].to_vec();
    } else {
        cli.args = operands;
    }
    Ok(cli)
}

// ----- reading standard input --------------------------------------------------------------------

pub enum LineResult {
    Line(String),
    Eof,
    Interrupted,
}

pub trait LineSource {
    /// The next line (with its newline), after showing `prompt` when there is one.
    fn next_line(&mut self, sh: &mut Shell, prompt: Option<&str>) -> LineResult;
}

/// Standard input read as a script. Pipes are read byte by byte and files in chunks whose unread
/// part is given back with `lseek`, so that commands see the input that follows the current line.
pub struct StdinSource {
    buf: Vec<u8>,
    seekable: bool,
}

impl StdinSource {
    pub fn new() -> StdinSource {
        StdinSource {
            buf: Vec::new(),
            seekable: sys::seek(0, 0, 1).is_ok(),
        }
    }
}

impl LineSource for StdinSource {
    fn next_line(&mut self, sh: &mut Shell, _prompt: Option<&str>) -> LineResult {
        loop {
            if let Some(n) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=n).collect();
                if self.seekable && !self.buf.is_empty() {
                    let _ = sys::seek(0, -(self.buf.len() as i64), 1);
                    self.buf.clear();
                }
                return LineResult::Line(bytes::decode_vec(line));
            }
            let mut chunk = [0u8; 4096];
            let want = if self.seekable { chunk.len() } else { 1 };
            match sys::read_(0, &mut chunk[..want]) {
                Ok(0) => {
                    if self.buf.is_empty() {
                        return LineResult::Eof;
                    }
                    let line = std::mem::take(&mut self.buf);
                    return LineResult::Line(bytes::decode_vec(line));
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.raw_os_error() == Some(sys::EINTR) => {
                    if sh.check_signals().is_err() {
                        return LineResult::Eof;
                    }
                }
                Err(_) => return LineResult::Eof,
            }
        }
    }
}

impl Shell {
    /// Reads and runs commands from `src` until it ends.
    pub fn run_stream(&mut self, src: &mut dyn LineSource, kind: SrcKind) -> R<i32> {
        let name = self.arg0.clone();
        let interactive = self.mode.interactive && kind == SrcKind::Stdin;
        let mut pending = String::new();
        let mut lines: Vec<String> = Vec::new();
        let mut first_line = 1u32;
        let mut next_no = 1u32;
        let mut eof_count = 0u32;
        loop {
            let prompt = if interactive {
                if pending.is_empty() {
                    self.before_prompt();
                    Some(self.prompt_ps1())
                } else {
                    Some(self.prompt_ps2())
                }
            } else {
                None
            };
            match src.next_line(self, prompt.as_deref()) {
                LineResult::Eof => {
                    if interactive && pending.is_empty() {
                        let limit = self.ignoreeof_limit();
                        if limit > 0 && eof_count < limit {
                            eof_count += 1;
                            self.err(&format!(
                                "Use \"{}\" to leave the shell.\n",
                                if self.mode.login { "logout" } else { "exit" }
                            ));
                            continue;
                        }
                        self.err("exit\n");
                        if self.jobs.any_stopped() && !self.exit_warned {
                            self.exit_warned = true;
                            self.err("There are stopped jobs.\n");
                            eof_count = 0;
                            continue;
                        }
                        break;
                    }
                    if pending.trim().is_empty() {
                        break;
                    }
                    let _ = self.run_chunk(&pending, &name, first_line, kind, false)?;
                    break;
                }
                LineResult::Interrupted => {
                    pending.clear();
                    lines.clear();
                    self.status = 130;
                    first_line = next_no;
                    continue;
                }
                LineResult::Line(mut l) => {
                    eof_count = 0;
                    self.exit_warned = false;
                    if pending.is_empty() {
                        first_line = next_no;
                        if interactive && self.opts.histexpand {
                            match self.expand_history(&l) {
                                Ok(Some(new)) => {
                                    // show the line that will run
                                    self.err(&new);
                                    l = new;
                                }
                                Ok(None) => {}
                                Err(()) => {
                                    // the expansion failed; the message was shown
                                    self.status = 1;
                                    continue;
                                }
                            }
                        }
                    }
                    next_no += 1;
                    pending.push_str(&l);
                    lines.push(l);
                    if interactive {
                        if !self.text_is_complete(&pending) {
                            continue;
                        }
                        let entry = history::join_lines(
                            &lines,
                            self.shopts.lithist || !self.shopts.cmdhist,
                        );
                        let entry = if self.shopts.cmdhist || lines.len() == 1 {
                            entry
                        } else {
                            lines
                                .iter()
                                .map(|s| s.trim_end_matches('\n'))
                                .collect::<Vec<_>>()
                                .join("\n")
                        };
                        if self.opts.history {
                            self.record_history(&entry);
                        }
                        if let Some(ps0) = self.var_str("PS0").filter(|s| !s.is_empty()) {
                            let p = self.expand_prompt_with(&ps0, false);
                            self.err(&p);
                        }
                    }
                    match self.run_chunk(&pending, &name, first_line, kind, true)? {
                        Partial::Done(_) => {
                            pending.clear();
                            lines.clear();
                        }
                        Partial::More { rest, line } => {
                            pending = rest;
                            first_line = line;
                        }
                    }
                }
            }
        }
        Ok(self.status)
    }

    fn ignoreeof_limit(&mut self) -> u32 {
        if self.opts.ignoreeof {
            return self
                .var_str("IGNOREEOF")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(10)
                .max(1);
        }
        match self.var_str("IGNOREEOF") {
            Some(v) => v
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|&n| n > 0)
                .unwrap_or(10),
            None => 0,
        }
    }

    // ----- the whole run ---------------------------------------------------------------------------

    /// Runs the shell as asked by `cli` and returns its exit status.
    pub fn run_main(cli: Cli) -> i32 {
        let mut sh = Shell::new();
        let r = sh.run_inner(&cli);
        let code = match r {
            Ok(c) => c,
            Err(Ctl::Exit(c)) => c,
            Err(_) => sh.status,
        };
        sh.finish(code)
    }

    fn run_inner(&mut self, cli: &Cli) -> R<i32> {
        self.shell_name = basename(cli.argv0.trim_start_matches('-')).to_string();
        self.arg0 = match (&cli.command, &cli.script) {
            (Some(_), _) => cli
                .name
                .clone()
                .unwrap_or_else(|| cli.argv0.trim_start_matches('-').to_string()),
            (None, Some(s)) => s.clone(),
            _ => cli.argv0.trim_start_matches('-').to_string(),
        };
        self.args = cli.args.clone();
        self.src_stack = vec![self.arg0.clone()];
        self.mode.login = cli.login;
        self.mode.command_string = cli.command.is_some();
        self.mode.stdin_script = cli.command.is_none() && cli.script.is_none();
        let ruid = sys::getuid_();
        let euid = sys::geteuid_();
        self.mode.privileged = cli.privileged || ruid != euid || sys::getgid_() != sys::getegid_();
        self.opts.privileged = self.mode.privileged;
        let interactive = cli.interactive
            || (cli.command.is_none()
                && cli.script.is_none()
                && sys::isatty_(0)
                && sys::isatty_(2));
        self.mode.interactive = interactive;
        if cli.posix {
            self.opts.posix = true;
        }
        self.mode.restricted = false;

        self.setup_signals(interactive);
        self.import_environment();
        self.init_variables();
        self.apply_cli_options(cli)?;

        // a program started with different real and effective ids gives up the extra privilege
        // unless it was explicitly asked to keep it with -p
        if (ruid != euid || sys::getgid_() != sys::getegid_()) && !cli.privileged {
            self.drop_privileges();
            self.opts.privileged = false;
        }

        if interactive {
            self.interactive_setup(cli);
            if !self.mode.privileged {
                self.read_interactive_rc(cli);
            }
        } else if !self.mode.privileged {
            if let Some(env) = self.var_str("BASH_ENV").filter(|s| !s.is_empty()) {
                let word = crate::parser::prompt_text(&env);
                let expanded = self.expand_str(&word).unwrap_or(env);
                if !expanded.is_empty() {
                    let _ = self.source_quietly_pub(&expanded);
                }
            }
        }

        if cli.restricted {
            self.mode.restricted = true;
            self.shopts.restricted_shell = true;
            for n in ["SHELL", "PATH", "ENV", "BASH_ENV"] {
                if let Some(v) = self.vars.get_global_mut(n) {
                    v.attrs |= READONLY;
                }
            }
        }

        let result = if let Some(cmd) = &cli.command {
            let name = self.arg0.clone();
            self.run_text(cmd, &name, 1, SrcKind::CommandString)
        } else if let Some(script) = &cli.script {
            self.run_script_file(script)
        } else if interactive {
            self.run_interactive()
        } else {
            let mut src = StdinSource::new();
            self.run_stream(&mut src, SrcKind::Stdin)
        };
        match result {
            Err(Ctl::Return(n)) => Ok(n),
            other => other,
        }
    }

    fn run_script_file(&mut self, script: &str) -> R<i32> {
        let data = match std::fs::read(bytes::path(script)) {
            Ok(d) => d,
            Err(e) => {
                let msg = sys::io_message(&e);
                let code = if e.raw_os_error() == Some(sys::ENOENT) {
                    127
                } else {
                    126
                };
                let name = self.shell_name.clone();
                self.err(&format!("{}: {}: {}\n", name, script, msg));
                return Err(Ctl::Exit(code));
            }
        };
        if std::fs::metadata(bytes::path(script))
            .map(|m| m.is_dir())
            .unwrap_or(false)
        {
            let name = self.shell_name.clone();
            self.err(&format!("{}: {}: Is a directory\n", name, script));
            return Err(Ctl::Exit(126));
        }
        // a file that starts with a NUL in its first line is a binary, not a script
        let head = &data[..data.len().min(80)];
        let first = head.split(|&b| b == b'\n').next().unwrap_or(head);
        if first.contains(&0) {
            let name = self.shell_name.clone();
            self.err(&format!(
                "{}: {}: cannot execute binary file\n",
                name, script
            ));
            return Err(Ctl::Exit(126));
        }
        let text = bytes::decode_vec(data);
        self.run_text(&text, script, 1, SrcKind::File)
    }

    fn apply_cli_options(&mut self, cli: &Cli) -> R<()> {
        for (c, on) in &cli.set_letters {
            if *c == 'p' {
                continue;
            }
            self.opts.set_letter(*c, *on);
        }
        for (n, on) in &cli.set_names {
            if !self.set_option(n, *on) {
                let name = self.shell_name.clone();
                self.err(&format!("{}: {}: invalid option name\n", name, n));
                return Err(Ctl::Exit(2));
            }
        }
        for (n, on) in &cli.shopts {
            if !self.shopts.set(n, *on) {
                let name = self.shell_name.clone();
                self.err(&format!("{}: {}: invalid shell option name\n", name, n));
                return Err(Ctl::Exit(2));
            }
        }
        Ok(())
    }

    // ----- environment --------------------------------------------------------------------------------

    fn import_environment(&mut self) {
        let mut shellopts: Option<String> = None;
        let mut bashopts: Option<String> = None;
        let mut shlvl: Option<String> = None;
        let mut env_pwd: Option<String> = None;
        let mut env_oldpwd: Option<String> = None;
        for (k, v) in std::env::vars_os() {
            let name = bytes::os_to_string(&k);
            let value = bytes::os_to_string(&v);
            // exported function definitions are never imported: that would let the environment
            // inject code into every shell that starts
            if name.starts_with("BASH_FUNC_") && name.ends_with("%%") {
                continue;
            }
            if !is_name(&name) {
                self.inherited_env_invalid.push((name, value));
                continue;
            }
            match name.as_str() {
                "IFS" => continue,
                "SHELLOPTS" => {
                    shellopts = Some(value);
                    continue;
                }
                "BASHOPTS" => {
                    bashopts = Some(value);
                    continue;
                }
                "SHLVL" => shlvl = Some(value.clone()),
                "PWD" => env_pwd = Some(value.clone()),
                "OLDPWD" => env_oldpwd = Some(value.clone()),
                _ => {}
            }
            if self.mode.privileged
                && matches!(
                    name.as_str(),
                    "BASH_ENV" | "ENV" | "CDPATH" | "GLOBIGNORE" | "PS4" | "SHELLOPTS" | "BASHOPTS"
                )
            {
                continue;
            }
            let mut var = Var::str(&value);
            var.attrs |= EXPORT;
            self.vars.set_global(&name, var);
        }
        if !self.mode.privileged {
            if let Some(list) = shellopts {
                for n in list.split(':').filter(|n| !n.is_empty()) {
                    let _ = self.set_option(n, true);
                }
            }
            if let Some(list) = bashopts {
                for n in list.split(':').filter(|n| !n.is_empty()) {
                    let _ = self.shopts.set(n, true);
                }
            }
        }
        // PWD: trusted only when it names the current directory
        let cwd = std::env::current_dir()
            .ok()
            .map(|p| bytes::path_to_string(&p));
        let valid = match (&env_pwd, std::fs::metadata(".")) {
            (Some(p), Ok(here)) if p.starts_with('/') => match std::fs::metadata(bytes::path(p)) {
                Ok(m) => m.dev() == here.dev() && m.ino() == here.ino(),
                Err(_) => false,
            },
            _ => false,
        };
        let pwd = if valid { env_pwd.clone() } else { cwd };
        if let Some(p) = pwd {
            let mut v = Var::str(&p);
            v.attrs |= EXPORT;
            self.vars.set_global("PWD", v);
        }
        match env_oldpwd {
            Some(o)
                if std::fs::metadata(bytes::path(&o))
                    .map(|m| m.is_dir())
                    .unwrap_or(false) =>
            {
                let mut v = Var::str(&o);
                v.attrs |= EXPORT;
                self.vars.set_global("OLDPWD", v);
            }
            _ => {
                self.vars
                    .set_global("OLDPWD", Var::new(Value::Unset, EXPORT));
            }
        }
        // SHLVL counts nested shells
        let mut level = shlvl
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0)
            + 1;
        if level < 0 {
            level = 0;
        }
        if level >= 1000 {
            let name = self.shell_name.clone();
            self.err(&format!(
                "{}: warning: shell level ({}) too high, resetting to 1\n",
                name, level
            ));
            level = 1;
        }
        let mut v = Var::str(&level.to_string());
        v.attrs |= EXPORT;
        self.vars.set_global("SHLVL", v);
    }

    fn init_variables(&mut self) {
        if self.vars.get("PATH").is_none() {
            self.vars.set_global("PATH", Var::str(DEFAULT_PATH));
        }
        if self.vars.get("TERM").is_none() {
            self.vars.set_global("TERM", Var::str("dumb"));
        }
        if self.vars.get("SHELL").is_none() {
            if let Some(pw) = sys::getpw_by_uid(sys::getuid_()) {
                if !pw.shell.is_empty() {
                    self.vars.set_global("SHELL", Var::str(&pw.shell));
                }
            }
        }
        let host = sys::hostname();
        if self.vars.get("HOSTNAME").is_none() {
            self.vars.set_global("HOSTNAME", Var::str(&host));
        }
        for (k, v) in [
            ("HOSTTYPE", "x86_64"),
            ("OSTYPE", "linux-gnu"),
            ("MACHTYPE", "x86_64-pc-linux-gnu"),
            ("OPTERR", "1"),
            ("COMP_WORDBREAKS", " \t\n\"'><=;|&(:"),
        ] {
            if self.vars.get(k).is_none() {
                self.vars.set_global(k, Var::str(v));
            }
        }
        let exe = std::fs::read_link("/proc/self/exe")
            .map(|p| bytes::path_to_string(&p))
            .unwrap_or_else(|_| "mitos-shell".to_string());
        self.self_exe = exe.clone();
        self.vars.set_global("BASH", Var::str(&exe));
        self.vars
            .set_global("BASH_VERSION", Var::str(&format!("{}(1)-release", VERSION)));
        self.vars.set_global("MITOS_VERSION", Var::str(VERSION));
        let mut vi = std::collections::BTreeMap::new();
        for (i, p) in ["5", "2", "0", "1", "release", "x86_64-pc-linux-gnu"]
            .iter()
            .enumerate()
        {
            vi.insert(i as i64, p.to_string());
        }
        self.vars
            .set_global("BASH_VERSINFO", Var::new(Value::Arr(vi), READONLY));
        let a0 = self.arg0.clone();
        self.vars.set_global("_", Var::str(&a0));
        self.last_arg = a0;
        let groups: std::collections::BTreeMap<i64, String> = sys::groups()
            .iter()
            .enumerate()
            .map(|(i, g)| (i as i64, g.to_string()))
            .collect();
        if !groups.is_empty() {
            self.vars
                .set_global("GROUPS", Var::new(Value::Arr(groups), 0));
        }
        self.seed_random((self.start_secs as u64) ^ ((self.shell_pid as u64) << 20));
    }

    // ----- signals ------------------------------------------------------------------------------------

    fn setup_signals(&mut self, interactive: bool) {
        for sig in 1..=64i32 {
            if matches!(sig, sys::SIGKILL | sys::SIGSTOP) {
                continue;
            }
            if let sys::Disposition::Ignore = sys::get_disposition(sig) {
                // Rust's runtime ignores SIGPIPE before main: that says nothing about the parent
                if sig != sys::SIGPIPE {
                    self.traps.inherited_ignored[sig as usize] = true;
                }
            }
        }
        // children must see the normal SIGPIPE behaviour
        traps::default(sys::SIGPIPE);
        if interactive {
            for sig in [
                sys::SIGINT,
                sys::SIGHUP,
                sys::SIGTERM,
                sys::SIGCHLD,
                sys::SIGWINCH,
                sys::SIGQUIT,
                sys::SIGTSTP,
                sys::SIGTTIN,
                sys::SIGTTOU,
            ] {
                self.restore_signal_default(sig);
            }
        } else {
            // a pending SIGCHLD is not interesting here, but SIGINT/SIGQUIT keep any inherited ignore
            if self.traps.inherited_ignored[sys::SIGINT as usize] {
                traps::ignore(sys::SIGINT);
            }
            if self.traps.inherited_ignored[sys::SIGQUIT as usize] {
                traps::ignore(sys::SIGQUIT);
            }
        }
    }

    // ----- leaving ---------------------------------------------------------------------------------------

    /// Everything done when the shell exits: EXIT trap, history, hangups, terminal state.
    pub fn finish(&mut self, code: i32) -> i32 {
        let mut code = code;
        // an exit from inside a function or trap still runs the EXIT trap once
        code = self.run_exit_trap(code);
        if self.mode.interactive {
            self.save_history_on_exit();
            if self.mode.login {
                if let Some(home) = self.var_str_plain("HOME") {
                    let f = format!("{}/.mitos_logout", home);
                    if std::fs::metadata(bytes::path(&f))
                        .map(|m| m.is_file())
                        .unwrap_or(false)
                    {
                        let _ = self.source_quietly_pub(&f);
                    }
                }
            }
            if self.shopts.huponexit && self.mode.login {
                self.hangup_jobs();
            }
            if self.term.tty >= 0 {
                if let Some(m) = self.term.modes {
                    let _ = sys::tc_set(self.term.tty, sys::TCSADRAIN, &m);
                }
                // give the terminal back to the group that owned it when we started
                if self.term.pgid > 0 && self.term.job_control {
                    let _ = sys::tcsetpgrp_(self.term.tty, self.term.pgid);
                }
            }
        }
        code & 0xff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cli(args: &[&str]) -> Cli {
        let v: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        parse_cli(v).ok().unwrap()
    }

    #[test]
    fn command_string_with_name_and_args() {
        let c = cli(&["mitos", "-c", "echo $0 $1", "name", "a", "b"]);
        assert_eq!(c.command.as_deref(), Some("echo $0 $1"));
        assert_eq!(c.name.as_deref(), Some("name"));
        assert_eq!(c.args, vec!["a", "b"]);
    }

    #[test]
    fn script_and_flags() {
        let c = cli(&["mitos", "-ex", "script.sh", "-q"]);
        assert_eq!(c.script.as_deref(), Some("script.sh"));
        assert_eq!(c.args, vec!["-q"]);
        assert!(c.set_letters.contains(&('e', true)) && c.set_letters.contains(&('x', true)));
    }

    #[test]
    fn login_by_dash_prefix_and_long_options() {
        assert!(cli(&["-mitos"]).login);
        let c = cli(&["mitos", "--norc", "--noprofile", "--login", "-i"]);
        assert!(c.norc && c.noprofile && c.login && c.interactive);
    }

    #[test]
    fn errors() {
        let e = parse_cli(vec!["mitos".into(), "-Z".into()]).err().unwrap();
        assert_eq!(e.code, 2);
        assert!(e.text.contains("-Z: invalid option"));
        let e = parse_cli(vec!["mitos".into(), "-c".into()]).err().unwrap();
        assert!(e.text.contains("-c: option requires an argument"));
        let e = parse_cli(vec!["mitos".into(), "--version".into()])
            .err()
            .unwrap();
        assert!(e.to_stdout && e.code == 0);
    }

    #[test]
    fn double_dash_ends_options() {
        let c = cli(&["mitos", "--", "-x"]);
        assert_eq!(c.script.as_deref(), Some("-x"));
    }
}
