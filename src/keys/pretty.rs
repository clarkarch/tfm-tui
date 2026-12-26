//! Human-readable shortcut display text.
//!
//! The formatter is pure: it turns one canonical or configured shortcut
//! string into the short labels the Help poster shows. It owns no state and
//! reads no live keymap; callers pick the binding first.

/// Format one shortcut string for display, keeping `+` between its parts.
///
/// Modifier names become `Ctrl`, `Alt`, and `Shift`, named keys become their
/// short labels (`Enter`, `Esc`, `Del`, `Space`, `Tab`, `PgUp`, `PgDn`, `Home`,
/// `End`), arrows become `←↑↓→`, function keys become `F1` and up, and other
/// single characters are uppercased. Unknown multi-character parts stay as
/// written.
#[must_use]
pub fn pretty_shortcut(spec: &str) -> String {
    spec.split('+').map(pretty_part).collect::<Vec<_>>().join("+")
}

fn pretty_part(part: &str) -> String {
    if is_function_key(part) {
        return part.to_ascii_uppercase();
    }
    let lower = part.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "ctrl" | "control" => "Ctrl",
        "shift" => "Shift",
        "alt" | "meta" | "option" => "Alt",
        "return" | "enter" => "Enter",
        "escape" | "esc" => "Esc",
        "delete" | "del" => "Del",
        "backspace" => "Backspace",
        "space" => "Space",
        "tab" => "Tab",
        "pageup" | "pgup" => "PgUp",
        "pagedown" | "pgdown" => "PgDn",
        "plus" => "+",
        "minus" => "-",
        "period" => ".",
        "home" => "Home",
        "end" => "End",
        "up" => "↑",
        "down" => "↓",
        "left" => "←",
        "right" => "→",
        _ => {
            return if part.chars().count() == 1 { part.to_uppercase() } else { part.to_owned() };
        }
    };
    mapped.to_owned()
}

fn is_function_key(part: &str) -> bool {
    let mut chars = part.chars();
    matches!(chars.next(), Some('f' | 'F'))
        && chars.next().is_some_and(|character| character.is_ascii_digit())
        && chars.all(|character| character.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::pretty_shortcut;

    #[test]
    fn modifiers_use_their_short_labels() {
        assert_eq!(pretty_shortcut("ctrl+c"), "Ctrl+C");
        assert_eq!(pretty_shortcut("control+c"), "Ctrl+C");
        assert_eq!(pretty_shortcut("shift+a"), "Shift+A");
        assert_eq!(pretty_shortcut("alt+up"), "Alt+↑");
        assert_eq!(pretty_shortcut("meta+left"), "Alt+←");
        assert_eq!(pretty_shortcut("option+right"), "Alt+→");
    }

    #[test]
    fn function_keys_are_uppercased() {
        assert_eq!(pretty_shortcut("f1"), "F1");
        assert_eq!(pretty_shortcut("F5"), "F5");
        assert_eq!(pretty_shortcut("f12"), "F12");
    }

    #[test]
    fn named_keys_use_their_short_labels() {
        assert_eq!(pretty_shortcut("return"), "Enter");
        assert_eq!(pretty_shortcut("enter"), "Enter");
        assert_eq!(pretty_shortcut("escape"), "Esc");
        assert_eq!(pretty_shortcut("esc"), "Esc");
        assert_eq!(pretty_shortcut("delete"), "Del");
        assert_eq!(pretty_shortcut("del"), "Del");
        assert_eq!(pretty_shortcut("backspace"), "Backspace");
        assert_eq!(pretty_shortcut("space"), "Space");
        assert_eq!(pretty_shortcut("tab"), "Tab");
        assert_eq!(pretty_shortcut("pageup"), "PgUp");
        assert_eq!(pretty_shortcut("pgdown"), "PgDn");
        assert_eq!(pretty_shortcut("home"), "Home");
        assert_eq!(pretty_shortcut("end"), "End");
    }

    #[test]
    fn arrows_use_symbols() {
        assert_eq!(pretty_shortcut("left"), "←");
        assert_eq!(pretty_shortcut("up"), "↑");
        assert_eq!(pretty_shortcut("down"), "↓");
        assert_eq!(pretty_shortcut("right"), "→");
    }

    #[test]
    fn single_characters_are_uppercased() {
        assert_eq!(pretty_shortcut("a"), "A");
        assert_eq!(pretty_shortcut("q"), "Q");
        assert_eq!(pretty_shortcut("1"), "1");
        assert_eq!(pretty_shortcut("/"), "/");
    }

    #[test]
    fn parts_keep_plus_between_them() {
        assert_eq!(pretty_shortcut("ctrl+shift+z"), "Ctrl+Shift+Z");
        assert_eq!(pretty_shortcut("ctrl+alt+pgdown"), "Ctrl+Alt+PgDn");
        assert_eq!(pretty_shortcut("ctrl++"), "Ctrl++");
        assert_eq!(pretty_shortcut("ctrl+plus"), "Ctrl++");
        assert_eq!(pretty_shortcut("ctrl+-"), "Ctrl+-");
        assert_eq!(pretty_shortcut("ctrl+minus"), "Ctrl+-");
        assert_eq!(pretty_shortcut("ctrl+="), "Ctrl+=");
    }
}
