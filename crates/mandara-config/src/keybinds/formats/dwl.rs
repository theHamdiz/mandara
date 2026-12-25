//! dwl's shortcuts are compiled into it from `config.h`, so there is no
//! file to read or edit them in.

use anyhow::Result;

use crate::keybinds::{Binding, ShortcutFormat};

pub(super) struct Dwl;

impl ShortcutFormat for Dwl {
    fn parse(&self, _: &str) -> Result<Vec<Binding>> {
        Ok(Vec::new())
    }
}
