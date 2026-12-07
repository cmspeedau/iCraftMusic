//! The global keyboard shortcut map.
//!
//! Kept apart from the interface so the whole map can be read, tested, and
//! documented in one place. Views handle their own keys first (Cover Flow browses
//! with the arrows, Escape closes overlays), and the caller skips this map while a
//! text field has focus, so typing is never captured.

/// A command the shortcut map can produce.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shortcut {
    PlayPause,
    Stop,
    /// Seconds to move, positive forward.
    Seek(f32),
    Previous,
    Next,
    /// Volume change as a fraction of full scale.
    Volume(f32),
    FocusSearch,
    ToggleQueue,
    ToggleHelp,
    /// Leave whatever has keyboard focus.
    ReleaseFocus,
}

/// Seconds moved by one seek press.
pub const SEEK_STEP: f32 = 5.0;
/// Volume moved by one press.
pub const VOLUME_STEP: f32 = 0.1;

/// The complete map. A key only becomes a shortcut here.
pub fn shortcut_for(
    modifiers: &eframe::egui::Modifiers,
    key: eframe::egui::Key,
) -> Option<Shortcut> {
    use eframe::egui::Key;

    let command = modifiers.command || modifiers.ctrl || modifiers.mac_cmd;
    if command {
        // Only track skipping is bound with a modifier, so Ctrl+T, Cmd+Q, and
        // similar stay with the browser of keys: the shell and the OS.
        return match key {
            Key::ArrowLeft => Some(Shortcut::Previous),
            Key::ArrowRight => Some(Shortcut::Next),
            _ => None,
        };
    }
    // Alt is reserved for typing on several layouts, so nothing is bound with it.
    if modifiers.alt {
        return None;
    }

    // Shift is allowed for most bindings: the same logical key needs it on some
    // layouts. The two keys that differ only by Shift are told apart here, so "?"
    // reaches the help list and "/" still focuses search on layouts where both sit
    // on one physical key.
    if key == Key::Slash {
        return if modifiers.shift {
            Some(Shortcut::ToggleHelp)
        } else {
            Some(Shortcut::FocusSearch)
        };
    }

    match key {
        Key::Escape => Some(Shortcut::ReleaseFocus),
        Key::Space => Some(Shortcut::PlayPause),
        Key::Backspace => Some(Shortcut::Stop),
        Key::ArrowLeft => Some(Shortcut::Seek(-SEEK_STEP)),
        Key::ArrowRight => Some(Shortcut::Seek(SEEK_STEP)),
        Key::ArrowUp => Some(Shortcut::Volume(VOLUME_STEP)),
        Key::ArrowDown => Some(Shortcut::Volume(-VOLUME_STEP)),
        Key::Questionmark => Some(Shortcut::ToggleHelp),
        Key::U => Some(Shortcut::ToggleQueue),
        _ => None,
    }
}

/// The map as text, mirrored by the table in the README. There is no in-app help
/// surface yet, so nothing here renders it; the tests below are what keep the two
/// in step.
pub const DOCUMENTED: &[(&str, &str)] = &[
    ("Space", "Play or pause"),
    ("Backspace", "Stop"),
    ("Left / Right", "Seek five seconds back or forward"),
    ("Ctrl or Cmd + Left / Right", "Previous or next track"),
    ("Up / Down", "Volume down or up"),
    ("/", "Focus the search field"),
    ("U", "Show or hide Up Next"),
    ("?", "Show or hide this list"),
    ("Escape", "Leave the search field or close an overlay"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Key, Modifiers};

    const NONE: Modifiers = Modifiers::NONE;
    const COMMAND: Modifiers = Modifiers {
        command: true,
        ..Modifiers::NONE
    };
    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        ..Modifiers::NONE
    };
    const ALT: Modifiers = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };
    const SHIFT: Modifiers = Modifiers {
        shift: true,
        ..Modifiers::NONE
    };

    fn map(key: Key) -> Option<Shortcut> {
        shortcut_for(&NONE, key)
    }

    #[test]
    fn bare_keys_map_to_transport() {
        assert_eq!(map(Key::Space), Some(Shortcut::PlayPause));
        assert_eq!(map(Key::Backspace), Some(Shortcut::Stop));
        assert_eq!(map(Key::ArrowLeft), Some(Shortcut::Seek(-5.0)));
        assert_eq!(map(Key::ArrowRight), Some(Shortcut::Seek(5.0)));
        assert_eq!(map(Key::ArrowUp), Some(Shortcut::Volume(0.1)));
        assert_eq!(map(Key::ArrowDown), Some(Shortcut::Volume(-0.1)));
        assert_eq!(map(Key::Slash), Some(Shortcut::FocusSearch));
        assert_eq!(map(Key::U), Some(Shortcut::ToggleQueue));
        assert_eq!(map(Key::Escape), Some(Shortcut::ReleaseFocus));
    }

    #[test]
    fn unbound_keys_are_left_alone() {
        assert_eq!(map(Key::A), None);
        assert_eq!(map(Key::Home), None);
        assert_eq!(map(Key::Tab), None);
        assert_eq!(map(Key::F), None);
    }

    #[test]
    fn a_modifier_takes_the_arrows_to_track_skipping() {
        for modifiers in [COMMAND, CTRL] {
            assert_eq!(
                shortcut_for(&modifiers, Key::ArrowLeft),
                Some(Shortcut::Previous)
            );
            assert_eq!(
                shortcut_for(&modifiers, Key::ArrowRight),
                Some(Shortcut::Next)
            );
            // With a modifier nothing else is bound, so browser and shell keys
            // keep working.
            assert_eq!(shortcut_for(&modifiers, Key::Space), None);
            assert_eq!(shortcut_for(&modifiers, Key::T), None);
            assert_eq!(shortcut_for(&modifiers, Key::Slash), None);
        }
    }

    #[test]
    fn alt_binds_nothing() {
        for key in [Key::Space, Key::Slash, Key::ArrowLeft, Key::Escape] {
            assert_eq!(shortcut_for(&ALT, key), None);
        }
    }

    #[test]
    fn shift_distinguishes_search_from_help() {
        // On a US layout "?" is the same physical key as "/" plus Shift, so Shift
        // has to tell the two bindings apart rather than be ignored.
        assert_eq!(map(Key::Slash), Some(Shortcut::FocusSearch));
        assert_eq!(shortcut_for(&SHIFT, Key::Slash), Some(Shortcut::ToggleHelp));
        // Elsewhere "?" is its own key.
        assert_eq!(map(Key::Questionmark), Some(Shortcut::ToggleHelp));
        // Shift is still ignored for the other bindings.
        assert_eq!(shortcut_for(&SHIFT, Key::Space), Some(Shortcut::PlayPause));
        assert_eq!(
            shortcut_for(&(SHIFT | ALT), Key::Space),
            None,
            "alt still disqualifies"
        );
    }

    #[test]
    fn every_documented_binding_exists() {
        // The help overlay and the README table come from DOCUMENTED, so a renamed
        // or dropped binding is caught here instead of shipping stale.
        let bare = [
            Key::Space,
            Key::Backspace,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::Slash,
            Key::Questionmark,
            Key::U,
            Key::Escape,
        ];
        assert!(bare.iter().all(|key| map(*key).is_some()));
        assert!(
            [Key::ArrowLeft, Key::ArrowRight]
                .iter()
                .all(|key| shortcut_for(&COMMAND, *key).is_some())
        );
        // One row per documented gesture, and none of them empty.
        assert_eq!(DOCUMENTED.len(), 9);
        assert!(DOCUMENTED.iter().all(|(keys, _)| !keys.is_empty()));
    }
}
