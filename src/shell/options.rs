//! Shell options: `set -o` flags and `shopt` settings.

macro_rules! flag_table {
    ($name:ident { $($field:ident : $long:expr, $short:expr, $def:expr;)* }) => {
        #[derive(Clone, Debug)]
        pub struct $name {
            $(pub $field: bool,)*
        }

        #[allow(dead_code)]
        impl $name {
            pub fn new() -> $name {
                $name { $($field: $def,)* }
            }
            pub const NAMES: &'static [&'static str] = &[$($long),*];
            pub fn get(&self, name: &str) -> Option<bool> {
                match name {
                    $($long => Some(self.$field),)*
                    _ => None,
                }
            }
            pub fn set(&mut self, name: &str, v: bool) -> bool {
                match name {
                    $($long => { self.$field = v; true })*
                    _ => false,
                }
            }
            pub fn letter(&self, c: char) -> Option<bool> {
                $( if $short == Some(c) { return Some(self.$field); } )*
                None
            }
            pub fn set_letter(&mut self, c: char, v: bool) -> bool {
                $( if $short == Some(c) { self.$field = v; return true; } )*
                false
            }
            /// Letter flags with their long names.
            pub fn letters() -> Vec<(char, &'static str)> {
                let mut v = Vec::new();
                $( if let Some(c) = $short { v.push((c, $long)); } )*
                v
            }
        }
    };
}

flag_table!(Opts {
    allexport: "allexport", Some('a'), false;
    braceexpand: "braceexpand", Some('B'), true;
    emacs: "emacs", None::<char>, false;
    errexit: "errexit", Some('e'), false;
    errtrace: "errtrace", Some('E'), false;
    functrace: "functrace", Some('T'), false;
    hashall: "hashall", Some('h'), true;
    histexpand: "histexpand", Some('H'), false;
    history: "history", None::<char>, false;
    ignoreeof: "ignoreeof", None::<char>, false;
    interactive_comments: "interactive-comments", None::<char>, true;
    keyword: "keyword", Some('k'), false;
    monitor: "monitor", Some('m'), false;
    noclobber: "noclobber", Some('C'), false;
    noexec: "noexec", Some('n'), false;
    noglob: "noglob", Some('f'), false;
    nolog: "nolog", None::<char>, false;
    notify: "notify", Some('b'), false;
    nounset: "nounset", Some('u'), false;
    onecmd: "onecmd", Some('t'), false;
    physical: "physical", Some('P'), false;
    pipefail: "pipefail", None::<char>, false;
    posix: "posix", None::<char>, false;
    privileged: "privileged", Some('p'), false;
    verbose: "verbose", Some('v'), false;
    vi: "vi", None::<char>, false;
    xtrace: "xtrace", Some('x'), false;
});

flag_table!(ShOpts {
    assoc_expand_once: "assoc_expand_once", None::<char>, false;
    autocd: "autocd", None::<char>, false;
    cdable_vars: "cdable_vars", None::<char>, false;
    cdspell: "cdspell", None::<char>, false;
    checkhash: "checkhash", None::<char>, false;
    checkjobs: "checkjobs", None::<char>, false;
    checkwinsize: "checkwinsize", None::<char>, true;
    cmdhist: "cmdhist", None::<char>, true;
    compat31: "compat31", None::<char>, false;
    compat32: "compat32", None::<char>, false;
    compat40: "compat40", None::<char>, false;
    compat41: "compat41", None::<char>, false;
    compat42: "compat42", None::<char>, false;
    compat43: "compat43", None::<char>, false;
    compat44: "compat44", None::<char>, false;
    complete_fullquote: "complete_fullquote", None::<char>, true;
    direxpand: "direxpand", None::<char>, false;
    dirspell: "dirspell", None::<char>, false;
    dotglob: "dotglob", None::<char>, false;
    execfail: "execfail", None::<char>, false;
    expand_aliases: "expand_aliases", None::<char>, false;
    extdebug: "extdebug", None::<char>, false;
    extglob: "extglob", None::<char>, false;
    extquote: "extquote", None::<char>, true;
    failglob: "failglob", None::<char>, false;
    force_fignore: "force_fignore", None::<char>, true;
    globasciiranges: "globasciiranges", None::<char>, true;
    globskipdots: "globskipdots", None::<char>, true;
    globstar: "globstar", None::<char>, false;
    gnu_errfmt: "gnu_errfmt", None::<char>, false;
    histappend: "histappend", None::<char>, false;
    histreedit: "histreedit", None::<char>, false;
    histverify: "histverify", None::<char>, false;
    hostcomplete: "hostcomplete", None::<char>, true;
    huponexit: "huponexit", None::<char>, false;
    inherit_errexit: "inherit_errexit", None::<char>, false;
    interactive_comments: "interactive_comments", None::<char>, true;
    lastpipe: "lastpipe", None::<char>, false;
    lithist: "lithist", None::<char>, false;
    localvar_inherit: "localvar_inherit", None::<char>, false;
    localvar_unset: "localvar_unset", None::<char>, false;
    login_shell: "login_shell", None::<char>, false;
    mailwarn: "mailwarn", None::<char>, false;
    no_empty_cmd_completion: "no_empty_cmd_completion", None::<char>, false;
    nocaseglob: "nocaseglob", None::<char>, false;
    nocasematch: "nocasematch", None::<char>, false;
    noexpand_translation: "noexpand_translation", None::<char>, false;
    nullglob: "nullglob", None::<char>, false;
    patsub_replacement: "patsub_replacement", None::<char>, true;
    progcomp: "progcomp", None::<char>, true;
    progcomp_alias: "progcomp_alias", None::<char>, false;
    promptvars: "promptvars", None::<char>, true;
    restricted_shell: "restricted_shell", None::<char>, false;
    shift_verbose: "shift_verbose", None::<char>, false;
    sourcepath: "sourcepath", None::<char>, true;
    varredir_close: "varredir_close", None::<char>, false;
    xpg_echo: "xpg_echo", None::<char>, false;
    // MITOS additions
    highlight: "highlight", None::<char>, true;
    autosuggest: "autosuggest", None::<char>, true;
});
