//! Built-in commands.

pub mod basic;
pub mod declare;
mod help;
pub mod hist;
pub mod io;
pub mod jobctl;
pub mod lookup;
pub mod perm;
mod printf;

use super::exec::{DArg, DVal, EvAssign, DECL_COMMANDS};
use super::*;

pub const BUILTIN_NAMES: &[&str] = &[
    ".",
    ":",
    "[",
    "alias",
    "allow",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "cd",
    "command",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "declare",
    "deny",
    "dirs",
    "disown",
    "echo",
    "enable",
    "eval",
    "exec",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "permissions",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "suspend",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
];

pub fn is_builtin(name: &str) -> bool {
    BUILTIN_NAMES.binary_search(&name).is_ok()
}

pub fn is_special_builtin(name: &str) -> bool {
    matches!(
        name,
        ":" | "."
            | "break"
            | "continue"
            | "eval"
            | "exec"
            | "exit"
            | "export"
            | "readonly"
            | "return"
            | "set"
            | "shift"
            | "source"
            | "times"
            | "trap"
            | "unset"
    )
}

pub const KEYWORDS: &[&str] = &[
    "!", "[[", "]]", "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for",
    "function", "if", "in", "select", "then", "time", "until", "while", "{", "}",
];

pub fn usage(name: &str) -> &'static str {
    match name {
        "." => ". filename [arguments]",
        "source" => "source filename [arguments]",
        ":" => ":",
        "[" => "[ arg... ]",
        "alias" => "alias [-p] [name[=value] ... ]",
        "allow" => "allow id [once|session]",
        "bg" => "bg [job_spec ...]",
        "bind" => "bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command]",
        "break" => "break [n]",
        "builtin" => "builtin [shell-builtin [arg ...]]",
        "caller" => "caller [expr]",
        "cd" => "cd [-L|[-P [-e]] [-@]] [dir]",
        "command" => "command [-pVv] command [arg ...]",
        "compgen" => "compgen [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word]",
        "complete" => "complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...]",
        "compopt" => "compopt [-o|+o option] [-DEI] [name ...]",
        "continue" => "continue [n]",
        "declare" => "declare [-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...]",
        "deny" => "deny id",
        "dirs" => "dirs [-clpv] [+N] [-N]",
        "disown" => "disown [-h] [-ar] [jobspec ... | pid ...]",
        "echo" => "echo [-neE] [arg ...]",
        "enable" => "enable [-a] [-dnps] [-f filename] [name ...]",
        "eval" => "eval [arg ...]",
        "exec" => "exec [-cl] [-a name] [command [argument ...]] [redirection ...]",
        "exit" => "exit [n]",
        "export" => "export [-fn] [name[=value] ...] or export -p",
        "false" => "false",
        "fc" => "fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command]",
        "fg" => "fg [job_spec]",
        "getopts" => "getopts optstring name [arg ...]",
        "hash" => "hash [-lr] [-p pathname] [-dt] [name ...]",
        "help" => "help [-dms] [pattern ...]",
        "history" => "history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...]",
        "jobs" => "jobs [-lnprs] [jobspec ...] or jobs -x command [args]",
        "kill" => "kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]",
        "let" => "let arg [arg ...]",
        "local" => "local [option] name[=value] ...",
        "logout" => "logout [n]",
        "mapfile" => "mapfile [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]",
        "permissions" => "permissions",
        "popd" => "popd [-n] [+N | -N]",
        "printf" => "printf [-v var] format [arguments]",
        "pushd" => "pushd [-n] [+N | -N | dir]",
        "pwd" => "pwd [-LP]",
        "read" => "read [-ers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...]",
        "readarray" => "readarray [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array]",
        "readonly" => "readonly [-aAf] [name[=value] ...] or readonly -p",
        "return" => "return [n]",
        "set" => "set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...]",
        "shift" => "shift [n]",
        "shopt" => "shopt [-pqsu] [-o] [optname ...]",
        "suspend" => "suspend [-f]",
        "test" => "test [expr]",
        "times" => "times",
        "trap" => "trap [-lp] [[arg] signal_spec ...]",
        "true" => "true",
        "type" => "type [-afptP] name [name ...]",
        "typeset" => "typeset [-aAfFgiIlnrtux] name[=value] ... or typeset -p [-aAfFilnrtux] [name ...]",
        "ulimit" => "ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]",
        "umask" => "umask [-p] [-S] [mode]",
        "unalias" => "unalias [-a] name [name ...]",
        "unset" => "unset [-f] [-v] [-n] [name ...]",
        "wait" => "wait [-fn] [-p var] [id ...]",
        _ => "",
    }
}

/// One parsed option.
#[derive(Clone, Debug)]
pub struct Flag {
    pub c: char,
    pub arg: Option<String>,
    pub plus: bool,
}

pub struct Parsed {
    pub flags: Vec<Flag>,
    /// Index of the first operand.
    pub idx: usize,
}

impl Parsed {
    pub fn has(&self, c: char) -> bool {
        self.flags.iter().any(|f| f.c == c && !f.plus)
    }
    pub fn arg(&self, c: char) -> Option<&str> {
        self.flags
            .iter()
            .rev()
            .find(|f| f.c == c)
            .and_then(|f| f.arg.as_deref())
    }
}

/// Converts a plain string `name=value`, `name+=value` or `name[sub]=value` to an assignment.
pub fn parse_assign_text(s: &str) -> Option<EvAssign> {
    let eq = s.find('=')?;
    let (mut lhs, val) = (&s[..eq], &s[eq + 1..]);
    let mut append = false;
    if let Some(l) = lhs.strip_suffix('+') {
        lhs = l;
        append = true;
    }
    let (name, sub) = match lhs.find('[') {
        Some(i) if lhs.ends_with(']') => (&lhs[..i], Some(lhs[i + 1..lhs.len() - 1].to_string())),
        _ => (lhs, None),
    };
    if !crate::parser::is_name(name) {
        return None;
    }
    Some(EvAssign {
        name: name.to_string(),
        sub,
        append,
        val: DVal::Scalar(val.to_string()),
    })
}

impl Shell {
    pub fn run_builtin(&mut self, name: &str, argv: &[String], dargs: Vec<DArg>) -> R<i32> {
        let args = &argv[1..];
        match name {
            ":" | "true" => Ok(0),
            "false" => Ok(1),
            "echo" => self.bi_echo(args),
            "printf" => self.bi_printf(args),
            "pwd" => self.bi_pwd(args),
            "cd" => self.bi_cd(args),
            "pushd" => self.bi_pushd(args),
            "popd" => self.bi_popd(args),
            "dirs" => self.bi_dirs(args),
            "exit" => self.bi_exit(args),
            "logout" => self.bi_logout(args),
            "return" => self.bi_return(args),
            "break" => self.bi_break(args, true),
            "continue" => self.bi_break(args, false),
            "shift" => self.bi_shift(args),
            "eval" => self.bi_eval(args),
            "source" | "." => self.bi_source(name, args),
            "exec" => self.bi_exec(args),
            "let" => self.bi_let(args),
            "times" => self.bi_times(args),
            "umask" => self.bi_umask(args),
            "ulimit" => self.bi_ulimit(args),
            "caller" => self.bi_caller(args),
            "test" | "[" => Ok(self.builtin_test(argv)),
            "declare" | "typeset" | "local" | "export" | "readonly" => {
                // `dargs` carries the command name first (the words as they were expanded)
                let d = if dargs.is_empty() {
                    args.iter().map(|a| DArg::Word(a.clone())).collect()
                } else {
                    dargs.into_iter().skip(1).collect()
                };
                self.bi_declare(name, d)
            }
            "unset" => self.bi_unset(args),
            "set" => self.bi_set(args),
            "shopt" => self.bi_shopt(args),
            "getopts" => self.bi_getopts(args),
            "read" => self.bi_read(args),
            "mapfile" | "readarray" => self.bi_mapfile(name, args),
            "type" => self.bi_type(args),
            "command" => self.bi_command(args),
            "builtin" => self.bi_builtin(args),
            "hash" => self.bi_hash(args),
            "enable" => self.bi_enable(args),
            "alias" => self.bi_alias(args),
            "unalias" => self.bi_unalias(args),
            "help" => self.bi_help(args),
            "jobs" => self.bi_jobs(args),
            "fg" => self.bi_fg(args, true),
            "bg" => self.bi_fg(args, false),
            "wait" => self.bi_wait(args),
            "kill" => self.bi_kill(args),
            "disown" => self.bi_disown(args),
            "suspend" => self.bi_suspend(args),
            "trap" => self.bi_trap(args),
            "history" => self.bi_history(args),
            "fc" => self.bi_fc(args),
            "bind" => self.bi_bind(args),
            "complete" => self.bi_complete(args),
            "compgen" => self.bi_compgen(args),
            "compopt" => self.bi_compopt(args),
            "allow" | "deny" => self.bi_allow(name, args),
            "permissions" => self.bi_permissions(args),
            _ => {
                self.msg(&format!("{}: not a shell builtin", name));
                Ok(127)
            }
        }
    }

    /// Option parsing in the style of the shell's built-ins. `spec` lists option letters; a letter
    /// followed by `:` takes an argument. With `plus`, `+x` is accepted too.
    pub fn parse_opts(
        &mut self,
        name: &str,
        args: &[String],
        spec: &str,
        plus: bool,
    ) -> Result<Parsed, i32> {
        let sp: Vec<char> = spec.chars().collect();
        let takes = |c: char| -> Option<bool> {
            let mut i = 0;
            while i < sp.len() {
                if sp[i] == c && c != ':' {
                    return Some(i + 1 < sp.len() && sp[i + 1] == ':');
                }
                i += 1;
            }
            None
        };
        let mut flags = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            let is_minus = a.starts_with('-') && a.len() > 1;
            let is_plus = plus && a.starts_with('+') && a.len() > 1;
            if !is_minus && !is_plus {
                break;
            }
            if a == "--" {
                i += 1;
                break;
            }
            let chars: Vec<char> = a.chars().skip(1).collect();
            let mut k = 0;
            while k < chars.len() {
                let c = chars[k];
                match takes(c) {
                    None => {
                        self.builtin_msg(
                            name,
                            &format!("{}{}: invalid option", if is_plus { "+" } else { "-" }, c),
                        );
                        self.print_usage(name);
                        return Err(2);
                    }
                    Some(false) => flags.push(Flag {
                        c,
                        arg: None,
                        plus: is_plus,
                    }),
                    Some(true) => {
                        let rest: String = chars[k + 1..].iter().collect();
                        let val = if !rest.is_empty() {
                            rest
                        } else if i + 1 < args.len() {
                            i += 1;
                            args[i].clone()
                        } else {
                            self.builtin_msg(name, &format!("-{}: option requires an argument", c));
                            self.print_usage(name);
                            return Err(2);
                        };
                        flags.push(Flag {
                            c,
                            arg: Some(val),
                            plus: is_plus,
                        });
                        k = chars.len();
                        continue;
                    }
                }
                k += 1;
            }
            i += 1;
        }
        Ok(Parsed { flags, idx: i })
    }

    pub fn print_usage(&mut self, name: &str) {
        let u = usage(name);
        if !u.is_empty() {
            self.err(&format!("{}: usage: {}\n", name, u));
        }
    }

    /// An error for an operand of a built-in: `name: operand: text`.
    pub fn bi_err(&mut self, name: &str, operand: &str, text: &str) {
        self.builtin_msg(name, &format!("{}: {}", operand, text));
    }

    pub fn is_decl_command(name: &str) -> bool {
        DECL_COMMANDS.contains(&name)
    }
}
