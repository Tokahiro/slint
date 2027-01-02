// Copyright © SixtyFPS GmbH <info@slint.dev>
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! What a key press types on Windows, where winit's logical key doesn't tell.

use i_slint_core::SharedString;
use winit::keyboard::{Key, NamedKey};

/// Returns the text Windows typed for a press of `logical_key`.
/// Returns `None` if the logical key alone says what the key does.
///
/// `text` and `text_with_all_modifiers` are the fields of winit's key event.
pub(crate) fn typed_text(
    logical_key: &Key,
    text: Option<&str>,
    text_with_all_modifiers: Option<&str>,
) -> Option<SharedString> {
    match logical_key {
        Key::Character(character) => {
            // With Ctrl, Windows types a control character for a key that stands for a Latin letter.
            // Layouts for other scripts have such keys too, and shortcuts are made of Latin letters.
            let latin_letter = text_with_all_modifiers
                .and_then(|text| text.parse::<char>().ok())
                .filter(|c| ('\u{1}'..='\u{1a}').contains(c))
                .map(|c| char::from(c as u8 - 1 + b'a'));
            match latin_letter {
                Some(letter) if !character.chars().all(|c| c.is_ascii_alphabetic()) => {
                    Some(letter.into())
                }
                // A dead key that doesn't combine with this key types its accent first.
                _ => text.map(SharedString::from),
            }
        }
        // After a dead key, Space types the accent.
        Key::Named(NamedKey::Space) => text.map(SharedString::from),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_of_a_key() {
        let character = |text: &str| Key::Character(text.into());
        let space = Key::Named(NamedKey::Space);
        let enter = Key::Named(NamedKey::Enter);
        for (what, key, text, text_with_all_modifiers, expected) in [
            ("v", character("v"), Some("v"), Some("v"), Some("v")),
            ("Space", space.clone(), Some(" "), Some(" "), Some(" ")),
            ("^ and Space", space.clone(), Some("^"), Some("^"), Some("^")),
            ("^ and e", character("ê"), Some("ê"), Some("ê"), Some("ê")),
            ("^ and 2", character("2"), Some("^2"), Some("^2"), Some("^2")),
            ("Ctrl+V", character("v"), Some("v"), Some("\u{16}"), Some("v")),
            ("Ctrl+Shift+V", character("V"), Some("V"), Some("\u{16}"), Some("V")),
            ("Ctrl+V, Russian", character("м"), Some("м"), Some("\u{16}"), Some("v")),
            ("Ctrl+Q, Greek", character(";"), Some(";"), Some("\u{11}"), Some("q")),
            ("Ctrl+[", character("["), Some("["), Some("\u{1b}"), Some("[")),
            ("Enter", enter, Some("\r"), Some("\r"), None),
            ("a release", space, None, None, None),
        ] {
            assert_eq!(
                typed_text(&key, text, text_with_all_modifiers).as_deref(),
                expected,
                "{what}"
            );
        }
    }
}
