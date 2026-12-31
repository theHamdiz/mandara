//! Keep search editing, result navigation and unrelated fields distinct.

// AI agents: follow the rules for plugin code in docs/performance.md.

#[derive(Debug, PartialEq)]
pub(super) enum Action { Ignore, Results, Move(isize), Activate }

pub(super) fn action(key: &str, panel: bool, search: bool, unmodified: bool) -> Action {
    if !unmodified { return Action::Ignore; }
    // Down from the search box goes into the results, like Tab.
    if search && matches!(key, "tab" | "down") { return Action::Results; }
    if !panel { return Action::Ignore; }
    match key {
        "up" => Action::Move(-1),
        "down" => Action::Move(1),
        "enter" => Action::Activate,
        _ => Action::Ignore,
    }
}

/// Typing a character on the results starts a search with it. `typed` is
/// the key's text when no Ctrl, Alt or Super is held (Shift may be).
pub(super) fn typed(panel: bool, typed: Option<&str>) -> Option<&str> {
    typed.filter(|text| panel && !text.trim().is_empty() && text.chars().all(|c| !c.is_control()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_can_return_to_results_without_activating_a_copy() {
        assert_eq!(action("tab", false, true, true), Action::Results);
        assert_eq!(action("down", false, true, true), Action::Results, "Down leaves the search for the results");
        for key in ["up", "enter"] {
            assert_eq!(action(key, false, true, true), Action::Ignore);
        }
        assert_eq!(action("down", true, false, true), Action::Move(1));
        assert_eq!(action("enter", true, false, true), Action::Activate);
    }

    #[test]
    fn typing_on_the_results_searches() {
        assert_eq!(typed(true, Some("a")), Some("a"));
        assert_eq!(typed(true, Some("É")), Some("É"), "Shift and dead keys still type");
        assert_eq!(typed(false, Some("a")), None, "a focused field keeps its own typing");
        assert_eq!(typed(true, Some("\u{8}")), None, "control characters are not text");
        assert_eq!(typed(true, None), None);
        assert_eq!(typed(true, Some(" ")), None, "a search starts with something to search for");
    }

    #[test]
    fn naming_fields_and_modified_keys_keep_their_own_input() {
        for key in ["tab", "up", "down", "enter"] {
            assert_eq!(action(key, false, false, true), Action::Ignore);
            assert_eq!(action(key, true, false, false), Action::Ignore);
        }
    }
}
