//! `allow`, `deny` and `permissions` (the permission client is not written yet).
use super::*;

impl Shell {
    pub fn bi_allow(&mut self, name: &str, _args: &[String]) -> R<i32> {
        self.builtin_msg(name, "not available in this build yet");
        Ok(1)
    }
    pub fn bi_permissions(&mut self, _args: &[String]) -> R<i32> {
        self.builtin_msg("permissions", "not available in this build yet");
        Ok(1)
    }
}
