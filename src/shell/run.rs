//! Running text: scripts, `-c` strings, `eval`, `source`.

use super::*;
use crate::parser::{ParseError, Parser};

/// How far `run_chunk` got with a piece of input.
pub enum Partial {
    /// Everything was parsed and run; the last status.
    Done(i32),
    /// The text ends inside a command: read more lines and give `rest` (which starts on `line`)
    /// back together with them.
    More { rest: String, line: u32 },
}

impl Shell {
    pub fn parser_options(&self) -> crate::parser::Options {
        crate::parser::Options {
            extglob: self.shopts.extglob,
            expand_aliases: self.shopts.expand_aliases,
            posix: self.opts.posix,
            keep_text: true,
        }
    }

    /// Parses and runs `text` one command line at a time.
    pub fn run_text(&mut self, text: &str, name: &str, first_line: u32, kind: SrcKind) -> R<i32> {
        let saved_lineno = self.lineno;
        let mut parser = Parser::new(text, first_line, self.parser_options());
        let mut status = 0;
        let mut last_pos = 0usize;
        loop {
            parser.set_aliases(self.aliases.clone());
            parser.set_options(self.parser_options());
            match parser.next_unit() {
                Ok(None) => break,
                Ok(Some((list, line))) => {
                    if self.opts.verbose && kind != SrcKind::Eval {
                        let end = parser.position();
                        let chunk = parser.source_slice(last_pos, end);
                        self.err(&chunk);
                        last_pos = end;
                    } else {
                        last_pos = parser.position();
                    }
                    self.lineno = line;
                    match self.run_list(&list) {
                        Ok(s) => status = s,
                        Err(Ctl::Abort) => status = self.status,
                        Err(e) => {
                            self.lineno = saved_lineno;
                            return Err(e);
                        }
                    }
                    self.status = status;
                }
                Err(e) => {
                    self.report_syntax_error(&e, name, kind, text);
                    self.status = 2;
                    self.lineno = saved_lineno;
                    return match kind {
                        SrcKind::Eval => Ok(2),
                        SrcKind::File if self.source_depth > 0 => Ok(2),
                        _ => {
                            if self.mode.interactive {
                                Ok(2)
                            } else {
                                Err(Ctl::Exit(2))
                            }
                        }
                    };
                }
            }
        }
        self.lineno = saved_lineno;
        Ok(status)
    }

    /// Parses and runs as much of `text` as forms complete commands. With `stream`, a command
    /// that is merely unfinished is handed back as `Partial::More` instead of being an error.
    pub fn run_chunk(
        &mut self,
        text: &str,
        name: &str,
        first_line: u32,
        kind: SrcKind,
        stream: bool,
    ) -> R<Partial> {
        let saved_lineno = self.lineno;
        let mut parser = Parser::new(text, first_line, self.parser_options());
        let mut status = self.status;
        let mut last_pos = 0usize;
        loop {
            parser.set_aliases(self.aliases.clone());
            parser.set_options(self.parser_options());
            let start = parser.position();
            let line_before = parser.line();
            match parser.next_unit() {
                Ok(None) => break,
                Ok(Some((list, line))) => {
                    if self.opts.verbose && kind != SrcKind::Eval {
                        let end = parser.position();
                        let chunk = parser.source_slice(last_pos, end);
                        self.err(&chunk);
                        last_pos = end;
                    } else {
                        last_pos = parser.position();
                    }
                    self.lineno = line;
                    if kind == SrcKind::Stdin {
                        self.command_number += 1;
                    }
                    match self.run_list(&list) {
                        Ok(s) => status = s,
                        Err(Ctl::Abort) => status = self.status,
                        Err(e) => {
                            self.lineno = saved_lineno;
                            return Err(e);
                        }
                    }
                    self.status = status;
                }
                Err(e) => {
                    if stream && e.incomplete {
                        self.lineno = saved_lineno;
                        return Ok(Partial::More {
                            rest: parser.source_slice(start, usize::MAX),
                            line: line_before,
                        });
                    }
                    self.report_syntax_error(&e, name, kind, text);
                    self.status = 2;
                    self.lineno = saved_lineno;
                    if self.mode.interactive {
                        return Ok(Partial::Done(2));
                    }
                    return Err(Ctl::Exit(2));
                }
            }
        }
        self.lineno = saved_lineno;
        Ok(Partial::Done(status))
    }

    /// Whether `text` is a finished command (or several), without running anything.
    pub fn text_is_complete(&mut self, text: &str) -> bool {
        let mut parser = Parser::new(text, 1, self.parser_options());
        loop {
            parser.set_aliases(self.aliases.clone());
            match parser.next_unit() {
                Ok(None) => return true,
                Ok(Some(_)) => {}
                Err(e) => return !e.incomplete,
            }
        }
    }

    pub fn report_syntax_error(&mut self, e: &ParseError, name: &str, kind: SrcKind, text: &str) {
        let prefix = match kind {
            SrcKind::CommandString => {
                format!("{}: -c: line {}: ", basename_keep(&self.arg0), e.line)
            }
            SrcKind::Eval => {
                if self.mode.interactive && self.source_depth == 0 && self.func_depth() == 0 {
                    format!("{}: eval: line {}: ", basename_keep(&self.arg0), e.line)
                } else {
                    format!("{}: eval: line {}: ", self.current_file(), e.line)
                }
            }
            SrcKind::Stdin if self.mode.interactive => format!("{}: ", basename_keep(&self.arg0)),
            _ => {
                if self.mode.interactive && self.source_depth == 0 && name == self.arg0 {
                    format!("{}: ", basename_keep(&self.arg0))
                } else {
                    format!("{}: line {}: ", name, e.line)
                }
            }
        };
        let mut out = format!("{}{}\n", prefix, e.msg);
        if let Some(ctx) = &e.context {
            out.push_str(&format!("{}`{}'\n", prefix, ctx));
        }
        self.err(&out);
        let _ = text;
    }

    /// `eval`-style execution of a string in the current context.
    pub fn eval_string(&mut self, text: &str) -> R<i32> {
        self.eval_depth += 1;
        self.ps4_depth += 1;
        let r = self.run_text(text, "eval", 1, SrcKind::Eval);
        self.ps4_depth -= 1;
        self.eval_depth -= 1;
        r
    }

    /// Reads and runs a file as `source` does. `args` replace the positional parameters when given.
    pub fn source_file(&mut self, path: &str, args: Option<Vec<String>>) -> R<i32> {
        let data = match std::fs::read(bytes::path(path)) {
            Ok(d) => d,
            Err(e) => {
                self.builtin_msg_for(path, &e);
                return Ok(1);
            }
        };
        self.source_data(path, data, args)
    }

    fn builtin_msg_for(&mut self, path: &str, e: &std::io::Error) {
        self.msg(&format!("{}: {}", path, sys::io_message(e)));
    }

    pub fn source_data(&mut self, path: &str, data: Vec<u8>, args: Option<Vec<String>>) -> R<i32> {
        if self.source_depth >= 1000 {
            self.msg(&format!("{}: maximum source nesting level exceeded", path));
            return Ok(1);
        }
        let text = bytes::decode_vec(data);
        let saved_args = match args {
            Some(a) => Some(std::mem::replace(&mut self.args, a)),
            None => None,
        };
        self.frames.push(Frame {
            name: "source".to_string(),
            kind: FrameKind::Source,
            call_line: self.lineno,
            caller_file: self.current_file().to_string(),
            saved_args: None,
        });
        self.src_stack.push(path.to_string());
        self.source_depth += 1;
        let saved_loop = self.loop_depth;
        let r = self.run_text(&text, path, 1, SrcKind::File);
        self.loop_depth = saved_loop;
        self.source_depth -= 1;
        self.src_stack.pop();
        self.frames.pop();
        if let Some(a) = saved_args {
            self.args = a;
        }
        match r {
            Err(Ctl::Return(n)) => Ok(n),
            other => other,
        }
    }
}

fn basename_keep(s: &str) -> &str {
    s
}
