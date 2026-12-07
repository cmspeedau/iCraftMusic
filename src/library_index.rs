//! Cached row data for the library lists.
//!
//! Rows, the library-wide path index, and the recently-added order are rebuilt
//! only when their inputs change, so one frame costs work proportional to the
//! rows on screen instead of the size of the whole library.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::domain::LibrarySection;
use crate::media::metadata::TrackMetadata;
use crate::storage::MetadataOverride;

/// Entries offered by the "Recently added" shortcut, newest first.
pub const RECENTLY_ADDED_LIMIT: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub struct IndexRow {
    pub path: PathBuf,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub track: Option<u32>,
    sort_key: String,
    search_key: String,
}

/// Identifies one album: the same album name by two artists is two albums.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AlbumKey {
    pub album: Option<String>,
    pub artist: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AlbumGroup {
    pub key: AlbumKey,
    /// Row numbers of the album's tracks, in play order.
    pub tracks: Vec<usize>,
    pub(crate) sort_key: String,
}

/// Identifies one artist. Tracks with no artist tag collect under `None`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ArtistKey {
    pub name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ArtistGroup {
    pub key: ArtistKey,
    /// Positions into the album groups, in album order.
    pub albums: Vec<usize>,
    /// Total tracks across those albums, so the count does not need the album list.
    pub tracks: usize,
    sort_key: String,
}

#[derive(PartialEq, Eq)]
struct CacheKey {
    section: LibrarySection,
    generation: u64,
    counts: [usize; 4],
}

#[derive(PartialEq, Eq)]
struct ViewKey {
    query: String,
    ascending: bool,
}

#[derive(PartialEq, Eq)]
struct AlbumsSignature {
    revision: u64,
    query: String,
    ascending: bool,
}

#[derive(PartialEq, Eq)]
struct AlbumRowsSignature {
    revision: u64,
    key: AlbumKey,
    query: String,
    ascending: bool,
}

#[derive(PartialEq, Eq)]
struct ArtistsSignature {
    revision: u64,
    query: String,
    ascending: bool,
}

#[derive(PartialEq, Eq)]
struct ArtistAlbumsSignature {
    revision: u64,
    key: ArtistKey,
    query: String,
    ascending: bool,
}

#[derive(Default)]
pub struct LibraryIndex {
    /// Row `i` describes file `i` of the synced section, so a row number can be
    /// used to address that section's own list directly.
    rows: Vec<IndexRow>,
    positions: HashMap<PathBuf, usize>,
    view: Vec<usize>,
    key: Option<CacheKey>,
    view_key: Option<ViewKey>,
    /// Bumped whenever row contents change, so derived caches know to rebuild.
    revision: u64,
    albums: Vec<AlbumGroup>,
    albums_signature: Option<AlbumsSignature>,
    album_rows: Vec<usize>,
    album_rows_signature: Option<AlbumRowsSignature>,
    artists: Vec<ArtistGroup>,
    artists_signature: Option<ArtistsSignature>,
    artist_albums: Vec<usize>,
    artist_albums_signature: Option<ArtistAlbumsSignature>,
    membership: HashSet<PathBuf>,
    audio_positions: HashMap<PathBuf, (LibrarySection, usize)>,
    recently_added: Vec<PathBuf>,
    recently_added_key: Option<(u64, usize)>,
}

impl LibraryIndex {
    /// Refresh the cached rows for the section being displayed. Returns true when
    /// anything was rebuilt.
    pub fn sync(
        &mut self,
        section: LibrarySection,
        generation: u64,
        files: [&[PathBuf]; 4],
        overrides: &HashMap<PathBuf, MetadataOverride>,
        metadata: &HashMap<PathBuf, Option<TrackMetadata>>,
    ) -> bool {
        let counts = files.map(|list| list.len());
        let key = CacheKey {
            section,
            generation,
            counts,
        };
        if self.key.as_ref() == Some(&key) {
            return false;
        }

        self.rows = files[section.ordinal()]
            .iter()
            .map(|path| build_row(path.as_path(), overrides.get(path), metadata.get(path)))
            .collect();
        self.positions = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.path.clone(), index))
            .collect();
        self.membership = files.iter().flat_map(|list| list.iter()).cloned().collect();
        self.audio_positions.clear();
        for candidate in [LibrarySection::Music, LibrarySection::Podcasts] {
            for (index, path) in files[candidate.ordinal()].iter().enumerate() {
                self.audio_positions
                    .entry(path.clone())
                    .or_insert((candidate, index));
            }
        }
        self.view_key = None;
        self.revision += 1;
        self.key = Some(key);
        true
    }

    /// Recompute the filtered and sorted row order. Returns true when it changed.
    pub fn set_view(&mut self, query: &str, ascending: bool) -> bool {
        let query = query.trim().to_lowercase();
        let key = ViewKey { query, ascending };
        if self.view_key.as_ref() == Some(&key) {
            return false;
        }

        let mut view: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| key.query.is_empty() || row.search_key.contains(&key.query))
            .map(|(index, _)| index)
            .collect();
        view.sort_by(|a, b| {
            let (a, b) = (&self.rows[*a].sort_key, &self.rows[*b].sort_key);
            if ascending { a.cmp(b) } else { b.cmp(a) }
        });
        self.view = view;
        self.view_key = Some(key);
        true
    }

    pub fn view(&self) -> &[usize] {
        &self.view
    }

    pub fn row(&self, index: usize) -> Option<&IndexRow> {
        self.rows.get(index)
    }

    /// Fold newly read file tags into the rows without rebuilding the list, so a
    /// background metadata pass shows up incrementally. Returns true when the rows
    /// changed and the visible order needs recomputing.
    pub fn apply_metadata(
        &mut self,
        updated: &[PathBuf],
        overrides: &HashMap<PathBuf, MetadataOverride>,
        metadata: &HashMap<PathBuf, Option<TrackMetadata>>,
    ) -> bool {
        let mut changed = false;
        for path in updated {
            let Some(&index) = self.positions.get(path) else {
                continue;
            };
            let row = build_row(path.as_path(), overrides.get(path), metadata.get(path));
            if row != self.rows[index] {
                self.rows[index] = row;
                changed = true;
            }
        }
        if changed {
            self.view_key = None;
            self.revision += 1;
        }
        changed
    }

    /// Group the section's rows into albums. An album matches the search when any of its
    /// tracks match, and only the matching tracks stay in the group. Returns true when the
    /// groups were rebuilt.
    pub fn ensure_albums(&mut self, query: &str, ascending: bool) -> bool {
        let signature = AlbumsSignature {
            revision: self.revision,
            query: query.trim().to_lowercase(),
            ascending,
        };
        if self.albums_signature.as_ref() == Some(&signature) {
            return false;
        }

        let mut grouped: HashMap<AlbumKey, Vec<usize>> = HashMap::new();
        for (index, row) in self.rows.iter().enumerate() {
            if !signature.query.is_empty() && !row.search_key.contains(&signature.query) {
                continue;
            }
            grouped.entry(album_key(row)).or_default().push(index);
        }

        let mut albums: Vec<AlbumGroup> = grouped
            .into_iter()
            .map(|(key, mut tracks)| {
                sort_tracks(&mut tracks, &self.rows);
                let sort_key = format!(
                    "{} {}",
                    key.album.as_deref().unwrap_or_default().to_lowercase(),
                    key.artist.as_deref().unwrap_or_default().to_lowercase(),
                );
                AlbumGroup {
                    sort_key,
                    key,
                    tracks,
                }
            })
            .collect();
        albums.sort_by(|a, b| {
            // Tracks with no album are a catch-all bucket rather than a name, so they
            // stay at the end whichever way the list is sorted.
            match (a.key.album.is_none(), b.key.album.is_none()) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                (false, false) => {
                    let ordering = a
                        .sort_key
                        .cmp(&b.sort_key)
                        .then_with(|| a.key.artist.cmp(&b.key.artist));
                    if ascending {
                        ordering
                    } else {
                        ordering.reverse()
                    }
                }
            }
        });

        self.albums = albums;
        self.albums_signature = Some(signature);
        true
    }

    pub fn album_groups(&self) -> &[AlbumGroup] {
        &self.albums
    }

    pub fn album_at(&self, position: usize) -> Option<&AlbumGroup> {
        self.albums.get(position)
    }

    /// Cache the row numbers of one album, in play order. Returns true when recomputed.
    pub fn ensure_album_rows(&mut self, key: &AlbumKey, query: &str, ascending: bool) -> bool {
        let signature = AlbumRowsSignature {
            revision: self.revision,
            key: key.clone(),
            query: query.trim().to_lowercase(),
            ascending,
        };
        if self.album_rows_signature.as_ref() == Some(&signature) {
            return false;
        }
        self.ensure_albums(&signature.query, signature.ascending);
        self.album_rows = self
            .albums
            .iter()
            .find(|album| album.key == signature.key)
            .map(|album| album.tracks.clone())
            .unwrap_or_default();
        self.album_rows_signature = Some(signature);
        true
    }

    pub fn album_rows(&self) -> &[usize] {
        &self.album_rows
    }

    /// Group the album list by artist. An artist matches the search when any of their
    /// tracks do, because the albums it builds on are already filtered. Returns true when
    /// the groups were rebuilt.
    pub fn ensure_artists(&mut self, query: &str, ascending: bool) -> bool {
        let signature = ArtistsSignature {
            revision: self.revision,
            query: query.trim().to_lowercase(),
            ascending,
        };
        if self.artists_signature.as_ref() == Some(&signature) {
            return false;
        }
        self.ensure_albums(&signature.query, signature.ascending);

        let mut grouped: HashMap<ArtistKey, Vec<usize>> = HashMap::new();
        for (position, album) in self.albums.iter().enumerate() {
            grouped
                .entry(ArtistKey {
                    name: album.key.artist.clone(),
                })
                .or_default()
                .push(position);
        }

        let mut artists: Vec<ArtistGroup> = grouped
            .into_iter()
            .map(|(key, albums)| {
                let tracks = albums
                    .iter()
                    .map(|&position| self.albums[position].tracks.len())
                    .sum();
                ArtistGroup {
                    sort_key: key.name.as_deref().unwrap_or_default().to_lowercase(),
                    tracks,
                    key,
                    albums,
                }
            })
            .collect();
        artists.sort_by(|a, b| {
            // Unknown artists are a catch-all bucket, so they stay at the end whichever
            // way the list is sorted.
            match (a.key.name.is_none(), b.key.name.is_none()) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                (false, false) => {
                    let ordering = a.sort_key.cmp(&b.sort_key);
                    if ascending {
                        ordering
                    } else {
                        ordering.reverse()
                    }
                }
            }
        });

        self.artists = artists;
        self.artists_signature = Some(signature);
        true
    }

    pub fn artists(&self) -> &[ArtistGroup] {
        &self.artists
    }

    pub fn artist_at(&self, position: usize) -> Option<&ArtistGroup> {
        self.artists.get(position)
    }

    /// Cache the album positions of one artist. Returns true when recomputed.
    pub fn ensure_artist_albums(&mut self, key: &ArtistKey, query: &str, ascending: bool) -> bool {
        let signature = ArtistAlbumsSignature {
            revision: self.revision,
            key: key.clone(),
            query: query.trim().to_lowercase(),
            ascending,
        };
        if self.artist_albums_signature.as_ref() == Some(&signature) {
            return false;
        }
        self.ensure_artists(&signature.query, signature.ascending);
        self.artist_albums = self
            .artists
            .iter()
            .find(|artist| artist.key == signature.key)
            .map(|artist| artist.albums.clone())
            .unwrap_or_default();
        self.artist_albums_signature = Some(signature);
        true
    }

    pub fn artist_albums(&self) -> &[usize] {
        &self.artist_albums
    }

    /// Whether the path is still part of the library.
    pub fn contains(&self, path: &Path) -> bool {
        self.membership.contains(path)
    }

    /// Where an audio file lives in the library, for list-independent views.
    pub fn audio_position(&self, path: &Path) -> Option<(LibrarySection, usize)> {
        self.audio_positions.get(path).copied()
    }

    /// Order the music library by modification time, newest first. The scan is
    /// repeated only when the library changed, because it touches the filesystem.
    pub fn refresh_recently_added(&mut self, generation: u64, music: &[PathBuf]) -> bool {
        let key = (generation, music.len());
        if self.recently_added_key == Some(key) {
            return false;
        }
        let mut stamped: Vec<(SystemTime, PathBuf)> = music
            .iter()
            .map(|path| (modification_time(path), path.clone()))
            .collect();
        stamped.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        stamped.truncate(RECENTLY_ADDED_LIMIT);
        self.recently_added = stamped.into_iter().map(|(_, path)| path).collect();
        self.recently_added_key = Some(key);
        true
    }

    pub fn recently_added(&self) -> &[PathBuf] {
        &self.recently_added
    }
}

fn build_row(
    path: &Path,
    saved: Option<&MetadataOverride>,
    read: Option<&Option<TrackMetadata>>,
) -> IndexRow {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Unknown file");
    let tags = read
        .and_then(|metadata| metadata.as_ref())
        .map(|metadata| &metadata.tags);
    // An override always wins, then the tags inside the file, then the file name.
    let title = saved
        .and_then(|saved| saved.title.clone())
        .or_else(|| tags.and_then(|tags| tags.title.clone()))
        .unwrap_or_else(|| file_name.to_string());
    let artist = saved
        .and_then(|saved| saved.artist.clone())
        .or_else(|| tags.and_then(|tags| tags.artist.clone()));
    let album = saved
        .and_then(|saved| saved.album.clone())
        .or_else(|| tags.and_then(|tags| tags.album.clone()));
    let genre = saved
        .and_then(|saved| saved.genre.clone())
        .or_else(|| tags.and_then(|tags| tags.genre.clone()));
    let year = saved
        .and_then(|saved| saved.year)
        .or_else(|| tags.and_then(|tags| tags.year));

    let mut search_key = file_name.to_lowercase();
    search(&mut search_key, Some(title.as_str()));
    search(&mut search_key, artist.as_deref());
    search(&mut search_key, album.as_deref());
    search(&mut search_key, genre.as_deref());
    if let Some(year) = year {
        search(&mut search_key, Some(year.to_string().as_str()));
    }

    IndexRow {
        path: path.to_path_buf(),
        sort_key: title.to_lowercase(),
        title,
        artist,
        album,
        track: read
            .and_then(|metadata| metadata.as_ref())
            .and_then(|metadata| metadata.tags.track),
        search_key,
    }
}

fn search(haystack: &mut String, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        haystack.push(' ');
        haystack.push_str(&value.to_lowercase());
    }
}

/// Tracks that carry no album tag are collected together instead of forming one bucket
/// per artist.
/// Blank tags count as missing so one stray `IPRD=""` does not create its own album.
fn named(value: Option<&String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Album groups keep their artist, so an untagged album of a known artist reads as that
/// artist's single instead of joining every other unknown-album track.
fn album_key(row: &IndexRow) -> AlbumKey {
    AlbumKey {
        album: named(row.album.as_ref()),
        artist: named(row.artist.as_ref()),
    }
}

/// Tagged track order wins; tracks without a number follow the titled ones.
fn sort_tracks(tracks: &mut [usize], rows: &[IndexRow]) {
    tracks.sort_by(|a, b| {
        let (a, b) = (&rows[*a], &rows[*b]);
        a.track
            .unwrap_or(u32::MAX)
            .cmp(&b.track.unwrap_or(u32::MAX))
            .then_with(|| a.sort_key.cmp(&b.sort_key))
    });
}

fn modification_time(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn path(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    fn override_for(path: &str, title: Option<&str>, artist: Option<&str>) -> MetadataOverride {
        MetadataOverride {
            path: path.to_string(),
            title: title.map(str::to_string),
            artist: artist.map(str::to_string),
            album: None,
            genre: None,
            year: None,
        }
    }

    fn indexed(files: &[PathBuf], overrides: HashMap<PathBuf, MetadataOverride>) -> LibraryIndex {
        indexed_with(files, overrides, HashMap::new())
    }

    fn indexed_with(
        files: &[PathBuf],
        overrides: HashMap<PathBuf, MetadataOverride>,
        metadata: HashMap<PathBuf, Option<TrackMetadata>>,
    ) -> LibraryIndex {
        let mut index = LibraryIndex::default();
        index.sync(
            LibrarySection::Music,
            1,
            [files, &[], &[], &[]],
            &overrides,
            &metadata,
        );
        index
    }

    fn tagged(title: Option<&str>, artist: Option<&str>, album: Option<&str>) -> TrackMetadata {
        TrackMetadata {
            tags: crate::media::metadata::FileTags {
                title: title.map(str::to_string),
                artist: artist.map(str::to_string),
                album: album.map(str::to_string),
                genre: None,
                year: None,
                track: None,
            },
            ..TrackMetadata::default()
        }
    }

    fn tagged_track(title: &str, album: &str, track: u32) -> TrackMetadata {
        let mut metadata = tagged(Some(title), Some("Album Artist"), Some(album));
        metadata.tags.track = Some(track);
        metadata
    }

    #[test]
    fn rows_address_the_section_list_in_order() {
        let files = [path("/music/a.mp3"), path("/music/b.mp3")];
        let index = indexed(&files, HashMap::new());
        assert_eq!(index.row(0).unwrap().path, files[0]);
        assert_eq!(index.row(1).unwrap().path, files[1]);
        assert!(index.row(2).is_none());
    }

    #[test]
    fn empty_query_shows_every_row() {
        let files = [path("/music/b.mp3"), path("/music/a.mp3")];
        let mut index = indexed(&files, HashMap::new());
        assert!(index.set_view("", true));
        assert_eq!(index.view(), &[1, 0]);
    }

    #[test]
    fn sort_ignores_case_and_can_be_reversed() {
        let files = [path("/music/Banana.mp3"), path("/music/apple.mp3")];
        let mut index = indexed(&files, HashMap::new());
        index.set_view("", true);
        assert_eq!(index.view(), &[1, 0]);
        index.set_view("", false);
        assert_eq!(index.view(), &[0, 1]);
    }

    #[test]
    fn search_matches_the_file_name_case_insensitively() {
        let files = [
            path("/music/Song One.mp3"),
            path("/music/Another Track.flac"),
        ];
        let mut index = indexed(&files, HashMap::new());
        index.set_view("  song  ", true);
        assert_eq!(index.view(), &[0]);
        index.set_view("zzz", true);
        assert!(index.view().is_empty());
    }

    #[test]
    fn search_matches_artist_and_album_overrides() {
        let files = [path("/music/track01.mp3"), path("/music/other.mp3")];
        let mut overrides = HashMap::new();
        overrides.insert(
            files[0].clone(),
            MetadataOverride {
                path: files[0].to_string_lossy().into_owned(),
                title: Some("Hidden Title".to_string()),
                artist: Some("Some Artist".to_string()),
                album: Some("Debut Album".to_string()),
                genre: None,
                year: None,
            },
        );
        let mut index = indexed(&files, overrides);
        index.set_view("some artist", true);
        assert_eq!(index.view(), &[0]);
        index.set_view("debut", true);
        assert_eq!(index.view(), &[0]);
        // The override title replaces the file name in the list.
        assert_eq!(index.row(0).unwrap().title, "Hidden Title");
    }

    #[test]
    fn file_tags_replace_the_file_name_for_display_and_search() {
        let files = [path("/music/track01.mp3"), path("/music/other.mp3")];
        let mut metadata = HashMap::new();
        metadata.insert(
            files[0].clone(),
            Some(tagged(Some("Zebra Title"), Some("Tag Artist"), None)),
        );
        metadata.insert(
            files[1].clone(),
            Some(tagged(None, None, Some("Tag Album"))),
        );

        let mut index = indexed_with(&files, HashMap::new(), metadata);
        assert_eq!(index.row(0).unwrap().title, "Zebra Title");
        assert_eq!(index.row(0).unwrap().artist.as_deref(), Some("Tag Artist"));
        index.set_view("tag album", true);
        assert_eq!(index.view(), &[1]);
        index.set_view("", true);
        // Titles from tags sort where the title belongs, not the file name.
        assert_eq!(index.view(), &[1, 0]);
    }

    #[test]
    fn overrides_still_win_over_file_tags() {
        let files = [path("/music/track01.mp3")];
        let mut overrides = HashMap::new();
        overrides.insert(
            files[0].clone(),
            override_for("/music/track01.mp3", Some("Chosen Name"), None),
        );
        let mut metadata = HashMap::new();
        metadata.insert(
            files[0].clone(),
            Some(tagged(Some("Tagged Name"), None, None)),
        );

        let index = indexed_with(&files, overrides, metadata);
        assert_eq!(index.row(0).unwrap().title, "Chosen Name");
    }

    #[test]
    fn metadata_found_later_updates_rows_without_a_rebuild() {
        let files = [path("/music/a.mp3"), path("/music/b.mp3")];
        let mut index = LibraryIndex::default();
        index.sync(
            LibrarySection::Music,
            1,
            [&files, &[], &[], &[]],
            &HashMap::new(),
            &HashMap::new(),
        );
        index.set_view("quiet", true);
        assert!(index.view().is_empty());

        let mut metadata = HashMap::new();
        metadata.insert(
            files[1].clone(),
            Some(tagged(Some("Quiet Song"), None, None)),
        );
        assert!(index.apply_metadata(&files, &HashMap::new(), &metadata));
        index.set_view("quiet", true);
        assert_eq!(index.view(), &[1]);
        assert_eq!(index.row(1).unwrap().title, "Quiet Song");
        // Files outside the synced section are ignored.
        assert!(!index.apply_metadata(&[path("/movies/z.mkv")], &HashMap::new(), &HashMap::new()));
    }

    #[test]
    fn equal_sort_keys_keep_library_order() {
        let files = [path("/music/song.mp3"), path("/other/song.mp3")];
        let mut index = indexed(&files, HashMap::new());
        index.set_view("", true);
        assert_eq!(index.view(), &[0, 1]);
    }

    fn album_metadata() -> HashMap<PathBuf, Option<TrackMetadata>> {
        let mut metadata = HashMap::new();
        metadata.insert(
            path("/music/b-second.mp3"),
            Some(tagged_track("B Second", "B Album", 2)),
        );
        metadata.insert(
            path("/music/a-first.mp3"),
            Some(tagged_track("A First", "B Album", 1)),
        );
        metadata.insert(
            path("/music/other.mp3"),
            Some(tagged_track("Other Song", "A Album", 1)),
        );
        metadata.insert(path("/music/single.mp3"), Some(tagged(None, None, None)));
        metadata
    }

    fn album_files() -> Vec<PathBuf> {
        vec![
            path("/music/b-second.mp3"),
            path("/music/a-first.mp3"),
            path("/music/other.mp3"),
            path("/music/single.mp3"),
        ]
    }

    #[test]
    fn albums_group_by_album_and_artist() {
        let files = album_files();
        let mut index = indexed_with(&files, HashMap::new(), album_metadata());
        assert!(index.ensure_albums("", true));
        let labels: Vec<Option<&str>> = index
            .album_groups()
            .iter()
            .map(|group| group.key.album.as_deref())
            .collect();
        assert_eq!(labels, [Some("A Album"), Some("B Album"), None]);
        assert_eq!(index.album_groups()[1].tracks.len(), 2);
    }

    #[test]
    fn album_tracks_follow_tagged_track_numbers() {
        let files = album_files();
        let mut index = indexed_with(&files, HashMap::new(), album_metadata());
        index.ensure_albums("", true);
        let album = index
            .album_groups()
            .iter()
            .find(|group| group.key.album.as_deref() == Some("B Album"))
            .unwrap();
        let titles: Vec<&str> = album
            .tracks
            .iter()
            .map(|&row| index.row(row).unwrap().title.as_str())
            .collect();
        assert_eq!(titles, ["A First", "B Second"]);
    }

    #[test]
    fn search_keeps_an_album_when_one_track_matches() {
        let files = album_files();
        let mut index = indexed_with(&files, HashMap::new(), album_metadata());
        index.ensure_albums("b second", true);
        assert_eq!(index.album_groups().len(), 1);
        let group = &index.album_groups()[0];
        assert_eq!(group.key.album.as_deref(), Some("B Album"));
        assert_eq!(group.tracks.len(), 1);

        index.ensure_albums("nothing matches", true);
        assert!(index.album_groups().is_empty());
    }

    #[test]
    fn album_order_follows_the_sort_toggle() {
        let files = album_files();
        let mut index = indexed_with(&files, HashMap::new(), album_metadata());
        index.ensure_albums("", true);
        let ascending: Vec<Option<String>> = index
            .album_groups()
            .iter()
            .map(|group| group.key.album.clone())
            .collect();
        index.ensure_albums("", false);
        let descending: Vec<Option<String>> = index
            .album_groups()
            .iter()
            .map(|group| group.key.album.clone())
            .collect();
        assert_eq!(
            ascending,
            vec![
                Some("A Album".to_string()),
                Some("B Album".to_string()),
                None
            ]
        );
        // Names reverse, but the untitled bucket stays last.
        assert_eq!(
            descending,
            vec![
                Some("B Album".to_string()),
                Some("A Album".to_string()),
                None
            ]
        );
    }

    #[test]
    fn album_rows_are_cached_per_album() {
        let files = album_files();
        let mut index = indexed_with(&files, HashMap::new(), album_metadata());
        index.ensure_albums("", true);
        let key = index.album_groups()[1].key.clone();
        assert!(index.ensure_album_rows(&key, "", true));
        assert_eq!(index.album_rows(), &[1, 0]);
        assert!(!index.ensure_album_rows(&key, "", true));

        let other = index.album_groups()[0].key.clone();
        assert!(index.ensure_album_rows(&other, "", true));
        assert_eq!(index.album_rows(), &[2]);
    }

    #[test]
    fn new_tags_rebuild_the_album_groups() {
        let files = album_files();
        let mut index = indexed_with(&files, HashMap::new(), HashMap::new());
        index.ensure_albums("", true);
        // Nothing is tagged yet, so everything is a single.
        assert_eq!(index.album_groups().len(), 1);
        assert!(index.album_groups()[0].key.album.is_none());

        assert!(index.apply_metadata(&files, &HashMap::new(), &album_metadata()));
        assert!(index.ensure_albums("", true));
        assert_eq!(index.album_groups().len(), 3);
    }

    fn two_artist_metadata() -> HashMap<PathBuf, Option<TrackMetadata>> {
        let mut metadata = HashMap::new();
        let mut add = |path: PathBuf, title: &str, artist: &str, album: &str, track: u32| {
            let tags = crate::media::metadata::FileTags {
                title: Some(title.to_string()),
                artist: Some(artist.to_string()),
                album: Some(album.to_string()),
                genre: None,
                year: None,
                track: Some(track),
            };
            metadata.insert(
                path,
                Some(TrackMetadata {
                    tags,
                    ..Default::default()
                }),
            );
        };
        add(path("/music/one.mp3"), "One", "Beta Band", "Second LP", 1);
        add(path("/music/two.mp3"), "Two", "Beta Band", "Alpha EP", 1);
        add(path("/music/three.mp3"), "Three", "Alpha Act", "Debut", 1);
        metadata.insert(
            path("/music/loose.mp3"),
            Some(tagged(None, Some("Alpha Act"), None)),
        );
        metadata
    }

    fn two_artist_files() -> Vec<PathBuf> {
        vec![
            path("/music/one.mp3"),
            path("/music/two.mp3"),
            path("/music/three.mp3"),
            path("/music/loose.mp3"),
        ]
    }

    #[test]
    fn artists_group_albums_and_count_tracks() {
        let files = two_artist_files();
        let mut index = indexed_with(&files, HashMap::new(), two_artist_metadata());
        assert!(index.ensure_artists("", true));
        let names: Vec<Option<&str>> = index
            .artists()
            .iter()
            .map(|artist| artist.key.name.as_deref())
            .collect();
        assert_eq!(names, vec![Some("Alpha Act"), Some("Beta Band")]);

        let alpha = &index.artists()[0];
        assert_eq!(alpha.albums.len(), 2, "one album plus an untagged single");
        assert_eq!(alpha.tracks, 2);
        assert_eq!(index.artists()[1].albums.len(), 2);
        assert_eq!(index.artists()[1].tracks, 2);
    }

    #[test]
    fn untagged_albums_stay_with_their_artist() {
        let files = two_artist_files();
        let mut index = indexed_with(&files, HashMap::new(), two_artist_metadata());
        index.ensure_albums("", true);
        let singles = index
            .album_groups()
            .iter()
            .find(|album| album.key.album.is_none())
            .expect("the untagged track should form a group");
        assert_eq!(singles.key.artist.as_deref(), Some("Alpha Act"));
    }

    #[test]
    fn artists_without_names_collect_last() {
        let files = [path("/music/known.mp3"), path("/music/unknown.mp3")];
        let mut metadata = HashMap::new();
        metadata.insert(
            files[0].clone(),
            Some(tagged(Some("Known"), Some("Zeta"), Some("Zed"))),
        );
        metadata.insert(files[1].clone(), Some(tagged(Some("Solo"), None, None)));
        let mut index = indexed_with(&files, HashMap::new(), metadata);
        index.ensure_artists("", true);
        assert_eq!(
            index
                .artists()
                .iter()
                .map(|artist| artist.key.name.clone())
                .collect::<Vec<_>>(),
            vec![Some("Zeta".to_string()), None]
        );
        index.ensure_artists("", false);
        assert!(index.artists().last().unwrap().key.name.is_none());
    }

    #[test]
    fn artist_albums_are_cached_and_scoped() {
        let files = two_artist_files();
        let mut index = indexed_with(&files, HashMap::new(), two_artist_metadata());
        index.ensure_artists("", true);
        let beta = index.artists()[1].key.clone();
        assert!(index.ensure_artist_albums(&beta, "", true));
        let titles: Vec<&str> = index
            .artist_albums()
            .iter()
            .map(|&position| {
                index
                    .album_at(position)
                    .unwrap()
                    .key
                    .album
                    .as_deref()
                    .unwrap_or_default()
            })
            .collect();
        // The artist's albums stay in album order, not library order.
        assert_eq!(titles, vec!["Alpha EP", "Second LP"]);
        assert!(!index.ensure_artist_albums(&beta, "", true));

        let alpha = index.artists()[0].key.clone();
        assert!(index.ensure_artist_albums(&alpha, "", true));
        assert_eq!(index.artist_albums().len(), 2);
    }

    #[test]
    fn search_filters_artists_by_any_of_their_tracks() {
        let files = two_artist_files();
        let mut index = indexed_with(&files, HashMap::new(), two_artist_metadata());
        index.ensure_artists("three", true);
        assert_eq!(
            index
                .artists()
                .iter()
                .map(|artist| artist.key.name.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("Alpha Act")]
        );
        index.ensure_artists("no such thing", true);
        assert!(index.artists().is_empty());
    }

    #[test]
    fn artist_groups_rebuild_when_tags_arrive() {
        let files = two_artist_files();
        let mut index = indexed_with(&files, HashMap::new(), HashMap::new());
        index.ensure_artists("", true);
        assert_eq!(index.artists().len(), 1, "one unknown-artist bucket");

        assert!(index.apply_metadata(&files, &HashMap::new(), &two_artist_metadata()));
        assert!(index.ensure_artists("", true));
        assert_eq!(index.artists().len(), 2);
    }

    #[test]
    fn unchanged_inputs_are_not_rebuilt() {
        let files = [path("/music/a.mp3")];
        let mut index = LibraryIndex::default();
        assert!(index.sync(
            LibrarySection::Music,
            1,
            [&files, &[], &[], &[]],
            &HashMap::new(),
            &HashMap::new()
        ));
        assert!(!index.sync(
            LibrarySection::Music,
            1,
            [&files, &[], &[], &[]],
            &HashMap::new(),
            &HashMap::new()
        ));
        assert!(index.set_view("a", true));
        assert!(!index.set_view("a", true));
    }

    #[test]
    fn editing_an_override_invalidates_the_rows() {
        let files = [path("/music/a.mp3")];
        let mut overrides = HashMap::new();
        let mut index = LibraryIndex::default();
        index.sync(
            LibrarySection::Music,
            1,
            [&files, &[], &[], &[]],
            &overrides,
            &HashMap::new(),
        );
        index.set_view("", true);

        overrides.insert(
            files[0].clone(),
            override_for("/music/a.mp3", Some("Zebra"), None),
        );
        assert!(index.sync(
            LibrarySection::Music,
            2,
            [&files, &[], &[], &[]],
            &overrides,
            &HashMap::new()
        ));
        assert_eq!(index.row(0).unwrap().title, "Zebra");
        index.set_view("zebra", true);
        assert_eq!(index.view(), &[0]);
    }

    #[test]
    fn changing_section_rebuilds_the_rows() {
        let music = [path("/music/a.mp3")];
        let movies = [path("/movies/z.mkv"), path("/movies/y.mkv")];
        let mut index = LibraryIndex::default();
        index.sync(
            LibrarySection::Music,
            1,
            [&music, &movies, &[], &[]],
            &HashMap::new(),
            &HashMap::new(),
        );
        index.sync(
            LibrarySection::Movies,
            1,
            [&music, &movies, &[], &[]],
            &HashMap::new(),
            &HashMap::new(),
        );
        assert_eq!(index.rows.len(), 2);
        assert_eq!(index.row(0).unwrap().path, movies[0]);
    }

    #[test]
    fn membership_covers_every_section() {
        let music = [path("/music/a.mp3")];
        let movies = [path("/movies/z.mkv")];
        let tv = [path("/tv/s01e01.mkv")];
        let podcasts = [path("/podcasts/ep.mp3")];
        let mut index = LibraryIndex::default();
        index.sync(
            LibrarySection::Music,
            1,
            [&music, &movies, &tv, &podcasts],
            &HashMap::new(),
            &HashMap::new(),
        );
        assert!(index.contains(&path("/tv/s01e01.mkv")));
        assert!(!index.contains(&path("/music/gone.mp3")));
    }

    #[test]
    fn audio_positions_prefer_the_music_section() {
        let music = [path("/shared/a.mp3"), path("/music/b.mp3")];
        let podcasts = [path("/shared/a.mp3"), path("/podcasts/p.mp3")];
        let mut index = LibraryIndex::default();
        index.sync(
            LibrarySection::Music,
            1,
            [&music, &[], &[], &podcasts],
            &HashMap::new(),
            &HashMap::new(),
        );
        assert_eq!(
            index.audio_position(&path("/shared/a.mp3")),
            Some((LibrarySection::Music, 0))
        );
        assert_eq!(
            index.audio_position(&path("/podcasts/p.mp3")),
            Some((LibrarySection::Podcasts, 1))
        );
        assert_eq!(index.audio_position(&path("/movies/z.mkv")), None);
    }

    #[test]
    fn recently_added_is_newest_first_and_cached() {
        let dir = tempfile::tempdir().unwrap();
        let older = dir.path().join("older.mp3");
        let newer = dir.path().join("newer.mp3");
        fs::write(&older, b"a").unwrap();
        fs::write(&newer, b"b").unwrap();
        let now = SystemTime::now();
        set_mtime(&older, now - std::time::Duration::from_secs(600));
        set_mtime(&newer, now - std::time::Duration::from_secs(60));
        let music = [newer.clone(), older.clone()];

        let mut index = LibraryIndex::default();
        assert!(index.refresh_recently_added(1, &music));
        assert_eq!(index.recently_added(), &[newer, older]);
        assert!(!index.refresh_recently_added(1, &music));
        assert!(index.refresh_recently_added(2, &music));
    }

    #[test]
    fn recently_added_is_capped() {
        let dir = tempfile::tempdir().unwrap();
        let mut music = Vec::new();
        for index in 0..(RECENTLY_ADDED_LIMIT + 5) {
            let file = dir.path().join(format!("track{index}.mp3"));
            fs::write(&file, b"x").unwrap();
            set_mtime(
                &file,
                SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1),
            );
            music.push(file);
        }

        let mut index = LibraryIndex::default();
        index.refresh_recently_added(1, &music);
        assert_eq!(index.recently_added().len(), RECENTLY_ADDED_LIMIT);
    }

    fn album_metadata_for(files: &[PathBuf]) -> HashMap<PathBuf, Option<TrackMetadata>> {
        files
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let tags = crate::media::metadata::FileTags {
                    title: Some(format!("Track {index:05}")),
                    artist: Some(format!("Artist {:03}", index / 500)),
                    album: Some(format!("Album {:03}", index / 100)),
                    genre: None,
                    year: None,
                    track: Some((index % 100) as u32 + 1),
                };
                (
                    path.clone(),
                    Some(TrackMetadata {
                        tags,
                        ..Default::default()
                    }),
                )
            })
            .collect()
    }

    #[test]
    #[ignore = "large-library scaling check; run with cargo test --release -- --ignored"]
    fn indexing_a_large_library_stays_bounded() {
        let files: Vec<PathBuf> = (0..50_000)
            .map(|index| PathBuf::from(format!("/music/artist/track{index:05}.mp3")))
            .collect();
        let metadata = album_metadata_for(&files);
        let started = Instant::now();
        let mut index = LibraryIndex::default();
        index.sync(
            LibrarySection::Music,
            1,
            [&files, &[], &[], &[]],
            &HashMap::new(),
            &metadata,
        );
        let built = started.elapsed();

        let started = Instant::now();
        index.ensure_albums("", true);
        let grouped = started.elapsed();
        let albums = index.album_groups().len();

        let started = Instant::now();
        index.ensure_artists("", true);
        let artists_grouped = started.elapsed();
        let artists = index.artists().len();
        let first = index.artists()[0].key.clone();
        assert!(index.ensure_artist_albums(&first, "", true));
        let scoped = index.artist_albums().len();

        let started = Instant::now();
        for frame in 0..100 {
            // A frame either reuses the cache or re-runs the visible query.
            index.sync(
                LibrarySection::Music,
                1,
                [&files, &[], &[], &[]],
                &HashMap::new(),
                &metadata,
            );
            index.set_view(if frame % 2 == 0 { "" } else { "track1" }, true);
        }
        let frames = started.elapsed();
        println!(
            "50k rows: build {built:?}, {albums} albums grouped in {grouped:?}, \
             {artists} artists in {artists_grouped:?}, first artist holds {scoped} albums, \
             100 cached frames {frames:?}"
        );
        assert_eq!(albums, 500);
        assert_eq!(artists, 100);
        assert_eq!(scoped, 5);
        assert!(index.view().len() < files.len());
        assert!(built < std::time::Duration::from_secs(10));
        assert!(grouped < std::time::Duration::from_secs(5));
    }

    fn set_mtime(path: &Path, time: SystemTime) {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    }
}
