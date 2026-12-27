//! The syntax tree produced by the parser.

use std::cell::RefCell;
use std::rc::Rc;

/// A shell word: a run of segments that is expanded as a unit.
#[derive(Debug, Clone, Default)]
pub struct Word {
    pub segs: Vec<Seg>,
}

#[derive(Debug, Clone)]
pub enum Seg {
    /// Unquoted text; glob characters in it are active.
    Lit(String),
    /// Text that is quoted: no globbing, no splitting.
    Quoted(String),
    /// The inside of `"..."`.
    Dq(Vec<Seg>),
    /// `~` or `~user` (unquoted, expanded when it names a home directory).
    Tilde(String),
    Param(Box<Param>),
    /// `$(...)` or `` `...` ``
    Cmd(Rc<List>),
    /// `$((...))`
    Arith(Rc<Word>),
    /// `<(...)` (true) or `>(...)` (false)
    Proc(bool, Rc<List>),
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub sub: Option<Subscript>,
    /// `${!name}`
    pub indirect: bool,
    /// `${#name}`
    pub length: bool,
    pub op: POp,
}

#[derive(Debug, Clone)]
pub enum Subscript {
    /// `[@]`
    All,
    /// `[*]`
    Star,
    Index(Rc<Word>),
}

#[derive(Debug, Clone)]
pub enum Anchor {
    None,
    Start,
    End,
}

#[derive(Debug, Clone)]
pub enum POp {
    None,
    Default {
        colon: bool,
        word: Word,
    },
    Assign {
        colon: bool,
        word: Word,
    },
    Error {
        colon: bool,
        word: Word,
    },
    Alt {
        colon: bool,
        word: Word,
    },
    Trim {
        suffix: bool,
        long: bool,
        pat: Word,
    },
    Replace {
        all: bool,
        anchor: Anchor,
        pat: Word,
        rep: Option<Word>,
    },
    Case {
        upper: bool,
        all: bool,
        pat: Option<Word>,
    },
    Substr {
        off: Word,
        len: Option<Word>,
    },
    Transform(char),
    /// `${x~}` / `${x~~}`
    Toggle {
        all: bool,
    },
    /// `${!prefix*}` / `${!prefix@}`
    Prefix {
        star: bool,
    },
    /// A malformed expansion; reported when it is expanded.
    Bad(String),
}

#[derive(Debug, Clone, Default)]
pub struct List {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub and_or: AndOr,
    pub bg: bool,
    pub line: u32,
    /// Source text (kept for background jobs and when the parser is asked to keep it).
    pub text: Rc<str>,
}

#[derive(Debug, Clone)]
pub struct AndOr {
    pub first: Pipeline,
    pub rest: Vec<(bool /* true: && */, Pipeline)>,
}

#[derive(Debug, Clone)]
pub struct Pipeline {
    pub cmds: Vec<Rc<Command>>,
    /// For each command but the last: `|&` (stderr joins the pipe)
    pub err_pipe: Vec<bool>,
    pub negate: bool,
    /// `time`; the flag is `-p`
    pub time: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct Command {
    pub kind: Kind,
    pub redirs: Vec<Redir>,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Simple(Simple),
    Subshell(List),
    Group(List),
    If {
        arms: Vec<(List, List)>,
        otherwise: Option<List>,
    },
    While {
        cond: List,
        body: List,
        until: bool,
    },
    For {
        var: String,
        words: Option<Vec<Word>>,
        body: List,
    },
    ArithFor {
        init: Word,
        cond: Word,
        step: Word,
        body: List,
    },
    Select {
        var: String,
        words: Option<Vec<Word>>,
        body: List,
    },
    Case {
        word: Word,
        arms: Vec<CaseArm>,
    },
    Function {
        name: String,
        body: Rc<Command>,
    },
    Arith(Word),
    Cond(Cond),
    Coproc {
        name: Option<String>,
        body: Rc<Command>,
    },
}

#[derive(Debug, Clone)]
pub struct CaseArm {
    pub pats: Vec<Word>,
    pub body: List,
    pub end: CaseEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseEnd {
    Break,
    Fall,
    Test,
}

#[derive(Debug, Clone, Default)]
pub struct Simple {
    pub assigns: Vec<Assign>,
    pub args: Vec<Arg>,
    /// the command is one of declare, typeset, local, export, readonly
    pub decl: bool,
}

#[derive(Debug, Clone)]
pub enum Arg {
    Word(Word),
    /// an assignment-looking argument of a declaration command
    Assign(Assign),
}

#[derive(Debug, Clone)]
pub struct Assign {
    pub name: String,
    pub sub: Option<Rc<Word>>,
    pub append: bool,
    pub value: AssignVal,
}

#[derive(Debug, Clone)]
pub enum AssignVal {
    Scalar(Word),
    Array(Vec<ArrayElem>),
}

#[derive(Debug, Clone)]
pub struct ArrayElem {
    pub key: Option<Word>,
    pub val: Word,
    /// `[k]+=v`
    pub append: bool,
}

#[derive(Debug, Clone)]
pub enum RFd {
    Default,
    Num(i32),
    Var(String),
}

#[derive(Debug, Clone)]
pub struct Redir {
    pub fd: RFd,
    pub kind: RKind,
    pub line: u32,
}

#[derive(Debug, Clone)]
pub enum RKind {
    In(Word),
    Out(Word),
    Append(Word),
    Clobber(Word),
    InOut(Word),
    DupIn(Word),
    DupOut(Word),
    OutErr(Word),
    AppendErr(Word),
    Here(Rc<RefCell<Heredoc>>),
    HereStr(Word),
}

#[derive(Debug, Clone, Default)]
pub struct Heredoc {
    pub delim: String,
    pub quoted: bool,
    pub strip: bool,
    pub body: Word,
}

#[derive(Debug, Clone)]
pub enum Cond {
    Not(Box<Cond>),
    And(Box<Cond>, Box<Cond>),
    Or(Box<Cond>, Box<Cond>),
    Unary(String, Word),
    Binary(Word, String, Word),
    Word(Word),
}

impl Word {
    pub fn lit(s: &str) -> Word {
        Word {
            segs: vec![Seg::Lit(s.to_string())],
        }
    }

    /// The text of the word when it consists only of unquoted literal text.
    pub fn as_literal(&self) -> Option<&str> {
        match self.segs.as_slice() {
            [Seg::Lit(s)] => Some(s),
            _ => None,
        }
    }

    /// The text of a word that has no expansions at all (quotes removed).
    pub fn as_plain(&self) -> Option<String> {
        let mut out = String::new();
        for s in &self.segs {
            match s {
                Seg::Lit(t) | Seg::Quoted(t) => out.push_str(t),
                Seg::Dq(v) => {
                    for x in v {
                        match x {
                            Seg::Quoted(t) | Seg::Lit(t) => out.push_str(t),
                            _ => return None,
                        }
                    }
                }
                _ => return None,
            }
        }
        Some(out)
    }

    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }
}
