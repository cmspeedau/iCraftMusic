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

    /// Position of this section in [`Self::ALL`], used to index parallel arrays
    /// of section contents.
    pub const fn ordinal(self) -> usize {
        match self {
            Self::Music => 0,
            Self::Movies => 1,
            Self::TvShows => 2,
            Self::Podcasts => 3,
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

/// Below this, a position is not worth writing down.
pub const MIN_REMEMBERED: Duration = Duration::from_secs(2);
/// At or below this, a saved position means "start from the beginning".
pub const MIN_RESUMED: Duration = Duration::from_secs(3);
/// Within this of the end, the item counts as finished and is not resumed.
pub const END_TOLERANCE: Duration = Duration::from_secs(5);

/// Whether a playback position is far enough in to persist.
pub fn should_remember(position: Duration) -> bool {
    position > MIN_REMEMBERED
}

/// Where to resume from, or `None` to start fresh. A length of `None` means the total is
/// not known yet, which is normal for video just after it opens.
pub fn resume_target(saved: Duration, duration: Option<Duration>) -> Option<Duration> {
    if saved <= MIN_RESUMED {
        return None;
    }
    if let Some(total) = duration
        && saved + END_TOLERANCE >= total
    {
        return None;
    }
    Some(saved)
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
    fn ordinals_follow_the_declared_section_order() {
        for (index, section) in LibrarySection::ALL.iter().enumerate() {
            assert_eq!(section.ordinal(), index);
        }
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
    fn positions_are_only_saved_once_they_are_meaningful() {
        assert!(!should_remember(Duration::ZERO));
        assert!(!should_remember(Duration::from_secs(2)));
        assert!(should_remember(Duration::from_secs_f32(2.1)));
        assert!(should_remember(Duration::from_secs(600)));
    }

    #[test]
    fn resume_skips_near_the_start_and_near_the_end() {
        let total = Some(Duration::from_secs(100));
        // Too close to the beginning to be worth a seek.
        assert_eq!(resume_target(Duration::from_secs(3), total), None);
        assert_eq!(
            resume_target(Duration::from_secs(4), total),
            Some(Duration::from_secs(4))
        );
        // Finished bar: within the tolerance of the end.
        assert_eq!(resume_target(Duration::from_secs(96), total), None);
        assert_eq!(
            resume_target(Duration::from_secs(94), total),
            Some(Duration::from_secs(94))
        );
    }

    #[test]
    fn resume_works_before_the_length_is_known() {
        // Video reports its duration only after the pipeline starts, so an unknown
        // total must not block resuming.
        assert_eq!(
            resume_target(Duration::from_secs(40), None),
            Some(Duration::from_secs(40))
        );
        assert_eq!(resume_target(Duration::from_secs(1), None), None);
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
