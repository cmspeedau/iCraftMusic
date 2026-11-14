use std::path::PathBuf;
use std::time::Duration;

/// Maximum number of entries retained in the play history.
pub const HISTORY_CAP: usize = 200;

/// Record a play: most-recent first, deduplicated, capped.
pub fn push_history(history: &mut Vec<PathBuf>, path: PathBuf) {
    history.retain(|p| p != &path);
    history.insert(0, path);
    history.truncate(HISTORY_CAP);
}

/// Toggle a favorite. Returns true if the path is now a favorite.
pub fn toggle_favorite(favorites: &mut Vec<PathBuf>, path: &PathBuf) -> bool {
    match favorites.iter().position(|p| p == path) {
        Some(pos) => {
            favorites.remove(pos);
            false
        }
        None => {
            favorites.push(path.clone());
            true
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LibrarySection {
    #[default]
    Music,
    Movies,
    TvShows,
    Podcasts,
}

impl LibrarySection {
    #[allow(dead_code)] // kept as a stable public API and exercised in tests
    pub const ALL: [Self; 1 + 3] = [Self::Music, Self::Movies, Self::TvShows, Self::Podcasts];

    #[allow(dead_code)] // labels are resolved through l10n in the UI
    pub const fn label(self) -> &'static str {
        match self {
            Self::Music => "Music",
            Self::Movies => "Movies",
            Self::TvShows => "TV Shows",
            Self::Podcasts => "Podcasts",
        }
    }

    #[allow(dead_code)] // empty messages are resolved through l10n in the UI
    pub const fn empty_message(self) -> &'static str {
        match self {
            Self::Music => "Your music library is empty.",
            Self::Movies => "Your movie library is empty.",
            Self::TvShows => "Your TV shows library is empty.",
            Self::Podcasts => "Your podcast library is empty.",
        }
    }
}

pub fn format_time(duration: Duration) -> String {
    let seconds = duration.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn filter_tracks(tracks: &[PathBuf], query: &str) -> Vec<(usize, PathBuf)> {
    let query = query.trim().to_lowercase();
    tracks
        .iter()
        .enumerate()
        .filter(|(_, path)| {
            query.is_empty()
                || path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.to_lowercase().contains(&query))
        })
        .map(|(index, path)| (index, path.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn all_primary_library_sections_have_distinct_labels() {
        let labels = LibrarySection::ALL.map(LibrarySection::label);
        let mut unique = labels.to_vec();
        unique.sort_unstable();
        unique.dedup();

        assert_eq!(unique.len(), LibrarySection::ALL.len());
        assert_eq!(labels, ["Music", "Movies", "TV Shows", "Podcasts"]);
    }

    #[test]
    fn every_section_has_a_specific_empty_state() {
        for section in LibrarySection::ALL {
            assert!(section.empty_message().contains("library is empty"));
        }
    }

    #[test]
    fn formats_player_time_as_minutes_and_seconds() {
        assert_eq!(format_time(Duration::from_secs(0)), "0:00");
        assert_eq!(format_time(Duration::from_secs(125)), "2:05");
    }

    #[test]
    fn filter_tracks_returns_all_when_query_is_empty() {
        let tracks = vec![
            PathBuf::from("/music/a.mp3"),
            PathBuf::from("/music/b.flac"),
        ];
        let result = filter_tracks(&tracks, "");
        assert_eq!(result.len(), 2);
    }

    #[test]
    fn filter_tracks_matches_case_insensitively() {
        let tracks = vec![
            PathBuf::from("/music/Song One.mp3"),
            PathBuf::from("/music/Another Track.flac"),
        ];
        let result = filter_tracks(&tracks, "song");
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].1, PathBuf::from("/music/Song One.mp3"));
    }

    #[test]
    fn filter_tracks_returns_empty_when_no_match() {
        let tracks = vec![PathBuf::from("/music/song.mp3")];
        let result = filter_tracks(&tracks, "zzz");
        assert!(result.is_empty());
    }

    #[test]
    fn filter_tracks_trims_query() {
        let tracks = vec![PathBuf::from("/music/song.mp3")];
        let result = filter_tracks(&tracks, "  song  ");
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn push_history_is_most_recent_first_and_deduped() {
        let mut history = Vec::new();
        push_history(&mut history, PathBuf::from("/a.mp3"));
        push_history(&mut history, PathBuf::from("/b.mp3"));
        assert_eq!(
            history,
            vec![PathBuf::from("/b.mp3"), PathBuf::from("/a.mp3")]
        );
        // Replaying /a moves it to the front without duplicating it.
        push_history(&mut history, PathBuf::from("/a.mp3"));
        assert_eq!(
            history,
            vec![PathBuf::from("/a.mp3"), PathBuf::from("/b.mp3")]
        );
    }

    #[test]
    fn push_history_is_capped() {
        let mut history = Vec::new();
        for i in 0..(HISTORY_CAP + 10) {
            push_history(&mut history, PathBuf::from(format!("/track{i}.mp3")));
        }
        assert_eq!(history.len(), HISTORY_CAP);
        assert_eq!(
            history[0],
            PathBuf::from(format!("/track{}.mp3", HISTORY_CAP + 9))
        );
    }

    #[test]
    fn toggle_favorite_adds_and_removes() {
        let mut favorites = Vec::new();
        let path = PathBuf::from("/a.mp3");
        assert!(toggle_favorite(&mut favorites, &path));
        assert_eq!(favorites, vec![path.clone()]);
        assert!(!toggle_favorite(&mut favorites, &path));
        assert!(favorites.is_empty());
    }
}
