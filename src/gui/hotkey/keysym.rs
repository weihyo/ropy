//! Key names shared by Linux shortcut backends.

pub(super) fn keysym(code: &str) -> Option<String> {
    if let Some(key) = code.strip_prefix("Key")
        && matches!(key.as_bytes(), [b'A'..=b'Z'])
    {
        return Some(key.to_owned());
    }
    if let Some(digit) = code.strip_prefix("Digit")
        && matches!(digit.as_bytes(), [b'0'..=b'9'])
    {
        return Some(digit.to_owned());
    }
    if code
        .strip_prefix('F')
        .is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)))
    {
        return Some(code.to_owned());
    }
    Some(
        match code {
            "Enter" => "Return",
            "Space" => "space",
            "Tab" => "Tab",
            "Escape" => "Escape",
            "Backspace" => "BackSpace",
            "Delete" => "Delete",
            "Insert" => "Insert",
            "Home" => "Home",
            "End" => "End",
            "PageUp" => "Prior",
            "PageDown" => "Next",
            "ArrowUp" => "Up",
            "ArrowDown" => "Down",
            "ArrowLeft" => "Left",
            "ArrowRight" => "Right",
            "Minus" => "minus",
            "Equal" => "equal",
            "Comma" => "comma",
            "Period" => "period",
            "Slash" => "slash",
            "Backslash" => "backslash",
            "Semicolon" => "semicolon",
            "Quote" => "apostrophe",
            "Backquote" => "grave",
            "BracketLeft" => "bracketleft",
            "BracketRight" => "bracketright",
            _ => return None,
        }
        .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::keysym;

    #[rstest]
    #[case("KeyD", Some("D"))]
    #[case("Digit5", Some("5"))]
    #[case("KeyboardLayoutSelect", None)]
    #[case("KeyboardBacklightToggle", None)]
    #[case("Key", None)]
    #[case("Keyd", None)]
    #[case("Digit", None)]
    #[case("Digit10", None)]
    fn test_keysym_prefix_codes_require_single_letter_or_digit(
        #[case] code: &str,
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(keysym(code).as_deref(), expected);
    }
}
