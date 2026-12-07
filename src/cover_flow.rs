//! The Cover Flow carousel: which album is centred, and how keys move it.
//!
//! Focus is stored as the album's identity rather than a position, so the selection
//! follows the same album through a search or a re-sort instead of jumping to whatever
//! happens to sit at that index now.

use crate::library_index::{AlbumGroup, AlbumKey};

/// What a key press means for the carousel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CarouselAction {
    Previous,
    Next,
    Open,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carousel {
    focus: Option<AlbumKey>,
}

impl Carousel {
    /// Position of the focused album, or the first one when nothing is focused or the
    /// focused album has been filtered away.
    pub fn focus_index(&self, albums: &[AlbumGroup]) -> usize {
        albums
            .iter()
            .position(|album| Some(&album.key) == self.focus.as_ref())
            .unwrap_or(0)
    }

    pub fn set_focus(&mut self, albums: &[AlbumGroup], index: usize) {
        self.focus = albums
            .get(index)
            .map(|album| album.key.clone())
            .or_else(|| albums.first().map(|album| album.key.clone()));
    }

    /// Move the selection, stopping at both ends rather than wrapping: wrapping hides
    /// the fact that the list has an end, which matters when scanning a long one.
    pub fn step(&mut self, albums: &[AlbumGroup], delta: isize) {
        if albums.is_empty() {
            self.focus = None;
            return;
        }
        let current = self.focus_index(albums) as isize;
        let next = (current + delta).clamp(0, albums.len() as isize - 1);
        self.set_focus(albums, next as usize);
    }

    /// Forget the selection, for example when leaving the view.
    pub fn clear(&mut self) {
        self.focus = None;
    }
}

/// Map a key press to a carousel action.
pub fn key_action(key: eframe::egui::Key) -> Option<CarouselAction> {
    use eframe::egui::Key;
    match key {
        Key::ArrowLeft | Key::A => Some(CarouselAction::Previous),
        Key::ArrowRight | Key::D => Some(CarouselAction::Next),
        Key::Enter | Key::Space => Some(CarouselAction::Open),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_index::LibraryIndex;
    use crate::media::metadata::TrackMetadata;
    use eframe::egui::Key;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn album(name: &str) -> AlbumGroup {
        AlbumGroup {
            key: AlbumKey {
                album: Some(name.to_string()),
                artist: Some("Artist".to_string()),
            },
            tracks: vec![],
            sort_key: name.to_lowercase(),
        }
    }

    fn albums(names: &[&str]) -> Vec<AlbumGroup> {
        names.iter().map(|name| album(name)).collect()
    }

    fn index_with(files: &[PathBuf]) -> LibraryIndex {
        let mut metadata = HashMap::new();
        for (position, path) in files.iter().enumerate() {
            metadata.insert(
                path.clone(),
                Some(TrackMetadata {
                    tags: crate::media::metadata::FileTags {
                        title: Some(format!("Track {position}")),
                        artist: Some("Artist".to_string()),
                        album: Some(format!("Album {:02}", position % 3)),
                        genre: None,
                        year: None,
                        track: Some(position as u32),
                    },
                    ..Default::default()
                }),
            );
        }
        let mut index = LibraryIndex::default();
        index.sync(
            crate::domain::LibrarySection::Music,
            1,
            [files, &[], &[], &[]],
            &HashMap::new(),
            &metadata,
        );
        index.ensure_albums("", true);
        index
    }

    #[test]
    fn an_empty_carousel_has_no_selection() {
        let carousel = Carousel::default();
        let empty: [AlbumGroup; 0] = [];
        assert_eq!(carousel.focus_index(&empty), 0);
        assert_eq!(carousel.focus_index(&albums(&["One", "Two"])), 0);
    }

    #[test]
    fn stepping_moves_and_stops_at_both_ends() {
        let list = albums(&["One", "Two", "Three"]);
        let mut carousel = Carousel::default();
        carousel.step(&list, 1);
        assert_eq!(carousel.focus_index(&list), 1);
        carousel.step(&list, 1);
        assert_eq!(carousel.focus_index(&list), 2);
        // Clamped, not wrapped.
        carousel.step(&list, 1);
        assert_eq!(carousel.focus_index(&list), 2);
        carousel.step(&list, -1);
        assert_eq!(carousel.focus_index(&list), 1);
        carousel.step(&list, -99);
        assert_eq!(carousel.focus_index(&list), 0);
    }

    #[test]
    fn the_selection_follows_its_album_through_a_filtered_list() {
        let full = albums(&["One", "Two", "Three"]);
        let mut carousel = Carousel::default();
        carousel.set_focus(&full, 2);
        assert_eq!(carousel.focus_index(&full), 2);

        // The same album after the list loses the first entries.
        let filtered = albums(&["Three"]);
        assert_eq!(carousel.focus_index(&filtered), 0);

        // An album that is gone entirely falls back to the first one.
        let other = albums(&["Four", "Five"]);
        assert_eq!(carousel.focus_index(&other), 0);
    }

    #[test]
    fn stepping_an_empty_list_clears_the_selection() {
        let list = albums(&["One"]);
        let mut carousel = Carousel::default();
        carousel.set_focus(&list, 0);
        let empty: [AlbumGroup; 0] = [];
        carousel.step(&empty, 1);
        assert_eq!(carousel.focus_index(&list), 0);
        carousel.clear();
        assert!(carousel.focus.is_none());
    }

    #[test]
    fn keys_map_to_carousel_actions() {
        assert_eq!(key_action(Key::ArrowLeft), Some(CarouselAction::Previous));
        assert_eq!(key_action(Key::ArrowRight), Some(CarouselAction::Next));
        assert_eq!(key_action(Key::Enter), Some(CarouselAction::Open));
        assert_eq!(key_action(Key::Space), Some(CarouselAction::Open));
        assert_eq!(key_action(Key::Home), None);
    }

    #[test]
    fn the_real_index_groups_albums_for_the_carousel() {
        let files: Vec<PathBuf> = (0..6)
            .map(|position| PathBuf::from(format!("/music/{position}.mp3")))
            .collect();
        let index = index_with(&files);
        let list = index.album_groups();
        assert_eq!(list.len(), 3);

        let mut carousel = Carousel::default();
        carousel.step(list, 1);
        carousel.step(list, 1);
        assert_eq!(
            list[carousel.focus_index(list)]
                .key
                .album
                .as_deref()
                .unwrap(),
            "Album 02"
        );
        carousel.step(list, 1);
        assert_eq!(
            list[carousel.focus_index(list)]
                .key
                .album
                .as_deref()
                .unwrap(),
            "Album 02"
        );
    }
}
