//! Zoolander (<https://docs.otter-shell.org/zoolander/>): the one line a
//! person adds to their Lua config to start Mandara with it. The config is a
//! program of the person's own, so Mandara shows the line and writes nothing.

/// For `init.lua`, as Zoolander documents its startup programs: run once per
/// compositor run, and not again when the config is reloaded.
pub fn lua_start(mandara: &str) -> String {
    let quoted = mandara.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r");
    format!("zl.on(\"startup\", function() zl.exec_command(\"{quoted}\") end)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_quoted_for_lua() {
        assert_eq!(lua_start("mandara"), "zl.on(\"startup\", function() zl.exec_command(\"mandara\") end)");
        assert_eq!(lua_start("'/a \"b\"/mandara'"), "zl.on(\"startup\", function() zl.exec_command(\"'/a \\\"b\\\"/mandara'\") end)");
    }

    /// A raw line break of either kind would end the Lua string.
    #[test]
    fn line_breaks_stay_inside_the_lua_string() {
        assert_eq!(lua_start("a\r\nb"), "zl.on(\"startup\", function() zl.exec_command(\"a\\r\\nb\") end)");
    }

    #[test]
    fn the_install_guide_shows_the_same_line() {
        assert!(include_str!("../../../docs/install.md").contains(&lua_start("mandara")));
    }
}
