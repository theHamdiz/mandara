//! Zoolander's shortcuts are made by the person's own Lua config, so its
//! file can't say which there are: the shortcut sheet asks the running
//! compositor instead.

use anyhow::Result;

use crate::keybinds::{Binding, ShortcutFormat};

pub(super) struct Zoolander;

impl ShortcutFormat for Zoolander {
    fn parse(&self, _: &str) -> Result<Vec<Binding>> {
        Ok(Vec::new())
    }
}
