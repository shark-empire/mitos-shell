//! The conditional command `[[ ... ]]`.

use super::ast::*;
use super::*;

const UNARY: &[&str] = &[
    "-a", "-b", "-c", "-d", "-e", "-f", "-g", "-h", "-k", "-p", "-r", "-s", "-t", "-u", "-w", "-x",
    "-G", "-L", "-N", "-O", "-S", "-z", "-n", "-o", "-v", "-R",
];
const BINARY: &[&str] = &[
    "==", "=", "!=", "=~", "<", ">", "-eq", "-ne", "-lt", "-le", "-gt", "-ge", "-nt", "-ot", "-ef",
];

impl Parser {
    /// After `[[`.
    pub(crate) fn parse_cond(&mut self) -> PResult<Cond> {
        let e = self.cond_or()?;
        self.cond_ws();
        if self.at_cond_end() {
            self.next();
            self.next();
            Ok(e)
        } else if self.peek().is_none() {
            Err(self.unexpected_eof())
        } else {
            let mut err = self.error("syntax error in conditional expression".to_string(), false);
            let tok = self.scan_cond_token();
            if !tok.is_empty() {
                err.msg = format!(
                    "syntax error in conditional expression: unexpected token `{}'",
                    tok
                );
            }
            Err(err)
        }
    }

    fn cond_ws(&mut self) {
        self.skip_newlines();
    }

    fn at_cond_end(&self) -> bool {
        self.looking_at("]]") && self.peek_at(2).is_none_or(is_meta)
    }

    fn scan_cond_token(&self) -> String {
        let mut i = self.pos;
        let mut t = String::new();
        while i < self.s.len() && !is_meta(self.s[i]) {
            t.push(self.s[i]);
            i += 1;
        }
        if t.is_empty() {
            if let Some(&c) = self.s.get(i) {
                t.push(c);
            }
        }
        t
    }

    fn cond_or(&mut self) -> PResult<Cond> {
        let mut left = self.cond_and()?;
        loop {
            self.cond_ws();
            if self.looking_at("||") {
                self.next();
                self.next();
                let r = self.cond_and()?;
                left = Cond::Or(Box::new(left), Box::new(r));
            } else {
                return Ok(left);
            }
        }
    }

    fn cond_and(&mut self) -> PResult<Cond> {
        let mut left = self.cond_not()?;
        loop {
            self.cond_ws();
            if self.looking_at("&&") {
                self.next();
                self.next();
                let r = self.cond_not()?;
                left = Cond::And(Box::new(left), Box::new(r));
            } else {
                return Ok(left);
            }
        }
    }

    fn cond_not(&mut self) -> PResult<Cond> {
        self.cond_ws();
        if self.peek() == Some('!') && self.peek_at(1).is_some_and(|c| is_blank(c) || c == '\n') {
            self.next();
            let e = self.cond_not()?;
            return Ok(Cond::Not(Box::new(e)));
        }
        self.cond_primary()
    }

    fn cond_word(&mut self) -> PResult<Word> {
        self.cond_ws();
        if self.at_cond_end() || self.peek().is_none() {
            return Err(if self.peek().is_none() {
                self.unexpected_eof()
            } else {
                self.error("syntax error in conditional expression".to_string(), false)
            });
        }
        match self.read_word()? {
            Some(w) => Ok(w),
            None => {
                let tok = self.scan_cond_token();
                let tok = if tok.is_empty() {
                    self.peek().map(|c| c.to_string()).unwrap_or_default()
                } else {
                    tok
                };
                Err(self.error(
                    format!(
                        "syntax error in conditional expression: unexpected token `{}'",
                        tok
                    ),
                    false,
                ))
            }
        }
    }

    /// An operator-looking token at the cursor that is not a word (for `<` and `>`).
    fn cond_peek_binary(&mut self) -> Option<String> {
        self.skip_blank();
        if self.peek() == Some('<') && self.peek_at(1) != Some('<') && self.peek_at(1) != Some('&')
        {
            return Some("<".into());
        }
        if self.peek() == Some('>') && self.peek_at(1) != Some('>') && self.peek_at(1) != Some('&')
        {
            return Some(">".into());
        }
        let m = self.mark();
        let mut t = String::new();
        while let Some(c) = self.peek() {
            if is_meta(c) || matches!(c, '\'' | '"' | '\\' | '$' | '`') {
                break;
            }
            t.push(c);
            self.next();
        }
        self.reset(m);
        if BINARY.contains(&t.as_str()) {
            Some(t)
        } else {
            None
        }
    }

    fn cond_primary(&mut self) -> PResult<Cond> {
        self.cond_ws();
        if self.peek() == Some('(') {
            self.next();
            let e = self.cond_or()?;
            self.cond_ws();
            if !self.eat(')') {
                return Err(if self.peek().is_none() {
                    self.unexpected_eof()
                } else {
                    self.error("syntax error in conditional expression".to_string(), false)
                });
            }
            return Ok(e);
        }
        let first = self.cond_word()?;
        // unary operator: `-f file`
        if let Some(op) = first.as_literal() {
            if UNARY.contains(&op) {
                let m = self.mark();
                self.skip_blank();
                let next_is_operand = !(self.peek().is_none()
                    || self.at_cond_end()
                    || self.looking_at("&&")
                    || self.looking_at("||")
                    || self.peek() == Some(')')
                    || self.peek() == Some('\n'));
                let binary_next = if next_is_operand {
                    self.cond_peek_binary().is_some()
                } else {
                    false
                };
                // `[[ -f == x ]]` treats -f as a plain word compared with x
                if next_is_operand && !binary_next {
                    self.reset(m);
                    let arg = self.cond_word()?;
                    return Ok(Cond::Unary(op.to_string(), arg));
                }
                if next_is_operand && binary_next {
                    // `-n == -n`: operator in the middle makes this a binary test
                    self.reset(m);
                } else {
                    self.reset(m);
                }
            }
        }
        self.skip_blank();
        if let Some(op) = self.cond_peek_binary() {
            // consume the operator
            for _ in 0..op.chars().count() {
                self.next();
            }
            let rhs = if op == "=~" {
                self.read_regex_word()?.ok_or_else(|| {
                    self.error("syntax error in conditional expression".to_string(), false)
                })?
            } else {
                self.cond_word()?
            };
            return Ok(Cond::Binary(first, op, rhs));
        }
        Ok(Cond::Word(first))
    }
}
