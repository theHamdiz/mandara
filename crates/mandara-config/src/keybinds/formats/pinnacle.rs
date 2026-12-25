//! Pinnacle's shortcuts live in the person's own config program (Rust or
//! Lua), so there is no file to list them from: `pinnacle.toml` only names
//! that program. The shortcut sheet asks the running compositor instead.

use anyhow::Result;

use crate::keybinds::{Binding, ShortcutFormat};

pub(super) struct Pinnacle;

impl ShortcutFormat for Pinnacle {
    fn parse(&self, _: &str) -> Result<Vec<Binding>> {
        Ok(Vec::new())
    }
}
