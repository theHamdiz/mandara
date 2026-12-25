//! Pinnacle (<https://github.com/pinnacle-comp/pinnacle>): the one line a
//! person adds to their config program to start Mandara with it. Pinnacle's
//! config is a Rust or Lua program of the person's own, so Mandara shows
//! the line for either and writes nothing.
//!
//! Both lines were run as written by a real Pinnacle 0.2.2, from a config
//! in each language: they start the program once, and not again when the
//! config is reloaded.

/// For a Rust config, anywhere in its `config` function.
pub fn rust_start(mandara: &str) -> String {
    format!("pinnacle_api::process::Command::new({mandara:?}).once().spawn();")
}

/// For a Lua config, inside `Pinnacle.setup`.
pub fn lua_start(mandara: &str) -> String {
    let quoted = mandara.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    format!("require(\"pinnacle.process\").spawn_once(\"{quoted}\")")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_quoted_for_each_language() {
        assert_eq!(rust_start("mandara"), "pinnacle_api::process::Command::new(\"mandara\").once().spawn();");
        assert_eq!(lua_start("mandara"), "require(\"pinnacle.process\").spawn_once(\"mandara\")");
        assert_eq!(lua_start("/a \"b\"/mandara"), "require(\"pinnacle.process\").spawn_once(\"/a \\\"b\\\"/mandara\")");
        assert_eq!(rust_start("/a \"b\"/mandara"), "pinnacle_api::process::Command::new(\"/a \\\"b\\\"/mandara\").once().spawn();");
    }

    #[test]
    fn the_install_guide_shows_the_same_lines() {
        let guide = include_str!("../../../docs/install.md");
        assert!(guide.contains(&rust_start("mandara")) && guide.contains(&lua_start("mandara")));
    }
}
