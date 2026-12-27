//! History and line-editing built-ins (not written yet).
use super::*;

impl Shell {
    fn unavailable(&mut self, name: &str) -> R<i32> {
        self.builtin_msg(name, "not available in this build yet");
        Ok(1)
    }
    pub fn bi_history(&mut self, _args: &[String]) -> R<i32> {
        self.unavailable("history")
    }
    pub fn bi_fc(&mut self, _args: &[String]) -> R<i32> {
        self.unavailable("fc")
    }
    pub fn bi_bind(&mut self, _args: &[String]) -> R<i32> {
        self.unavailable("bind")
    }
    pub fn bi_complete(&mut self, _args: &[String]) -> R<i32> {
        self.unavailable("complete")
    }
    pub fn bi_compgen(&mut self, _args: &[String]) -> R<i32> {
        self.unavailable("compgen")
    }
    pub fn bi_compopt(&mut self, _args: &[String]) -> R<i32> {
        self.unavailable("compopt")
    }
    pub fn expand_history(&mut self, _line: &str) -> Result<Option<String>, ()> {
        Ok(None)
    }
}
