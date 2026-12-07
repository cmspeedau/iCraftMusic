//! Minimal localization readiness.
//!
//! There is no OS locale detection or language switcher wired into the UI yet.
//! This module establishes the mechanism so strings can move behind keys without
//! blocking on a full translation catalog. English is the fallback for any
//! missing key or locale.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Locale {
    #[default]
    English,
}

impl Locale {
    #[allow(dead_code)] // reserved for a language picker in settings
    pub const ALL: [Self; 1] = [Self::English];

    pub const fn code(self) -> &'static str {
        match self {
            Self::English => "en",
        }
    }
}

/// Translate a key for a locale. Unknown keys return the key itself so a
/// missing string is visible in the UI rather than blank.
pub fn tr(locale: Locale, key: &'static str) -> &'static str {
    match (locale, key) {
        // English catalog. Add other locales alongside these arms.
        (_, "section.music") => "Music",
        (_, "section.movies") => "Movies",
        (_, "section.tv_shows") => "TV Shows",
        (_, "section.podcasts") => "Podcasts",

        (_, "empty.music") => "Your music library is empty.",
        (_, "empty.movies") => "Your movie library is empty.",
        (_, "empty.tv_shows") => "Your TV shows library is empty.",
        (_, "empty.podcasts") => "Your podcast library is empty.",

        (_, "nav.library") => "LIBRARY",
        (_, "nav.shortcuts") => "SHORTCUTS",
        (_, "nav.playlists") => "PLAYLISTS",
        (_, "nav.device") => "DEVICE",
        (_, "nav.no_playlists") => "No playlists yet",
        (_, "nav.no_device") => "No device connected",

        (_, "shortcut.favorites") => "Favorites",
        (_, "shortcut.history") => "Play history",
        (_, "shortcut.recently_added") => "Recently added",

        (_, "button.add_files") => "Add files…",
        (_, "button.add_folder") => "Add folder…",
        (_, "button.refresh") => "Refresh library",
        (_, "button.sort_asc") => "Sort: A-Z",
        (_, "button.sort_desc") => "Sort: Z-A",
        (_, "button.backup") => "Backup library…",
        (_, "button.new_playlist") => "New playlist",
        (_, "button.play_now") => "Play now",
        (_, "button.play") => "Play",
        (_, "button.add_to_up_next") => "Add to Up Next",
        (_, "button.add_to_playlist") => "Add to playlist",
        (_, "button.edit") => "Edit",
        (_, "button.close_edit") => "Close edit",
        (_, "button.clear_history") => "Clear history",
        (_, "button.remove") => "Remove",
        (_, "button.back_to_albums") => "← Albums",
        (_, "button.back_to_artist_albums") => "← Albums",
        (_, "button.back_to_artists") => "← Artists",

        (_, "view.tracks") => "Tracks",
        (_, "view.albums") => "Albums",
        (_, "view.artists") => "Artists",
        (_, "view.coverFlow") => "Cover Flow",

        (_, "hint.coverFlowKeys") => {
            "Left and right browse albums, Enter plays the album, Escape leaves the view"
        }
        (_, "hint.coverFlowSide") => "Bring this album to the front",

        (_, "album.singles") => "Singles",
        (_, "album.track_count") => "{} tracks",
        (_, "artist.unknown") => "Unknown artist",
        (_, "artist.album_count") => "{} albums",

        (_, "hint.group_by") => "Choose how this section is grouped",
        (_, "hint.add_favorite") => "Add to favorites",
        (_, "hint.remove_favorite") => "Remove from favorites",

        (_, "hint.previous") => "Previous track (Ctrl or Cmd + Left)",
        (_, "hint.next") => "Next track (Ctrl or Cmd + Right)",
        (_, "hint.play") => "Play (Space)",
        (_, "hint.pause") => "Pause (Space)",
        (_, "hint.stop") => "Stop (Backspace)",
        (_, "hint.volume") => "Volume (Up and Down arrows)",
        (_, "hint.searchField") => "Search the current section (/ to focus)",

        (_, "window.shortcuts") => "Keyboard shortcuts",
        (_, "hint.shortcuts") => "Show the keyboard shortcuts",
        (_, "hint.shortcutsIntro") => "Shortcuts work unless the search field has focus.",
        (_, "hint.shortcutsCaveat") => {
            "In Cover Flow, the left and right arrows browse albums instead of seeking."
        }
        (_, "hint.open_album") => "Open this album",
        (_, "button.open_album") => "Open album",
        (_, "hint.open_artist") => "Show this artist's albums and tracks",
        (_, "hint.play_album") => "Play the album from its first track",
        (_, "hint.play_artist") => "Play every album by this artist",

        (_, "search.hint") => "Search your library",
        (_, "search.no_results") => "No files match this search.",

        _ => key,
    }
}

/// Translate with `{}` placeholders filled from `args`, left to right.
pub fn trf(locale: Locale, key: &'static str, args: &[&str]) -> String {
    let template = tr(locale, key);
    let mut out = String::with_capacity(template.len());
    let mut parts = template.split("{}");
    out.push_str(parts.next().unwrap_or(""));
    let mut arg_iter = args.iter();
    for part in parts {
        if let Some(value) = arg_iter.next() {
            out.push_str(value);
        }
        // No more args: leave the remaining literal text intact.
        out.push_str(part);
    }
    out
}

/// Placeholder to keep the module honest about per-locale file access later.
#[allow(dead_code)]
pub fn catalog_path(locale: Locale, base: &std::path::Path) -> PathBuf {
    base.join(format!("{}.ftl", locale.code()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_resolves_known_keys() {
        assert_eq!(tr(Locale::English, "section.music"), "Music");
        assert_eq!(
            tr(Locale::English, "empty.podcasts"),
            "Your podcast library is empty."
        );
        assert_eq!(tr(Locale::English, "button.add_files"), "Add files…");
    }

    #[test]
    fn grouping_strings_resolve() {
        assert_eq!(tr(Locale::English, "album.singles"), "Singles");
        assert_eq!(tr(Locale::English, "artist.unknown"), "Unknown artist");
        assert_eq!(tr(Locale::English, "view.tracks"), "Tracks");
        assert_eq!(tr(Locale::English, "view.albums"), "Albums");
        assert_eq!(tr(Locale::English, "view.artists"), "Artists");
        assert_eq!(tr(Locale::English, "button.back_to_albums"), "← Albums");
        assert_eq!(tr(Locale::English, "button.back_to_artists"), "← Artists");
        assert_eq!(
            tr(Locale::English, "search.no_results"),
            "No files match this search."
        );
        assert_eq!(
            trf(Locale::English, "album.track_count", &["3"]),
            "3 tracks"
        );
        assert_eq!(
            trf(Locale::English, "artist.album_count", &["2"]),
            "2 albums"
        );
    }

    #[test]
    fn unknown_key_returns_key_itself() {
        assert_eq!(
            tr(Locale::English, "section.does_not_exist"),
            "section.does_not_exist"
        );
    }

    #[test]
    fn format_substitutes_arguments_in_order() {
        // Unknown keys fall back to the key text, which trf then formats.
        assert_eq!(
            trf(Locale::English, "Seen {} of {} files", &["3", "10"]),
            "Seen 3 of 10 files"
        );
        // Missing arguments leave the placeholder position empty but keep text.
        assert_eq!(trf(Locale::English, "a {} b {} c", &["x"]), "a x b  c");
    }

    #[test]
    fn locale_code_is_stable() {
        assert_eq!(Locale::English.code(), "en");
        assert_eq!(Locale::ALL.len(), 1);
    }
}
