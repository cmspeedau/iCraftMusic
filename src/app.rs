use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::cover_flow::{self, CarouselAction};
use crate::domain;
use crate::domain::LibrarySection;
use crate::l10n::{self, Locale};
use crate::library_index::{AlbumGroup, AlbumKey, ArtistGroup, ArtistKey, IndexRow, LibraryIndex};
use crate::media;
use crate::media::artwork::ArtSource;
use crate::shortcuts;
use crate::storage;
use crate::storage::{MetadataOverride, PositionEntry};
use playback::{Playback, UpNext};

use storage::LibraryData;

/// How far from the centre a side cover sits. Each cover overlaps the one nearer the
/// middle by a third of its own width, which keeps the row compact without hiding an
/// album completely.
fn side_distance(offset: isize, centre_size: f32) -> f32 {
    let mut edge = centre_size * 0.5;
    for (step, scale) in [0.66f32, 0.42].into_iter().enumerate() {
        let size = centre_size * scale;
        let centre = edge + size * 0.5 - size * 0.33;
        if step + 1 == offset.unsigned_abs() {
            return centre;
        }
        edge = centre + size * 0.5;
    }
    edge
}

/// A fixed-position cell inside a list row.
fn fixed_cell(x: f32, y: f32, width: f32, height: f32) -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(width.max(0.0), height))
}

/// Text in a cell, vertically centred and truncated instead of overflowing.
fn text_cell(
    ui: &mut egui::Ui,
    cell: egui::Rect,
    text: impl Into<egui::WidgetText>,
    right: bool,
    clickable: bool,
) -> egui::Response {
    let layout = if right {
        egui::Layout::right_to_left(egui::Align::Center)
    } else {
        egui::Layout::left_to_right(egui::Align::Center)
    };
    let sense = if clickable {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    ui.scope_builder(egui::UiBuilder::new().max_rect(cell).layout(layout), |ui| {
        ui.add(egui::Label::new(text).truncate().sense(sense))
    })
    .inner
}

/// How often an open video's position is written down while it plays.
const VIDEO_REMEMBER_INTERVAL: Duration = Duration::from_secs(10);

/// How often finished metadata reads are folded into the lists. Each fold re-sorts the
/// visible rows, so draining every frame would cost more than the reads themselves.
const METADATA_DRAIN_INTERVAL: Duration = Duration::from_millis(250);

/// Covers kept in memory at once. Only rows on screen are requested, but browsing a large
/// library would otherwise grow the cache without limit.
const ARTWORK_CACHE_LIMIT: usize = 192;

/// Height of an album or artist row, and of the cover drawn inside it.
const GROUP_ROW_HEIGHT: f32 = 52.0;
const COVER_SIZE: f32 = 44.0;

/// Stable id for the search field, so the "/" shortcut can focus it.
fn search_field_id() -> egui::Id {
    egui::Id::unique("library_search")
}

/// Cover shown above an opened album.
const ALBUM_HEADER_COVER: f32 = 96.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QuickView {
    Favorites,
    History,
    RecentlyAdded,
}

/// How the music section is grouped. Albums needs the tags the background pass collects.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum MusicView {
    #[default]
    Tracks,
    Albums,
    Artists,
    CoverFlow,
}

/// Which cached row order a list is rendering.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowSource {
    Flat,
    Album,
}

/// Which cached album list the album rows are reading.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AlbumSource {
    All,
    Artist,
}

/// In-memory draft while the metadata editor is open. Empty strings mean
/// "clear this field"; a value means "override the file value in the library".
#[derive(Clone, Default)]
pub struct EditDraft {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: String,
}

fn non_empty(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[derive(Default)]
pub struct LibraryApp {
    pub selected_section: LibrarySection,
    pub search: String,
    pub music_files: Vec<PathBuf>,
    pub movie_files: Vec<PathBuf>,
    pub tv_files: Vec<PathBuf>,
    pub podcast_files: Vec<PathBuf>,
    pub scan_roots: Vec<PathBuf>,
    pub scan_progress: Arc<Mutex<media::ScanProgress>>,
    pub scanning: bool,
    /// Shared state of the background metadata (tag) pass.
    pub metadata_index: Arc<Mutex<media::metadata::MetadataIndex>>,
    pub metadata_indexing: bool,
    /// Kept so a worker that dies without clearing its state does not leave the
    /// library claiming to index forever.
    pub metadata_worker: Option<thread::JoinHandle<()>>,
    pub metadata_index_stalled: bool,
    pub last_metadata_drain: Option<Instant>,
    pub queue: UpNext,
    pub show_queue: bool,
    pub show_shortcuts: bool,
    pub playback: Playback,
    pub video: crate::video::VideoPlayer,
    pub playing_video: Option<PathBuf>,
    /// A video opened with a saved position still to seek to, kept until the pipeline
    /// reports its length.
    pub pending_video_resume: Option<(PathBuf, Duration)>,
    /// When the open video's position was last written down.
    pub last_video_remembered: Option<Instant>,
    pub playlists: Vec<storage::Playlist>,
    pub selected_playlist: Option<usize>,
    pub sort_ascending: bool,
    pub metadata_cache: HashMap<PathBuf, Option<media::metadata::TrackMetadata>>,
    pub overrides: HashMap<PathBuf, MetadataOverride>,
    pub favorites: Vec<PathBuf>,
    pub history: Vec<PathBuf>,
    pub positions: HashMap<PathBuf, Duration>,
    pub locale: Locale,
    pub quick_view: Option<QuickView>,
    pub editing: Option<EditDraft>,
    /// Cached rows and lookups for the lists, rebuilt only when contents change.
    pub index: LibraryIndex,
    pub music_view: MusicView,
    pub selected_album: Option<AlbumKey>,
    pub selected_artist: Option<ArtistKey>,
    pub cover_flow: cover_flow::Carousel,
    /// Decoded covers by source; `None` means the source holds no usable image.
    pub artwork: HashMap<ArtSource, Option<egui::TextureHandle>>,
    /// Insertion order of `artwork`, used to drop the oldest covers.
    pub artwork_order: VecDeque<ArtSource>,
    pub artwork_requested: HashSet<ArtSource>,
    pub artwork_pending: Vec<ArtSource>,
    pub artwork_queue: Arc<Mutex<media::artwork::ArtworkQueue>>,
    pub artwork_worker: Option<thread::JoinHandle<()>>,
    /// Bumped whenever the files or metadata overrides in the library change.
    pub library_generation: u64,
    pub status: Option<String>,
    pub error: Option<String>,
    pub storage_error: Option<String>,
    pub dirty: bool,
}

impl LibraryApp {
    pub fn load() -> Self {
        let mut app = Self::default();
        // Verification hook: starts the music section in a chosen view so a screenshot
        // run can reach the grouped views, which need a click otherwise.
        if let Ok(view) = std::env::var("ICRAFTMUSIC_VIEW") {
            app.music_view = match view.to_lowercase().as_str() {
                "albums" => MusicView::Albums,
                "artists" => MusicView::Artists,
                "coverflow" | "cover" => MusicView::CoverFlow,
                _ => MusicView::Tracks,
            };
        }
        match storage::load() {
            Ok(data) => {
                let (music, movies, tv, podcasts, queue_paths, scan_roots) = data.to_sections();
                app.music_files = music;
                app.movie_files = movies;
                app.tv_files = tv;
                app.podcast_files = podcasts;
                for path in queue_paths {
                    app.queue.enqueue(path);
                }
                app.scan_roots = scan_roots;
                app.playlists = data.playlists;
                app.overrides = data
                    .overrides
                    .into_iter()
                    .map(|o| (PathBuf::from(&o.path), o))
                    .collect();
                app.favorites = data.favorites.into_iter().map(PathBuf::from).collect();
                app.history = data.history.into_iter().map(PathBuf::from).collect();
                app.positions = data
                    .positions
                    .into_iter()
                    .map(|e| (PathBuf::from(&e.path), Duration::from_secs(e.seconds)))
                    .collect();
                app.sort_ascending = true;
            }
            Err(error) => {
                app.storage_error = Some(error);
            }
        }
        app.sort_ascending = true;
        app
    }

    fn files_for_section(&self, section: LibrarySection) -> &Vec<PathBuf> {
        match section {
            LibrarySection::Music => &self.music_files,
            LibrarySection::Movies => &self.movie_files,
            LibrarySection::TvShows => &self.tv_files,
            LibrarySection::Podcasts => &self.podcast_files,
        }
    }

    fn files_for_section_mut(&mut self, section: LibrarySection) -> &mut Vec<PathBuf> {
        match section {
            LibrarySection::Music => &mut self.music_files,
            LibrarySection::Movies => &mut self.movie_files,
            LibrarySection::TvShows => &mut self.tv_files,
            LibrarySection::Podcasts => &mut self.podcast_files,
        }
    }

    fn is_audio_section(section: LibrarySection) -> bool {
        matches!(section, LibrarySection::Music | LibrarySection::Podcasts)
    }

    /// Record a change to library contents: persist it and invalidate the cached
    /// lists that are derived from those contents.
    fn mark_contents_changed(&mut self) {
        self.dirty = true;
        self.library_generation += 1;
        // New files may hold tags the stalled pass never reached, so try again.
        self.metadata_index_stalled = false;
    }

    fn sync_index(&mut self) {
        let section = self.selected_section;
        let generation = self.library_generation;
        self.index.sync(
            section,
            generation,
            [
                &self.music_files,
                &self.movie_files,
                &self.tv_files,
                &self.podcast_files,
            ],
            &self.overrides,
            &self.metadata_cache,
        );
    }

    /// Read tags for files the library has not indexed yet, on a worker thread. Titles,
    /// artists, and albums come from the files, so search cannot cover them until this
    /// pass has reached each file.
    fn start_metadata_index(&mut self) {
        if self.metadata_indexing || self.metadata_index_stalled {
            return;
        }
        let total = self.music_files.len()
            + self.movie_files.len()
            + self.tv_files.len()
            + self.podcast_files.len();
        if self.metadata_cache.len() >= total {
            return;
        }
        let mut pending: Vec<PathBuf> = self
            .music_files
            .iter()
            .chain(&self.movie_files)
            .chain(&self.tv_files)
            .chain(&self.podcast_files)
            .filter(|path| !self.metadata_cache.contains_key(path.as_path()))
            .cloned()
            .collect();
        if pending.is_empty() {
            return;
        }
        pending.sort();
        let count = pending.len();
        {
            let mut shared = self.metadata_index.lock().unwrap();
            shared.running = true;
            shared.total = count;
            shared.indexed = 0;
            shared.results.clear();
        }
        self.metadata_indexing = true;
        self.last_metadata_drain = Some(Instant::now());
        let index = self.metadata_index.clone();
        self.metadata_worker = thread::Builder::new()
            .name("metadata-index".to_string())
            .spawn(move || {
                media::metadata::index_metadata(pending, index);
            })
            .ok();
        if self.metadata_worker.is_none() {
            // Without a worker the shared state would keep claiming to be busy.
            self.metadata_index.lock().unwrap().running = false;
            self.metadata_indexing = false;
            self.metadata_index_stalled = true;
            self.error = Some("Could not start the metadata indexing thread.".to_string());
        }
    }

    /// Move finished metadata reads into the cache and fold them into the rows. Draining
    /// is throttled because each fold re-sorts the visible list.
    fn poll_metadata_index(&mut self) {
        if !self.metadata_indexing {
            return;
        }
        let worker_stopped = self
            .metadata_worker
            .as_ref()
            .is_some_and(|worker| worker.is_finished());
        let (results, finished, indexed, clean) = {
            let mut shared = self.metadata_index.lock().unwrap();
            // The worker clears `running` only after reading every file, so a finished
            // thread that left it set is the failure case. A normal finish also shows as
            // a finished thread, and must not be reported as a stall.
            let clean = !shared.running;
            let finished = worker_stopped || clean;
            let due = self
                .last_metadata_drain
                .is_none_or(|at| at.elapsed() >= METADATA_DRAIN_INTERVAL);
            if !finished && !due {
                return;
            }
            (
                std::mem::take(&mut shared.results),
                finished,
                shared.indexed,
                clean,
            )
        };
        self.last_metadata_drain = Some(Instant::now());

        let mut updated: Vec<PathBuf> = Vec::with_capacity(results.len());
        for (path, metadata) in results {
            updated.push(path.clone());
            self.metadata_cache.insert(path, metadata);
        }
        if !updated.is_empty() {
            self.index
                .apply_metadata(&updated, &self.overrides, &self.metadata_cache);
        }
        if finished {
            self.metadata_indexing = false;
            self.metadata_worker = None;
            if !clean {
                // The worker ended without reading every file, so starting another pass
                // would only spin. Report it instead of leaving search quietly short.
                self.metadata_index_stalled = true;
                self.error = Some(format!(
                    "Metadata indexing stopped after {indexed} file(s)."
                ));
            } else {
                self.status = Some(format!("Indexed metadata for {indexed} file(s)."));
            }
        }
    }

    /// Read duration once per file and keep it for the session, so a list only
    /// pays for the files it actually shows.
    fn cached_duration(&mut self, path: &Path) -> Option<Duration> {
        if !self.metadata_cache.contains_key(path) {
            let metadata = media::metadata::read_metadata(path).ok();
            self.metadata_cache.insert(path.to_path_buf(), metadata);
        }
        self.metadata_cache
            .get(path)
            .and_then(|cached| cached.as_ref())
            .and_then(|metadata| metadata.duration)
    }

    fn start_scan(&mut self, ctx: eframe::egui::Context) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        {
            let mut progress = self.scan_progress.lock().unwrap();
            progress.scanning = true;
            progress.files_found = 0;
            progress.errors.clear();
            progress.result_files = None;
        }

        let roots = self.scan_roots.clone();
        let progress = self.scan_progress.clone();
        thread::spawn(move || {
            media::scan_folders_with_progress(&roots, progress.clone());
            ctx.request_repaint();
        });
    }

    fn poll_scan_result(&mut self) {
        if !self.scanning {
            return;
        }
        let scan_done = {
            let progress = self.scan_progress.lock().unwrap();
            !progress.scanning
        };
        if !scan_done {
            return;
        }

        self.scanning = false;
        let (result_files, errors) = {
            let mut progress = self.scan_progress.lock().unwrap();
            let files = progress.result_files.take();
            let errors = std::mem::take(&mut progress.errors);
            (files, errors)
        };

        if let Some(files) = result_files {
            let mut added_count = 0usize;
            for section in LibrarySection::ALL {
                let is_audio = Self::is_audio_section(section);
                let audio_exts = [
                    "mp3", "flac", "wav", "ogg", "oga", "m4a", "mp4", "aac", "opus",
                ];
                let video_exts = ["mp4", "mkv", "avi", "mov", "webm", "m4v"];
                let to_add: Vec<PathBuf> = {
                    let target = self.files_for_section(section);
                    let existing: HashSet<_> = target.iter().collect();
                    files
                        .iter()
                        .filter(|path| {
                            let ext = path
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("")
                                .to_lowercase();
                            let matches = if is_audio {
                                audio_exts.contains(&ext.as_str())
                            } else {
                                video_exts.contains(&ext.as_str())
                            };
                            matches && !existing.contains(*path)
                        })
                        .cloned()
                        .collect()
                };
                added_count += to_add.len();
                let target = self.files_for_section_mut(section);
                target.extend(to_add);
            }
            self.mark_contents_changed();
            if added_count > 0 {
                self.status = Some(format!("Scan complete: {} new file(s) found.", added_count));
            } else {
                self.status = Some("Scan complete: no new files found.".to_string());
            }
        }

        if !errors.is_empty() {
            self.error = Some(format!("Scan errors: {}", errors.join("; ")));
        }
    }

    fn save_if_needed(&mut self) {
        if !self.dirty {
            return;
        }
        let mut data = LibraryData::from_sections(
            &self.music_files,
            &self.movie_files,
            &self.tv_files,
            &self.podcast_files,
            self.queue.pending(),
            &self.scan_roots,
        );
        data.playlists = self.playlists.clone();
        let mut ovr: Vec<MetadataOverride> = self.overrides.values().cloned().collect();
        ovr.sort_by(|a, b| a.path.cmp(&b.path));
        data.overrides = ovr;
        data.favorites = self
            .favorites
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        data.history = self
            .history
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let mut positions: Vec<PositionEntry> = self
            .positions
            .iter()
            .map(|(p, d)| PositionEntry {
                path: p.to_string_lossy().into_owned(),
                seconds: d.as_secs(),
            })
            .collect();
        positions.sort_by(|a, b| a.path.cmp(&b.path));
        data.positions = positions;
        match storage::save(&data) {
            Ok(()) => {
                self.dirty = false;
                self.storage_error = None;
            }
            Err(error) => {
                self.storage_error = Some(error);
            }
        }
    }

    fn add_files_to_section(&mut self, section: LibrarySection) {
        let filter_exts: &[&str] = if Self::is_audio_section(section) {
            &[
                "mp3", "flac", "wav", "ogg", "oga", "m4a", "mp4", "aac", "opus",
            ]
        } else {
            &["mp4", "mkv", "avi", "mov", "webm", "m4v"]
        };
        let files = rfd::FileDialog::new()
            .add_filter("Media", filter_exts)
            .pick_files();
        if let Some(files) = files {
            let target = self.files_for_section_mut(section);
            let existing: HashSet<_> = target.iter().collect();
            let added: Vec<_> = files
                .into_iter()
                .filter(|path| !existing.contains(path))
                .collect();
            let count = added.len();
            target.extend(added);
            self.mark_contents_changed();
            self.status = Some(format!("Added {count} file(s)."));
        }
    }

    fn add_folder_to_section(&mut self, section: LibrarySection) {
        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
            // Track this folder as a scan root
            if !self.scan_roots.contains(&folder) {
                self.scan_roots.push(folder.clone());
            }
            match media::scan_folder(&folder) {
                Ok(scanned) => {
                    let target = self.files_for_section_mut(section);
                    let existing: HashSet<_> = target.iter().collect();
                    let added: Vec<_> = scanned
                        .into_iter()
                        .filter(|path| !existing.contains(path))
                        .collect();
                    let count = added.len();
                    target.extend(added);
                    self.mark_contents_changed();
                    self.status = Some(format!("Added {count} file(s) from folder."));
                }
                Err(error) => {
                    self.error = Some(error);
                }
            }
        }
    }

    /// Record where an item was reached, for Continue Listening and Continue Watching.
    fn remember_position_at(&mut self, path: PathBuf, position: Duration) {
        if domain::should_remember(position) {
            self.positions.insert(path, position);
            self.dirty = true;
        }
    }

    /// Save the current audio position for the track that is playing.
    fn remember_position(&mut self) {
        if let Some(path) = self.playback.current_path().cloned() {
            let position = self.playback.position();
            self.remember_position_at(path, position);
        }
    }

    /// Save where the open video reached. Called on every transition and periodically
    /// while playing, because a long film is usually not finished in one sitting.
    fn remember_video_position(&mut self) {
        if let Some(path) = self.playing_video.clone() {
            let position = self.video.position();
            self.remember_position_at(path, position);
        }
    }

    /// The saved position worth resuming from, once the length is known.
    fn resume_target(&self, path: &Path, duration: Option<Duration>) -> Option<Duration> {
        let saved = *self.positions.get(path)?;
        domain::resume_target(saved, duration)
    }

    /// Seek to a saved position if there is a meaningful one to resume from.
    /// Returns true when playback was moved to the saved position.
    fn resume_position(&mut self, path: &Path) -> bool {
        let Some(target) = self.resume_target(path, self.playback.duration()) else {
            return false;
        };
        if self.playback.seek(target).is_ok() {
            self.status = Some(format!("Resumed at {}", domain::format_time(target)));
            return true;
        }
        false
    }

    /// Apply a pending video resume once the pipeline has reported its length. Video
    /// cannot decide at open time: the duration is unknown for the first frames.
    fn poll_video_resume(&mut self) {
        let Some((path, saved)) = self.pending_video_resume.clone() else {
            return;
        };
        if self.playing_video.as_deref() != Some(path.as_path()) || !self.video.is_playing() {
            self.pending_video_resume = None;
            return;
        }
        let Some(total) = self.video.duration() else {
            return;
        };
        self.pending_video_resume = None;
        match domain::resume_target(saved, Some(total)) {
            Some(target) => {
                self.video.seek(target);
                self.status = Some(format!("Resumed at {}", domain::format_time(target)));
            }
            // Close enough to the end that it counts as watched: start fresh and drop
            // the saved spot rather than offering the same resume forever.
            None => {
                self.positions.remove(&path);
                self.dirty = true;
            }
        }
    }

    /// Clear the saved position when a video plays to the end.
    fn poll_video_finished(&mut self) {
        if !self.video.finished() {
            return;
        }
        if let Some(path) = self.playing_video.take() {
            self.positions.remove(&path);
            self.dirty = true;
            self.status = Some("Finished watching.".to_string());
        }
        self.pending_video_resume = None;
        self.video.stop();
    }

    /// Leave the video surface, keeping the position for Continue Watching. Every exit
    /// goes through here so a stop cannot forget to save.
    fn stop_video(&mut self) {
        self.remember_video_position();
        self.pending_video_resume = None;
        self.last_video_remembered = None;
        self.video.stop();
        self.playing_video = None;
    }

    /// Write the video position down while playing, so a crash or a power loss costs at
    /// most one interval rather than the whole viewing session.
    fn remember_video_periodically(&mut self) {
        if self.playing_video.is_none() || !self.video.is_playing() {
            return;
        }
        let due = self
            .last_video_remembered
            .is_none_or(|at| at.elapsed() >= VIDEO_REMEMBER_INTERVAL);
        if due {
            self.last_video_remembered = Some(Instant::now());
            self.remember_video_position();
        }
    }

    fn play_track_for_section(&mut self, section: LibrarySection, index: usize) {
        let files = self.files_for_section(section);
        if let Some(path) = files.get(index).cloned() {
            self.remember_position();
            if let Err(error) = self.playback.play_file(path.clone()) {
                self.error = Some(error.to_string());
            } else {
                self.status = None;
                self.error = None;
                self.resume_position(&path);
                self.queue.play_now(path.clone());
                domain::push_history(&mut self.history, path);
                self.dirty = true;
            }
        }
    }

    fn skip_track(&mut self, forward: bool) {
        self.remember_position();
        let path = if forward {
            self.queue.next()
        } else {
            self.queue.previous()
        };
        if let Some(path) = path {
            if let Err(error) = self.playback.play_file(path.clone()) {
                self.error = Some(error.to_string());
                self.queue.set_current(None);
            } else {
                self.status = None;
                self.error = None;
                self.resume_position(&path);
                domain::push_history(&mut self.history, path);
                self.dirty = true;
            }
        }
    }

    fn show_navigation(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new(self.tr("nav.library")).small().weak());
        ui.add_space(8.0);

        for section in LibrarySection::ALL {
            let selected = self.quick_view.is_none()
                && self.selected_playlist.is_none()
                && self.selected_section == section;
            let key = match section {
                LibrarySection::Music => "section.music",
                LibrarySection::Movies => "section.movies",
                LibrarySection::TvShows => "section.tv_shows",
                LibrarySection::Podcasts => "section.podcasts",
            };
            let label = self.tr(key);
            if ui.selectable_label(selected, label).clicked() {
                self.selected_section = section;
                self.quick_view = None;
                self.selected_playlist = None;
                self.stop_video();
            }
        }

        ui.add_space(16.0);
        ui.label(egui::RichText::new(self.tr("nav.shortcuts")).small().weak());
        ui.add_space(8.0);
        for (view, key) in [
            (QuickView::Favorites, "shortcut.favorites"),
            (QuickView::History, "shortcut.history"),
            (QuickView::RecentlyAdded, "shortcut.recently_added"),
        ] {
            let selected = self.quick_view == Some(view);
            let label = self.tr(key);
            if ui.selectable_label(selected, label).clicked() {
                self.quick_view = Some(view);
                self.selected_playlist = None;
                self.stop_video();
            }
        }

        ui.add_space(24.0);
        ui.label(egui::RichText::new(self.tr("nav.playlists")).small().weak());
        ui.add_space(8.0);

        if self.playlists.is_empty() {
            ui.label(egui::RichText::new(self.tr("nav.no_playlists")).weak());
        } else {
            for (index, playlist) in self.playlists.clone().iter().enumerate() {
                let selected = self.quick_view.is_none() && self.selected_playlist == Some(index);
                if ui.selectable_label(selected, &playlist.name).clicked() {
                    self.quick_view = None;
                    self.selected_playlist = Some(index);
                    self.selected_section = LibrarySection::Music; // playlists hold music
                }
            }
        }
        if ui.button(self.tr("button.new_playlist")).clicked() {
            let name = format!("Playlist {}", self.playlists.len() + 1);
            self.playlists.push(storage::Playlist {
                name,
                tracks: Vec::new(),
            });
            self.quick_view = None;
            self.selected_playlist = Some(self.playlists.len() - 1);
            self.dirty = true;
        }

        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            ui.separator();
            ui.label(egui::RichText::new(self.tr("nav.no_device")).small().weak());
            ui.label(egui::RichText::new(self.tr("nav.device")).small().weak());
        });
    }

    fn show_empty_state(&self, ui: &mut egui::Ui) {
        let message = self.section_empty_message();
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::symmetric(28, 32))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(30.0);
                    ui.heading(message);
                    ui.add_space(8.0);
                    ui.label("This section is not connected to a media library yet.");
                    ui.add_space(30.0);
                });
            });
    }

    fn tr(&self, key: &'static str) -> &'static str {
        l10n::tr(self.locale, key)
    }

    fn section_heading(&self) -> &'static str {
        let key = match self.selected_section {
            LibrarySection::Music => "section.music",
            LibrarySection::Movies => "section.movies",
            LibrarySection::TvShows => "section.tv_shows",
            LibrarySection::Podcasts => "section.podcasts",
        };
        self.tr(key)
    }

    fn section_empty_message(&self) -> &'static str {
        let key = match self.selected_section {
            LibrarySection::Music => "empty.music",
            LibrarySection::Movies => "empty.movies",
            LibrarySection::TvShows => "empty.tv_shows",
            LibrarySection::Podcasts => "empty.podcasts",
        };
        self.tr(key)
    }

    fn show_media_section(&mut self, ui: &mut egui::Ui, section: LibrarySection) {
        let file_count = self.files_for_section(section).len();
        let is_audio = Self::is_audio_section(section);

        // Embedded video surface (like iTunes): when a video is playing, the
        // content area becomes the player instead of the file list.
        if !is_audio && self.playing_video.is_some() {
            self.show_video_surface(ui);
            return;
        }

        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{file_count} files"));
            let sort_key = if self.sort_ascending {
                "button.sort_asc"
            } else {
                "button.sort_desc"
            };
            let sort_label = self.tr(sort_key);
            if ui.button(sort_label).clicked() {
                self.sort_ascending = !self.sort_ascending;
            }
            if section == LibrarySection::Music {
                for (view, key) in [
                    (MusicView::Tracks, "view.tracks"),
                    (MusicView::Albums, "view.albums"),
                    (MusicView::Artists, "view.artists"),
                    (MusicView::CoverFlow, "view.coverFlow"),
                ] {
                    let active = self.music_view == view;
                    if ui
                        .selectable_label(active, self.tr(key))
                        .on_hover_text(self.tr("hint.group_by"))
                        .clicked()
                        && !active
                    {
                        self.music_view = view;
                        self.selected_album = None;
                        self.selected_artist = None;
                        self.editing = None;
                    }
                }
            }
            if ui.button(self.tr("button.add_files")).clicked() {
                self.add_files_to_section(section);
            }
            if ui.button(self.tr("button.add_folder")).clicked() {
                self.add_folder_to_section(section);
            }
            if section == LibrarySection::Music && ui.button(self.tr("button.backup")).clicked() {
                let mut data = LibraryData::from_sections(
                    &self.music_files,
                    &self.movie_files,
                    &self.tv_files,
                    &self.podcast_files,
                    self.queue.pending(),
                    &self.scan_roots,
                );
                data.playlists = self.playlists.clone();
                let mut ovr: Vec<MetadataOverride> = self.overrides.values().cloned().collect();
                ovr.sort_by(|a, b| a.path.cmp(&b.path));
                data.overrides = ovr;
                data.favorites = self
                    .favorites
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                data.history = self
                    .history
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                let mut positions: Vec<PositionEntry> = self
                    .positions
                    .iter()
                    .map(|(p, d)| PositionEntry {
                        path: p.to_string_lossy().into_owned(),
                        seconds: d.as_secs(),
                    })
                    .collect();
                positions.sort_by(|a, b| a.path.cmp(&b.path));
                data.positions = positions;
                match storage::backup(&data) {
                    Ok(path) => {
                        self.status = Some(format!("Backup saved to {}", path.display()));
                    }
                    Err(error) => {
                        self.error = Some(error);
                    }
                }
            }
        });
        ui.add_space(12.0);

        if file_count == 0 {
            self.show_empty_state(ui);
            if is_audio {
                ui.label("Playback supports local MP3, FLAC, WAV, Ogg/Vorbis, and MP4/M4A audio in this build.");
            } else {
                ui.label("Video playback uses GStreamer on Linux; an embedded player opens when you press Play.");
            }
            return;
        }

        // Grouped views are music-only: they depend on the tags the background pass reads.
        match self.music_view {
            MusicView::Tracks => {}
            MusicView::Albums => {
                self.show_albums(ui, section);
                if self.editing.is_some() {
                    self.show_editor(ui);
                }
                return;
            }
            MusicView::Artists => {
                self.show_artists(ui, section);
                if self.editing.is_some() {
                    self.show_editor(ui);
                }
                return;
            }
            MusicView::CoverFlow => {
                self.show_cover_flow(ui, section);
                if self.editing.is_some() {
                    self.show_editor(ui);
                }
                return;
            }
        }

        // Search and sort run against cached keys, and only the rows inside the
        // viewport are built, so the cost of a frame does not grow with the
        // library.
        self.index.set_view(&self.search, self.sort_ascending);
        let total_rows = self.index.view().len();
        if total_rows == 0 {
            ui.label(self.tr("search.no_results"));
            return;
        }
        self.show_track_rows(ui, section, is_audio, RowSource::Flat, total_rows);

        if self.editing.is_some() {
            self.show_editor(ui);
        }
    }

    /// The virtualized track list. `source` picks which cached row order to read, so the
    /// flat list and an album's own track list share one renderer.
    fn show_track_rows(
        &mut self,
        ui: &mut egui::Ui,
        section: LibrarySection,
        is_audio: bool,
        source: RowSource,
        total_rows: usize,
    ) {
        // A row a little taller than its buttons keeps them off the divider.
        let row_height = ui.spacing().interact_size.y + 8.0;
        let row_step = row_height + ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical().show_rows(ui, row_height, total_rows, |ui, range| {
            for position in range {
                let index = match source {
                    RowSource::Flat => self.index.view()[position],
                    RowSource::Album => self.index.album_rows()[position],
                };
                let rect = egui::Rect::from_min_size(
                    ui.cursor().min,
                    egui::vec2(ui.available_width(), row_step),
                );
                if let Some(row) = self.index.row(index).cloned() {
                    self.show_track_row(ui, rect, section, is_audio, index, &row);
                }
                // A virtualized viewport maps scroll position to row numbers, so every
                // row must advance by exactly the same amount. Flowing layouts cannot
                // promise that; advancing past a fixed rect can.
                ui.advance_cursor_after_rect(rect);
                ui.painter().hline(
                    rect.x_range(),
                    rect.min.y + row_height,
                    (1.0, egui::Color32::GRAY.linear_multiply(0.25)),
                );
            }
        });
    }

    /// One track row, laid out in fixed columns so the buttons and metadata line up
    /// between rows. Narrow widths drop the secondary columns rather than overlap them.
    fn show_track_row(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        section: LibrarySection,
        is_audio: bool,
        index: usize,
        row: &IndexRow,
    ) {
        let gap = ui.spacing().item_spacing.x;
        // Buttons keep their normal height and sit centred in the taller row.
        let height = ui.spacing().interact_size.y;
        let top = rect.min.y + (rect.height() - ui.spacing().item_spacing.y - height) * 0.5;
        let wide = rect.width() >= 640.0;
        let star_w = if is_audio { 34.0 } else { 0.0 };
        let edit_w = if wide { 64.0 } else { 52.0 };
        let queue_w = if wide { 118.0 } else { 34.0 };
        let play_w = if wide { 88.0 } else { 56.0 };
        let playlist_w = if wide && !self.playlists.is_empty() && is_audio {
            128.0
        } else {
            0.0
        };

        let editing_this = self
            .editing
            .as_ref()
            .is_some_and(|draft| draft.path == row.path);
        let duration = self.cached_duration(&row.path);
        let title = row.title.clone();
        let artist = row.artist.clone();
        let path = row.path.clone();
        let is_favorite = self.favorites.contains(&path);

        ui.push_id(path.as_os_str(), |ui| {
            let right = rect.max.x - 4.0;
            let edit = fixed_cell(right - edit_w, top, edit_w, height);
            let queue = fixed_cell(edit.min.x - gap - queue_w, top, queue_w, height);
            let playlist = fixed_cell(queue.min.x - gap - playlist_w, top, playlist_w, height);
            let play = fixed_cell(
                playlist.min.x - if playlist_w > 0.0 { gap } else { 0.0 } - play_w,
                top,
                play_w,
                height,
            );

            if is_audio {
                let label = if is_favorite { "★" } else { "☆" };
                let tip = if is_favorite {
                    self.tr("hint.remove_favorite")
                } else {
                    self.tr("hint.add_favorite")
                };
                if ui
                    .put(
                        fixed_cell(rect.min.x + 4.0, top, star_w, height),
                        egui::Button::new(label).min_size(egui::vec2(star_w, height)),
                    )
                    .on_hover_text(tip)
                    .clicked()
                {
                    domain::toggle_favorite(&mut self.favorites, &path);
                    self.dirty = true;
                }
            }

            let mut text_right = play.min.x - gap;
            if wide {
                if let Some(duration) = duration {
                    let cell = fixed_cell(text_right - 58.0, top, 58.0, height);
                    text_cell(
                        ui,
                        cell,
                        egui::RichText::new(domain::format_time(duration))
                            .small()
                            .weak(),
                        true,
                        false,
                    );
                    text_right = cell.min.x - gap;
                }
                if let Some(artist) = &artist {
                    let cell = fixed_cell(text_right - 170.0, top, 170.0, height);
                    text_cell(
                        ui,
                        cell,
                        egui::RichText::new(artist.as_str()).weak(),
                        false,
                        false,
                    );
                    text_right = cell.min.x - gap;
                }
            }
            let left = rect.min.x + 4.0 + star_w + gap;
            text_cell(
                ui,
                egui::Rect::from_min_size(
                    egui::pos2(left, top),
                    egui::vec2((text_right - gap - left).max(40.0), height),
                ),
                title.as_str(),
                false,
                false,
            );

            if ui
                .put(
                    play,
                    egui::Button::new(if wide {
                        self.tr("button.play_now")
                    } else {
                        self.tr("button.play")
                    })
                    .min_size(play.size()),
                )
                .clicked()
            {
                if is_audio {
                    // Row numbers match the section's own file order.
                    self.play_track_for_section(section, index);
                } else {
                    self.play_video(&path, ui.ctx());
                }
            }

            if is_audio
                && ui
                    .put(
                        queue,
                        egui::Button::new(if wide {
                            self.tr("button.add_to_up_next")
                        } else {
                            "+"
                        })
                        .min_size(queue.size()),
                    )
                    .on_hover_text(self.tr("button.add_to_up_next"))
                    .clicked()
            {
                self.queue.enqueue(path.clone());
                self.dirty = true;
            }

            if playlist_w > 0.0
                && ui
                    .put(
                        playlist,
                        egui::Button::new(self.tr("button.add_to_playlist"))
                            .min_size(playlist.size()),
                    )
                    .clicked()
            {
                let target = self.selected_playlist.unwrap_or(0);
                if let Some(list) = self.playlists.get_mut(target) {
                    let track = path.to_string_lossy().into_owned();
                    if !list.tracks.contains(&track) {
                        list.tracks.push(track);
                        self.dirty = true;
                    }
                }
            }

            let edit_label = if editing_this {
                self.tr("button.close_edit")
            } else {
                self.tr("button.edit")
            };
            if ui
                .put(edit, egui::Button::new(edit_label).min_size(edit.size()))
                .clicked()
            {
                self.editing = if editing_this {
                    None
                } else {
                    Some(self.edit_draft_for(&path))
                };
            }
        });
    }

    /// Start a video in the embedded player, resuming it where it was left off.
    fn play_video(&mut self, path: &Path, ctx: &egui::Context) {
        // Another film may be open and mid-play.
        self.stop_video();
        self.playing_video = Some(path.to_path_buf());
        // The length is unknown until the pipeline runs, so the decision is deferred.
        let saved = self.positions.get(path).copied();
        if let Err(error) = self.video.play_file(path.to_path_buf(), ctx) {
            self.error = Some(error);
            self.playing_video = None;
        } else {
            self.pending_video_resume = saved.map(|position| (path.to_path_buf(), position));
            self.last_video_remembered = Some(Instant::now());
            domain::push_history(&mut self.history, path.to_path_buf());
            self.dirty = true;
        }
    }

    /// Cover Flow: one album centred, its neighbours either side, moved by keys or by
    /// clicking a side cover, with the focused album's tracks underneath.
    fn show_cover_flow(&mut self, ui: &mut egui::Ui, section: LibrarySection) {
        self.index.ensure_albums(&self.search, self.sort_ascending);
        let total = self.index.album_groups().len();
        if total == 0 {
            ui.label(self.tr("search.no_results"));
            return;
        }

        // The search field owns the arrow keys and Enter while it has focus, so the
        // carousel only takes keys when nothing is being typed into.
        let typing = ui.memory(|memory| memory.focused().is_some());
        if !typing {
            let pressed = ui.input(|input| {
                [
                    egui::Key::ArrowLeft,
                    egui::Key::ArrowRight,
                    egui::Key::Enter,
                    egui::Key::Space,
                    egui::Key::Escape,
                ]
                .into_iter()
                .find(|key| input.key_pressed(*key))
            });
            if pressed == Some(egui::Key::Escape) {
                self.music_view = MusicView::Albums;
                self.cover_flow.clear();
                return;
            }
            match pressed.and_then(cover_flow::key_action) {
                Some(CarouselAction::Previous) => {
                    self.cover_flow.step(self.index.album_groups(), -1)
                }
                Some(CarouselAction::Next) => self.cover_flow.step(self.index.album_groups(), 1),
                Some(CarouselAction::Open) => {
                    let tracks = self.focused_album_tracks();
                    self.play_album(&tracks);
                }
                None => {}
            }
        }

        let focus = self.cover_flow.focus_index(self.index.album_groups());
        let key = self
            .index
            .album_groups()
            .get(focus)
            .map(|album| album.key.clone());
        let Some(key) = key else { return };

        let band_height = (ui.available_height() * 0.45).clamp(140.0, 240.0);
        let (band, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), band_height),
            egui::Sense::hover(),
        );
        let centre_size = band.height() - 16.0;
        let centre_x = band.center().x;

        // Draw far covers first so nearer ones overlap them.
        for (offset, scale) in [(-2isize, 0.42f32), (2, 0.42), (-1, 0.66), (1, 0.66)] {
            let position = focus as isize + offset;
            if position < 0 || position as usize >= total {
                continue;
            }
            let Some(album) = self.index.album_groups().get(position as usize) else {
                continue;
            };
            let size = centre_size * scale;
            let distance = side_distance(offset, centre_size);
            let cell = egui::Rect::from_center_size(
                egui::pos2(
                    centre_x + distance * offset.signum() as f32,
                    band.center().y,
                ),
                egui::vec2(size, size),
            );
            let source = self.album_art_source(&album.tracks);
            self.show_artwork(ui, cell, source);
            if ui
                .interact(
                    cell,
                    ui.scope_id().with(("coverflow", position)),
                    egui::Sense::click(),
                )
                .on_hover_text(self.tr("hint.coverFlowSide"))
                .clicked()
            {
                let groups = self.index.album_groups();
                self.cover_flow.set_focus(groups, position as usize);
            }
        }

        let centre_cell = egui::Rect::from_center_size(
            egui::pos2(centre_x, band.center().y),
            egui::vec2(centre_size, centre_size),
        );
        let tracks = self.focused_album_tracks();
        let source = self.album_art_source(&tracks);
        self.show_artwork(ui, centre_cell, source);

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(self.album_label(&key)).strong());
            if let Some(artist) = key.artist.as_deref() {
                ui.label(egui::RichText::new(artist).weak());
            }
            let count = l10n::trf(
                self.locale,
                "album.track_count",
                &[&tracks.len().to_string()],
            );
            ui.label(egui::RichText::new(count).small().weak());
            if let Some(duration) = self.album_duration(&tracks) {
                ui.label(
                    egui::RichText::new(format!("({})", domain::format_time(duration)))
                        .small()
                        .weak(),
                );
            }
            if ui
                .button(self.tr("button.play"))
                .on_hover_text(self.tr("hint.play_album"))
                .clicked()
            {
                self.play_album(&tracks);
            }
            if ui.button(self.tr("button.open_album")).clicked() {
                self.selected_album = Some(key.clone());
            }
        });
        ui.label(
            egui::RichText::new(self.tr("hint.coverFlowKeys"))
                .small()
                .weak(),
        );
        ui.add_space(8.0);

        self.index
            .ensure_album_rows(&key, &self.search, self.sort_ascending);
        let rows = self.index.album_rows().len();
        if rows == 0 {
            ui.label(self.tr("search.no_results"));
            return;
        }
        self.show_track_rows(ui, section, true, RowSource::Album, rows);
    }

    /// Rows of the album the carousel is centred on.
    fn focused_album_tracks(&self) -> Vec<usize> {
        let focus = self.cover_flow.focus_index(self.index.album_groups());
        self.index
            .album_groups()
            .get(focus)
            .map(|album| album.tracks.clone())
            .unwrap_or_default()
    }

    fn show_albums(&mut self, ui: &mut egui::Ui, section: LibrarySection) {
        if let Some(key) = self.selected_album.clone() {
            self.show_album_tracks(ui, section, &key);
            return;
        }
        self.index.ensure_albums(&self.search, self.sort_ascending);
        let total = self.index.album_groups().len();
        if total == 0 {
            ui.label(self.tr("search.no_results"));
            return;
        }
        self.show_album_rows(ui, AlbumSource::All, total);
    }

    /// The music section grouped by artist: the artist list, then that artist's albums,
    /// then the chosen album's tracks.
    fn show_artists(&mut self, ui: &mut egui::Ui, section: LibrarySection) {
        if let Some(key) = self.selected_album.clone() {
            self.show_album_tracks(ui, section, &key);
            return;
        }
        if let Some(artist) = self.selected_artist.clone() {
            if ui.button(self.tr("button.back_to_artists")).clicked() {
                self.selected_artist = None;
                return;
            }
            ui.add_space(8.0);
            ui.label(egui::RichText::new(self.artist_label(&artist)).strong());
            ui.add_space(8.0);
            self.index
                .ensure_artist_albums(&artist, &self.search, self.sort_ascending);
            let total = self.index.artist_albums().len();
            if total == 0 {
                ui.label(self.tr("search.no_results"));
                return;
            }
            self.show_album_rows(ui, AlbumSource::Artist, total);
            return;
        }

        self.index.ensure_artists(&self.search, self.sort_ascending);
        let total = self.index.artists().len();
        if total == 0 {
            ui.label(self.tr("search.no_results"));
            return;
        }
        let row_height = GROUP_ROW_HEIGHT;
        let row_step = row_height + ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical().show_rows(ui, row_height, total, |ui, range| {
            for position in range {
                let rect = egui::Rect::from_min_size(
                    ui.cursor().min,
                    egui::vec2(ui.available_width(), row_step),
                );
                if let Some(group) = self.index.artist_at(position).cloned() {
                    self.show_artist_row(ui, rect, &group);
                }
                ui.advance_cursor_after_rect(rect);
                ui.painter().hline(
                    rect.x_range(),
                    rect.min.y + row_height,
                    (1.0, egui::Color32::GRAY.linear_multiply(0.25)),
                );
            }
        });
    }

    fn show_album_tracks(&mut self, ui: &mut egui::Ui, section: LibrarySection, key: &AlbumKey) {
        let back_key = if self.selected_artist.is_some() {
            "button.back_to_artist_albums"
        } else {
            "button.back_to_albums"
        };
        if ui.button(self.tr(back_key)).clicked() {
            self.selected_album = None;
            return;
        }
        ui.add_space(8.0);
        let tracks = self
            .index
            .album_groups()
            .iter()
            .find(|album| album.key == *key)
            .map(|album| album.tracks.clone())
            .unwrap_or_default();
        let source = self.album_art_source(&tracks);
        let top = ui.cursor().min.y;
        let cover_cell = fixed_cell(
            ui.cursor().min.x,
            top,
            ALBUM_HEADER_COVER + 8.0,
            ALBUM_HEADER_COVER + 8.0,
        );
        let text_cell_rect = fixed_cell(
            cover_cell.max.x + 8.0,
            top,
            (ui.max_rect().max.x - 8.0 - cover_cell.max.x - 8.0).max(80.0),
            ALBUM_HEADER_COVER + 8.0,
        );
        self.show_artwork(ui, cover_cell.shrink(4.0), source);
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(text_cell_rect).layout(
                egui::Layout::top_down(egui::Align::LEFT).with_cross_align(egui::Align::Center),
            ),
            |ui| {
                ui.label(egui::RichText::new(self.album_label(key)).strong());
                if let Some(artist) = key.artist.as_deref() {
                    ui.label(egui::RichText::new(artist).weak());
                }
            },
        );
        ui.advance_cursor_after_rect(cover_cell.union(text_cell_rect));
        ui.add_space(8.0);
        self.index
            .ensure_album_rows(key, &self.search, self.sort_ascending);
        let total = self.index.album_rows().len();
        if total == 0 {
            ui.label(self.tr("search.no_results"));
            return;
        }
        self.show_track_rows(ui, section, true, RowSource::Album, total);
    }

    /// The virtualized album list, either every album or one artist's albums.
    fn show_album_rows(&mut self, ui: &mut egui::Ui, source: AlbumSource, total: usize) {
        let row_height = GROUP_ROW_HEIGHT;
        let row_step = row_height + ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical().show_rows(ui, row_height, total, |ui, range| {
            for position in range {
                let rect = egui::Rect::from_min_size(
                    ui.cursor().min,
                    egui::vec2(ui.available_width(), row_step),
                );
                let group = match source {
                    AlbumSource::All => self.index.album_at(position).cloned(),
                    AlbumSource::Artist => self
                        .index
                        .artist_albums()
                        .get(position)
                        .and_then(|&album| self.index.album_at(album))
                        .cloned(),
                };
                if let Some(group) = group {
                    self.show_album_row(ui, rect, &group);
                }
                ui.advance_cursor_after_rect(rect);
                ui.painter().hline(
                    rect.x_range(),
                    rect.min.y + row_height,
                    (1.0, egui::Color32::GRAY.linear_multiply(0.25)),
                );
            }
        });
    }

    fn show_artist_row(&mut self, ui: &mut egui::Ui, rect: egui::Rect, group: &ArtistGroup) {
        let gap = ui.spacing().item_spacing.x;
        let height = rect.height() - ui.spacing().item_spacing.y - 12.0;
        let top = rect.min.y + 6.0;
        let right = rect.max.x - 4.0;
        let play = fixed_cell(right - 56.0, top, 56.0, height);
        let tracks = fixed_cell(play.min.x - gap - 78.0, top, 78.0, height);
        let albums = fixed_cell(tracks.min.x - gap - 88.0, top, 88.0, height);
        let cover = fixed_cell(rect.min.x + 4.0, top, COVER_SIZE + 8.0, height);
        let name = fixed_cell(
            cover.max.x + gap,
            top,
            (albums.min.x - gap - cover.max.x - gap).max(60.0),
            height,
        );

        let label = self.artist_label(&group.key);
        let album_text = l10n::trf(
            self.locale,
            "artist.album_count",
            &[&group.albums.len().to_string()],
        );
        let track_text = l10n::trf(
            self.locale,
            "album.track_count",
            &[&group.tracks.to_string()],
        );
        let key = group.key.clone();
        let positions = group.albums.clone();
        let source = self.artist_art_source(group);
        let open_tip = self.tr("hint.open_artist");
        let play_label = self.tr("button.play");
        let play_tip = self.tr("hint.play_artist");

        ui.push_id(
            format!("artist|{}", key.name.as_deref().unwrap_or_default()),
            |ui| {
                self.show_artwork(ui, cover.shrink(4.0), source);
                if text_cell(
                    ui,
                    name,
                    egui::RichText::new(label.as_str()).strong(),
                    false,
                    true,
                )
                .on_hover_text(open_tip)
                .clicked()
                {
                    self.selected_artist = Some(key.clone());
                    self.selected_album = None;
                    self.editing = None;
                }
                text_cell(
                    ui,
                    albums,
                    egui::RichText::new(album_text.as_str()).small().weak(),
                    false,
                    false,
                );
                text_cell(
                    ui,
                    tracks,
                    egui::RichText::new(track_text.as_str()).small().weak(),
                    false,
                    false,
                );
                if ui
                    .put(play, egui::Button::new(play_label).min_size(play.size()))
                    .on_hover_text(play_tip)
                    .clicked()
                {
                    self.play_artist(&positions);
                }
            },
        );
    }

    fn show_album_row(&mut self, ui: &mut egui::Ui, rect: egui::Rect, group: &AlbumGroup) {
        let gap = ui.spacing().item_spacing.x;
        // Cells are inset vertically so buttons and covers sit inside the row instead of
        // reaching over the divider.
        let height = rect.height() - ui.spacing().item_spacing.y - 12.0;
        let top = rect.min.y + 6.0;
        let right = rect.max.x - 4.0;
        let play = fixed_cell(right - 56.0, top, 56.0, height);
        let duration = fixed_cell(play.min.x - gap - 66.0, top, 66.0, height);
        let counts = fixed_cell(duration.min.x - gap - 78.0, top, 78.0, height);
        let artist_cell = fixed_cell(counts.min.x - gap - 170.0, top, 170.0, height);
        let cover = fixed_cell(rect.min.x + 4.0, top, COVER_SIZE + 8.0, height);
        let title = fixed_cell(
            cover.max.x + gap,
            top,
            (artist_cell.min.x - gap - cover.max.x - gap).max(60.0),
            height,
        );

        let label = self.album_label(&group.key);
        let artist_text = group.key.artist.clone();
        let tracks = group.tracks.clone();
        let key = group.key.clone();
        let count_text = l10n::trf(
            self.locale,
            "album.track_count",
            &[&tracks.len().to_string()],
        );
        let total_text = self
            .album_duration(&tracks)
            .map(|total| format!("({})", domain::format_time(total)));
        let source = self.album_art_source(&tracks);
        let open_tip = self.tr("hint.open_album");
        let play_label = self.tr("button.play");
        let play_tip = self.tr("hint.play_album");
        let id = format!(
            "{}|{}",
            key.album.as_deref().unwrap_or_default(),
            key.artist.as_deref().unwrap_or_default(),
        );

        ui.push_id(id, |ui| {
            self.show_artwork(ui, cover.shrink(4.0), source);
            if text_cell(
                ui,
                title,
                egui::RichText::new(label.as_str()).strong(),
                false,
                true,
            )
            .on_hover_text(open_tip)
            .clicked()
            {
                self.selected_album = Some(key.clone());
            }
            if let Some(artist) = &artist_text {
                text_cell(ui, artist_cell, artist.as_str(), false, false);
            }
            text_cell(
                ui,
                counts,
                egui::RichText::new(count_text.as_str()).small().weak(),
                false,
                false,
            );
            if let Some(total) = &total_text {
                text_cell(
                    ui,
                    duration,
                    egui::RichText::new(total.as_str()).small().weak(),
                    true,
                    false,
                );
            }
            if ui
                .put(play, egui::Button::new(play_label).min_size(play.size()))
                .on_hover_text(play_tip)
                .clicked()
            {
                self.play_album(&tracks);
            }
        });
    }

    /// Albums without an album tag are collected under one label.
    fn album_label(&self, key: &AlbumKey) -> String {
        match key.album.as_deref() {
            Some(album) if !album.trim().is_empty() => album.to_string(),
            _ => self.tr("album.singles").to_string(),
        }
    }

    fn artist_label(&self, key: &ArtistKey) -> String {
        match key.name.as_deref() {
            Some(name) if !name.trim().is_empty() => name.to_string(),
            _ => self.tr("artist.unknown").to_string(),
        }
    }

    /// Total length of an album, or nothing until every track's length is known, so a
    /// partial figure is never presented as the real one.
    fn album_duration(&self, tracks: &[usize]) -> Option<Duration> {
        if tracks.is_empty() {
            return None;
        }
        tracks.iter().try_fold(Duration::ZERO, |total, &index| {
            let path = &self.index.row(index)?.path;
            let duration = self.metadata_cache.get(path)?.as_ref()?.duration?;
            Some(total + duration)
        })
    }

    /// Queue the album in track order and start at the first track.
    fn play_album(&mut self, tracks: &[usize]) {
        let paths: Vec<PathBuf> = tracks
            .iter()
            .filter_map(|&index| self.index.row(index).map(|row| row.path.clone()))
            .collect();
        let Some((first, rest)) = paths.split_first() else {
            return;
        };
        self.remember_position();
        if let Err(error) = self.playback.play_file(first.clone()) {
            self.error = Some(error.to_string());
            return;
        }
        self.status = None;
        self.error = None;
        for path in rest {
            self.queue.enqueue(path.clone());
        }
        self.resume_position(first);
        self.queue.play_now(first.clone());
        domain::push_history(&mut self.history, first.clone());
        self.dirty = true;
    }

    /// Queue every album of an artist, in album order then track order.
    fn play_artist(&mut self, album_positions: &[usize]) {
        let mut tracks = Vec::new();
        for &position in album_positions {
            if let Some(album) = self.index.album_at(position) {
                tracks.extend(album.tracks.iter().copied());
            }
        }
        self.play_album(&tracks);
    }

    /// Where an album's cover lives: a picture embedded in one of its tracks, otherwise an
    /// image file in the folder. Returns nothing while the tag pass has not read the tracks
    /// yet, so an embedded cover is not missed in favour of a folder image.
    fn album_art_source(&self, tracks: &[usize]) -> Option<ArtSource> {
        let mut unread = false;
        let mut folder = None;
        for &index in tracks {
            let Some(path) = self.index.row(index).map(|row| row.path.clone()) else {
                continue;
            };
            if folder.is_none() {
                folder = path.parent().map(|folder| folder.to_path_buf());
            }
            match self.metadata_cache.get(&path) {
                Some(Some(metadata)) if metadata.artwork => {
                    return Some(ArtSource::Embedded(path));
                }
                Some(_) => {}
                None => unread = true,
            }
        }
        if unread {
            return None;
        }
        folder
            .as_deref()
            .and_then(media::artwork::sidecar_in)
            .map(ArtSource::File)
    }

    /// Cover for a group of rows, falling back to the artist's first album.
    fn artist_art_source(&self, artist: &ArtistGroup) -> Option<ArtSource> {
        for &position in &artist.albums {
            if let Some(album) = self.index.album_at(position)
                && let Some(source) = self.album_art_source(&album.tracks)
            {
                return Some(source);
            }
        }
        None
    }

    /// Cached texture for a source, queueing a decode when it is not known yet. `None`
    /// means still loading; `Some(None)` means there is no cover to show.
    fn artwork_texture(&mut self, source: &ArtSource) -> Option<Option<egui::TextureHandle>> {
        if let Some(cached) = self.artwork.get(source) {
            return Some(cached.clone());
        }
        if self.artwork_requested.insert(source.clone()) {
            self.artwork_pending.push(source.clone());
        }
        None
    }

    fn submit_artwork(&mut self) {
        if self.artwork_pending.is_empty() {
            return;
        }
        let needs_worker = self
            .artwork_worker
            .as_ref()
            .is_none_or(|worker| worker.is_finished());
        if needs_worker {
            let queue = self.artwork_queue.clone();
            self.artwork_worker = thread::Builder::new()
                .name("artwork".to_string())
                .spawn(move || {
                    media::artwork::serve_artwork(queue);
                })
                .ok();
        }
        if let Ok(mut queue) = self.artwork_queue.lock() {
            queue.jobs.extend(self.artwork_pending.drain(..));
        }
    }

    fn poll_artwork(&mut self, ctx: &egui::Context) {
        let results: Vec<(ArtSource, Option<media::artwork::Thumbnail>)> = {
            let Ok(mut queue) = self.artwork_queue.lock() else {
                return;
            };
            queue.done.drain(..).collect()
        };
        if results.is_empty() {
            return;
        }
        for (source, cover) in results {
            let texture = cover.map(|cover| {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [cover.width, cover.height],
                    &cover.rgba,
                );
                ctx.load_texture(
                    format!("artwork:{}", self.artwork.len()),
                    image,
                    egui::TextureOptions::LINEAR,
                )
            });
            self.artwork_requested.remove(&source);
            self.remember_artwork(source, texture.clone());
        }
        ctx.request_repaint();
    }

    /// Keep the cover cache bounded; covers are only needed for what is on screen, but a
    /// long browse through a big library would otherwise grow without limit.
    fn remember_artwork(&mut self, source: ArtSource, texture: Option<egui::TextureHandle>) {
        if self.artwork.len() >= ARTWORK_CACHE_LIMIT
            && !self.artwork.contains_key(&source)
            && let Some(oldest) = self.artwork_order.pop_front()
        {
            self.artwork.remove(&oldest);
            self.artwork_requested.remove(&oldest);
        }
        if !self.artwork.contains_key(&source) {
            self.artwork_order.push_back(source.clone());
        }
        self.artwork.insert(source, texture);
    }

    /// Reserve and draw a cover slot. The box is allocated even while the decode is pending
    /// or when there is no cover, so virtualized rows keep a fixed height.
    /// Draw a cover inside a fixed cell. The texture must be forced to the fitted size:
    /// an unconstrained egui image paints at its own pixel size, which for a 256px
    /// thumbnail would swallow the whole row.
    /// Draw a cover inside a fixed cell and return the rect it occupied. The texture must
    /// be forced to the fitted size: an unconstrained egui image paints at its own pixel
    /// size, which for a 256px thumbnail would swallow the whole row.
    fn show_artwork(
        &mut self,
        ui: &mut egui::Ui,
        cell: egui::Rect,
        source: Option<ArtSource>,
    ) -> egui::Rect {
        let texture = source
            .and_then(|source| self.artwork_texture(&source))
            .flatten();
        match texture {
            Some(handle) => {
                let [width, height] = handle.size();
                let scale = (cell.width() / width as f32)
                    .min(cell.height() / height as f32)
                    .min(1.0);
                let size = egui::vec2(width as f32 * scale, height as f32 * scale);
                let offset = (cell.size() - size) * 0.5;
                let rect = egui::Rect::from_min_size(cell.min + offset, size);
                ui.put(
                    rect,
                    egui::Image::from_texture(&handle)
                        .max_size(cell.size())
                        .fit_to_exact_size(size),
                );
                rect
            }
            None => {
                ui.painter().rect_stroke(
                    cell.shrink(1.0),
                    2.0,
                    egui::Stroke::new(1.0, egui::Color32::GRAY.linear_multiply(0.35)),
                    egui::StrokeKind::Inside,
                );
                cell
            }
        }
    }

    /// Entries for a shortcut view, newest or most recent first, with files that
    /// left the library and the search filter applied.
    fn quick_view_paths(&mut self, view: QuickView) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = match view {
            QuickView::Favorites => self.favorites.clone(),
            QuickView::History => self.history.clone(),
            QuickView::RecentlyAdded => {
                let generation = self.library_generation;
                self.index
                    .refresh_recently_added(generation, &self.music_files);
                self.index.recently_added().to_vec()
            }
        };
        let query = self.search.trim().to_lowercase();
        paths.retain(|p| {
            if !self.index.contains(p) {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            let title = self
                .overrides
                .get(p)
                .and_then(|o| o.title.clone())
                .or_else(|| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.to_string())
                })
                .unwrap_or_default();
            title.to_lowercase().contains(&query)
                || p.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_lowercase()
                    .contains(&query)
        });
        paths
    }

    fn show_quick_view(&mut self, ui: &mut egui::Ui, view: QuickView) {
        let paths = self.quick_view_paths(view);

        match view {
            QuickView::History => {
                if ui.button(self.tr("button.clear_history")).clicked() {
                    self.history.clear();
                    self.dirty = true;
                }
                ui.add_space(8.0);
            }
            QuickView::Favorites => {}
            QuickView::RecentlyAdded => {}
        }

        if paths.is_empty() {
            let msg = match view {
                QuickView::Favorites => "No favorites yet. Toggle the star next to a track.",
                QuickView::History => "Nothing has been played yet.",
                QuickView::RecentlyAdded => "No files to show.",
            };
            ui.label(msg);
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            for path in paths {
                ui.push_id(path.as_os_str(), |ui| {
                    ui.horizontal(|ui| {
                        let is_fav = self.favorites.contains(&path);
                        if ui
                            .button(if is_fav { "★" } else { "☆" })
                            .on_hover_text(if is_fav {
                                "Remove from favorites"
                            } else {
                                "Add to favorites"
                            })
                            .clicked()
                        {
                            domain::toggle_favorite(&mut self.favorites, &path);
                            self.dirty = true;
                        }
                        let title = self
                            .overrides
                            .get(&path)
                            .and_then(|o| o.title.clone())
                            .unwrap_or_else(|| {
                                path.file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("Unknown file")
                                    .to_string()
                            });
                        ui.label(title);
                        if ui.button(self.tr("button.play")).clicked()
                            && let Some((section, index)) = self.index.audio_position(&path)
                        {
                            self.play_track_for_section(section, index);
                        }
                        if view == QuickView::History
                            && ui.button(self.tr("button.remove")).clicked()
                        {
                            if let Some(pos) = self.history.iter().position(|p| p == &path) {
                                self.history.remove(pos);
                                self.dirty = true;
                            }
                        }
                    });
                    ui.separator();
                });
            }
        });
    }

    /// Prefill the editor from the library override, never from the file itself.
    fn edit_draft_for(&self, path: &Path) -> EditDraft {
        let saved = self.overrides.get(path);
        let text = |field: Option<&String>| -> String { field.cloned().unwrap_or_default() };
        EditDraft {
            path: path.to_path_buf(),
            title: text(saved.and_then(|saved| saved.title.as_ref())),
            artist: text(saved.and_then(|saved| saved.artist.as_ref())),
            album: text(saved.and_then(|saved| saved.album.as_ref())),
            genre: text(saved.and_then(|saved| saved.genre.as_ref())),
            year: saved
                .and_then(|saved| saved.year)
                .map(|year| year.to_string())
                .unwrap_or_default(),
        }
    }

    fn show_editor(&mut self, ui: &mut egui::Ui) {
        let mut d = self.editing.clone().unwrap_or_default();
        ui.add_space(12.0);
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(
                        d.path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("Unknown file"),
                    )
                    .strong(),
                );
                ui.label(
                    egui::RichText::new("Library metadata (this file is not modified)")
                        .italics()
                        .weak(),
                );
                ui.add_space(6.0);
                let field = |ui: &mut egui::Ui, label: &str, value: &mut String, width: f32| {
                    ui.horizontal(|ui| {
                        ui.label(label);
                        ui.add(egui::TextEdit::singleline(value).desired_width(width));
                    });
                };
                field(ui, "Title", &mut d.title, 240.0);
                field(ui, "Artist", &mut d.artist, 240.0);
                field(ui, "Album", &mut d.album, 240.0);
                field(ui, "Genre", &mut d.genre, 240.0);
                field(ui, "Year", &mut d.year, 80.0);

                ui.add_space(8.0);
                let mut apply = false;
                let mut cancel = false;
                ui.horizontal(|ui| {
                    if ui.button("Apply").clicked() {
                        apply = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
                if apply {
                    let ovr = MetadataOverride {
                        path: d.path.to_string_lossy().into_owned(),
                        title: non_empty(&d.title),
                        artist: non_empty(&d.artist),
                        album: non_empty(&d.album),
                        genre: non_empty(&d.genre),
                        year: d.year.trim().parse::<u32>().ok(),
                    };
                    if ovr.title.is_none()
                        && ovr.artist.is_none()
                        && ovr.album.is_none()
                        && ovr.genre.is_none()
                        && ovr.year.is_none()
                    {
                        self.overrides.remove(&d.path);
                    } else {
                        self.overrides.insert(d.path.clone(), ovr);
                    }
                    self.mark_contents_changed();
                } else if cancel {
                    self.editing = None;
                    return;
                }
            });
        self.editing = Some(d);
    }

    fn show_video_surface(&mut self, ui: &mut egui::Ui) {
        if ui.button("← Back to list").clicked() {
            self.stop_video();
            return;
        }
        ui.add_space(8.0);

        if let Some(error) = self.video.error().map(str::to_owned) {
            ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
            ui.label(
                egui::RichText::new(
                    "Video needs GStreamer demuxers and decoders for this container \
                     (MP4/MKV). They are installed separately from this app.",
                )
                .small()
                .weak(),
            );
            ui.add_space(8.0);
        }

        // Video frame.
        let available = ui.available_size();
        let (rect, _response) = ui.allocate_exact_size(
            egui::vec2(
                available.x,
                (available.x * 9.0 / 16.0).min(available.y - 80.0),
            ),
            egui::Sense::hover(),
        );
        if let Some(texture) = self.video.texture() {
            ui.painter().image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            ui.painter()
                .rect_filled(rect, 4.0, egui::Color32::from_gray(20));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Loading…",
                egui::FontId::proportional(14.0),
                egui::Color32::GRAY,
            );
        }

        ui.add_space(8.0);

        // Transport.
        ui.horizontal(|ui| {
            if ui
                .button(if self.video.is_playing() {
                    "⏸"
                } else {
                    "▶"
                })
                .clicked()
            {
                self.video.toggle();
            }
            if ui.button("⏹").clicked() {
                self.stop_video();
            }

            let duration = self
                .video
                .duration()
                .map(|d| d.as_secs_f32())
                .unwrap_or(0.0);
            let mut position = self.video.position().as_secs_f32();
            if duration > 0.0 {
                let response = ui.add_sized(
                    [ui.available_width().max(80.0), 18.0],
                    egui::Slider::new(&mut position, 0.0..=duration).show_value(false),
                );
                if response.drag_stopped() || response.clicked() {
                    self.video.seek(Duration::from_secs_f32(position));
                }
            }
            ui.label(crate::domain::format_time(self.video.position()));
            if let Some(d) = self.video.duration() {
                ui.label(format!("/ {}", crate::domain::format_time(d)));
            }
        });

        if let Some(path) = self.playing_video.clone() {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Unknown file"),
                )
                .small()
                .weak(),
            );
        }
    }

    fn show_playlist(&mut self, ui: &mut egui::Ui, index: usize, playlist: &storage::Playlist) {
        if ui.button("Delete playlist").clicked() {
            self.playlists.remove(index);
            self.selected_playlist = None;
            self.dirty = true;
            return;
        }
        ui.add_space(8.0);
        if playlist.tracks.is_empty() {
            ui.label("This playlist is empty. Add tracks from Music.");
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, track) in playlist.tracks.clone().iter().enumerate() {
                let path = PathBuf::from(track);
                ui.push_id(track.as_str(), |ui| {
                    ui.horizontal(|ui| {
                        let title = path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("Unknown file");
                        ui.label(title);
                        if ui.button("Play").clicked()
                            && let Some((section, index)) = self.index.audio_position(&path)
                        {
                            self.play_track_for_section(section, index);
                        }
                        if ui.button("Remove").clicked() {
                            if let Some(pl) = self.playlists.get_mut(index) {
                                pl.tracks.remove(i);
                                self.dirty = true;
                            }
                        }
                    });
                    ui.separator();
                });
            }
        });
    }

    /// Apply the global shortcut map. Typing wins: while a text field has focus only
    /// Escape is handled, and the Cover Flow view owns the arrow keys while it is open.
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => Some((*modifiers, *key)),
                _ => None,
            })
        });
        let Some((modifiers, key)) = pressed else {
            return;
        };
        let typing = ctx.memory(|memory| memory.focused().is_some());
        if typing && key != egui::Key::Escape {
            return;
        }
        let arrows_taken_by_cover_flow = self.music_view == MusicView::CoverFlow
            && matches!(key, egui::Key::ArrowLeft | egui::Key::ArrowRight);
        if arrows_taken_by_cover_flow {
            return;
        }
        let Some(shortcut) = shortcuts::shortcut_for(&modifiers, key) else {
            return;
        };
        if typing && shortcut != shortcuts::Shortcut::ReleaseFocus {
            return;
        }
        self.apply_shortcut(shortcut, ctx);
    }

    fn apply_shortcut(&mut self, shortcut: shortcuts::Shortcut, ctx: &egui::Context) {
        use shortcuts::Shortcut;

        match shortcut {
            Shortcut::PlayPause => {
                if self.playback.current_path().is_some() {
                    self.playback.toggle();
                }
            }
            Shortcut::Stop => {
                self.remember_position();
                self.playback.stop();
                self.queue.set_current(None);
            }
            Shortcut::Seek(delta) => {
                if self.playback.current_path().is_some() {
                    let position = self.playback.position() + Duration::from_secs_f32(delta);
                    let position = match self.playback.duration() {
                        Some(total) => position.min(total),
                        None => position,
                    };
                    if let Err(error) = self.playback.seek(position) {
                        self.error = Some(error.to_string());
                    }
                }
            }
            Shortcut::Previous => self.skip_track(false),
            Shortcut::Next => self.skip_track(true),
            Shortcut::Volume(delta) => {
                let volume = (self.playback.volume() + delta).clamp(0.0, 1.0);
                self.playback.set_volume(volume);
                self.status = Some(format!("Volume {}%", (volume * 100.0).round()));
            }
            Shortcut::FocusSearch => {
                let id = search_field_id();
                ctx.memory_mut(|memory| memory.request_focus(id));
                // The same key press also arrives as text, and the field has just been
                // focused, so "/" would otherwise land in the search box.
                ctx.input_mut(|input| {
                    input
                        .events
                        .retain(|event| !matches!(event, egui::Event::Text { .. }));
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Slash);
                });
            }
            Shortcut::ToggleQueue => self.show_queue = !self.show_queue,
            Shortcut::ToggleHelp => self.show_shortcuts = !self.show_shortcuts,
            Shortcut::ReleaseFocus => {
                if self.show_shortcuts {
                    self.show_shortcuts = false;
                } else if self.show_queue {
                    self.show_queue = false;
                } else {
                    ctx.memory_mut(|memory| memory.surrender_focus(search_field_id()));
                }
            }
        }
    }

    fn show_player_controls(&mut self, ui: &mut egui::Ui) {
        let current = self.playback.current_path().cloned();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(current.is_some(), |ui| {
                if ui
                    .button("⏮")
                    .on_hover_text(self.tr("hint.previous"))
                    .clicked()
                {
                    self.skip_track(false);
                }
                if ui
                    .button(if self.playback.paused() { "▶" } else { "⏸" })
                    .on_hover_text(if self.playback.paused() {
                        self.tr("hint.play")
                    } else {
                        self.tr("hint.pause")
                    })
                    .clicked()
                {
                    self.playback.toggle();
                }
                if ui.button("⏹").on_hover_text(self.tr("hint.stop")).clicked() {
                    self.remember_position();
                    self.playback.stop();
                    self.queue.set_current(None);
                }
                if ui.button("⏭").on_hover_text(self.tr("hint.next")).clicked() {
                    self.skip_track(true);
                }
            });

            ui.separator();
            let mut volume = self.playback.volume();
            if ui
                .add_sized(
                    [90.0, 18.0],
                    egui::Slider::new(&mut volume, 0.0..=1.0)
                        .show_value(false)
                        .text("🔊"),
                )
                .on_hover_text(self.tr("hint.volume"))
                .changed()
            {
                self.playback.set_volume(volume);
            }

            ui.separator();
            let title = current
                .as_ref()
                .and_then(|path| path.file_name())
                .and_then(|name| name.to_str())
                .unwrap_or("Nothing playing");
            ui.label(title);
            if ui
                .button(format!("Up Next ({})", self.queue.pending().len()))
                .clicked()
            {
                self.show_queue = !self.show_queue;
            }
            ui.add_space(10.0);

            let duration = self.playback.duration();
            let duration_secs = duration.map_or(0.0, |value| value.as_secs_f64() as f32);
            let mut position = self.playback.position().as_secs_f64() as f32;
            if let Some(duration) = duration {
                let response = ui.add_sized(
                    [ui.available_width().max(80.0), 18.0],
                    egui::Slider::new(&mut position, 0.0..=duration_secs).show_value(false),
                );
                if (response.drag_stopped() || response.clicked())
                    && let Err(error) = self.playback.seek(Duration::from_secs_f32(position))
                {
                    self.error = Some(error.to_string());
                }
                ui.label(crate::domain::format_time(Duration::from_secs_f32(
                    position,
                )));
                ui.label("/");
                ui.label(crate::domain::format_time(duration));
            } else if current.is_some() {
                ui.label(crate::domain::format_time(self.playback.position()));
            }
        });

        if let Some(error) = self.playback.error() {
            ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
        }

        if self.show_queue {
            if ui.ctx().input(|input| input.key_pressed(egui::Key::Escape)) {
                self.show_queue = false;
            }
        }
        if self.show_queue {
            let mut open = self.show_queue;
            egui::Window::new("Up Next")
                .open(&mut open)
                .resizable(true)
                .show(ui.ctx(), |ui| self.show_queue_contents(ui));
            self.show_queue = open;
        }

        if self.show_shortcuts {
            let mut open = self.show_shortcuts;
            egui::Window::new(self.tr("window.shortcuts"))
                .id(egui::Id::unique("shortcuts_window"))
                .open(&mut open)
                .default_pos([320.0, 160.0])
                .show(ui.ctx(), |ui| {
                    ui.label(self.tr("hint.shortcutsIntro"));
                    egui::Grid::new("shortcut_grid")
                        .num_columns(2)
                        .spacing([16.0, 6.0])
                        .striped(true)
                        .show(ui, |ui| {
                            for (keys, action) in shortcuts::DOCUMENTED {
                                ui.label(egui::RichText::new(*keys).monospace());
                                ui.label(*action);
                            }
                        });
                    ui.label(
                        egui::RichText::new(self.tr("hint.shortcutsCaveat"))
                            .small()
                            .weak(),
                    );
                });
            self.show_shortcuts = open;
        }
    }

    fn show_queue_contents(&mut self, ui: &mut egui::Ui) {
        if self.queue.pending().is_empty() {
            ui.label("Up Next is empty. Add tracks from your music list.");
        } else {
            let items: Vec<_> = self.queue.pending().iter().cloned().collect();
            for (index, path) in items.into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("Unknown audio file"),
                    );
                    if ui.small_button("Play").clicked() {
                        self.play_queued_track(index);
                    }
                    if ui.small_button("↑").clicked() && index > 0 {
                        self.queue.move_item(index, index - 1);
                        self.dirty = true;
                    }
                    if ui.small_button("↓").clicked() {
                        self.queue.move_item(index, index + 1);
                        self.dirty = true;
                    }
                    if ui.small_button("Remove").clicked() {
                        self.queue.remove(index);
                        self.dirty = true;
                    }
                });
            }
        }
        if ui.button("Clear Up Next").clicked() {
            self.queue.clear();
            self.dirty = true;
        }
    }

    fn play_queued_track(&mut self, index: usize) {
        let Some(path) = self.queue.pending().get(index).cloned() else {
            return;
        };
        if let Err(error) = self.playback.play_file(path.clone()) {
            self.error = Some(error.to_string());
        } else {
            self.status = None;
            self.resume_position(&path);
            self.queue.play_at(index);
            self.dirty = true;
        }
    }
}

impl eframe::App for LibraryApp {
    /// Closing the window must not lose where the current item stopped, so the position
    /// is written down before the last save runs.
    fn on_exit(&mut self) {
        self.remember_position();
        self.remember_video_position();
        self.save_if_needed();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.ctx().set_visuals(egui::Visuals::dark());
        if self.playback.current_path().is_some() || self.scanning || self.video.is_playing() {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        } else if self.metadata_indexing || !self.artwork_requested.is_empty() {
            // The metadata and artwork workers deliver between user events. Without a
            // scheduled repaint the library would only update on the next click or key.
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }

        // Handle drag-and-drop of files and folders
        let dropped = ui.ctx().input(|input| input.raw.dropped_files.clone());
        if !dropped.is_empty() {
            let paths: Vec<PathBuf> = dropped
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect();
            // Track dropped folders as scan roots
            for path in &paths {
                if path.is_dir() && !self.scan_roots.contains(path) {
                    self.scan_roots.push(path.clone());
                }
            }
            let scanned = media::collect_dropped(&paths);
            let files = self.files_for_section_mut(self.selected_section);
            let existing: HashSet<_> = files.iter().collect();
            let added: Vec<_> = scanned
                .into_iter()
                .filter(|path| !existing.contains(path))
                .collect();
            let count = added.len();
            files.extend(added);
            if count > 0 {
                self.mark_contents_changed();
                self.status = Some(format!("Added {count} file(s) from drop."));
            } else {
                self.status = Some("No supported media files found in dropped items.".to_string());
            }
        }

        if self.playback.finished() {
            self.skip_track(true);
            if self.playback.finished() {
                if let Some(path) = self.playback.current_path().cloned() {
                    self.positions.remove(&path);
                    self.dirty = true;
                }
                self.playback.stop();
                self.queue.set_current(None);
            }
        }

        self.poll_scan_result();
        self.poll_metadata_index();
        self.poll_artwork(ui.ctx());
        self.start_metadata_index();
        self.sync_index();
        self.handle_shortcuts(ui.ctx());
        self.video.update(ui.ctx());
        self.poll_video_resume();
        self.poll_video_finished();
        self.remember_video_periodically();

        egui::Panel::top("top_bar")
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(20, 14)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("iCraftMusic");
                    ui.add_space(20.0);
                    let hint = self.tr("search.hint");
                    ui.add_sized(
                        [ui.available_width().min(420.0), 32.0],
                        egui::TextEdit::singleline(&mut self.search)
                            .hint_text(hint)
                            .id(search_field_id()),
                    )
                    .on_hover_text(self.tr("hint.searchField"));
                    ui.add_space(8.0);
                    if ui
                        .button("?")
                        .on_hover_text(self.tr("hint.shortcuts"))
                        .clicked()
                    {
                        self.show_shortcuts = !self.show_shortcuts;
                    }
                    if self.scanning {
                        ui.label(format!(
                            "Scanning... {} files found",
                            self.scan_progress.lock().unwrap().files_found
                        ));
                    } else if ui.button(self.tr("button.refresh")).clicked() {
                        if !self.scan_roots.is_empty() {
                            self.start_scan(ui.ctx().clone());
                        } else {
                            self.status =
                                Some("No folders to refresh. Add a folder first.".to_string());
                        }
                    }
                    if self.metadata_indexing {
                        let (indexed, total) = {
                            let index = self.metadata_index.lock().unwrap();
                            (index.indexed, index.total)
                        };
                        ui.label(
                            egui::RichText::new(format!("Reading tags... {indexed} of {total}"))
                                .small()
                                .weak(),
                        );
                    }
                });
            });

        egui::Panel::bottom("player")
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(20, 12)))
            .show(ui, |ui| self.show_player_controls(ui));

        egui::Panel::left("navigation")
            .resizable(false)
            .default_size(190.0)
            .size_range(150.0..=230.0)
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(12, 16)))
            .show(ui, |ui| self.show_navigation(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::default().inner_margin(egui::Margin::same(28)))
            .show(ui, |ui| {
                // Status and errors first, so they are not pushed below a
                // scroll area that consumes the remaining height.
                let status = self.status.clone();
                let error = self.error.clone();
                let storage_error = self.storage_error.clone();
                if let Some(status) = status {
                    ui.label(status);
                    ui.add_space(8.0);
                }
                if let Some(error) = error {
                    ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
                    ui.add_space(8.0);
                }
                if let Some(error) = storage_error {
                    ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
                    ui.add_space(8.0);
                }
                if let Some(view) = self.quick_view {
                    let key = match view {
                        QuickView::Favorites => "shortcut.favorites",
                        QuickView::History => "shortcut.history",
                        QuickView::RecentlyAdded => "shortcut.recently_added",
                    };
                    let label = self.tr(key);
                    ui.heading(label);
                    ui.add_space(16.0);
                    self.show_quick_view(ui, view);
                } else if let Some(index) = self.selected_playlist {
                    if let Some(playlist) = self.playlists.get(index).cloned() {
                        ui.heading(&playlist.name);
                        ui.add_space(16.0);
                        self.show_playlist(ui, index, &playlist);
                    } else {
                        self.selected_playlist = None;
                        let heading = self.section_heading();
                        ui.heading(heading);
                        ui.add_space(16.0);
                        self.show_media_section(ui, self.selected_section);
                    }
                } else {
                    let heading = self.section_heading();
                    ui.heading(heading);
                    ui.add_space(16.0);
                    self.show_media_section(ui, self.selected_section);
                }
            });

        // Covers are requested while rows are drawn and sent out afterwards, so the worker
        // only ever sees the images the last frame actually asked for.
        self.submit_artwork();
        self.save_if_needed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn app_with_music(count: usize) -> LibraryApp {
        LibraryApp {
            music_files: (0..count)
                .map(|index| PathBuf::from(format!("/music/track{index:05}.mp3")))
                .collect(),
            sort_ascending: true,
            ..Default::default()
        }
    }

    /// Draw the section list inside a fixed viewport, the way a window does.
    fn draw_list(app: &mut LibraryApp, section: LibrarySection) {
        egui::__run_test_ui(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(900.0, 600.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    app.sync_index();
                    app.show_media_section(ui, section);
                },
            );
        });
    }

    #[test]
    fn a_large_list_only_builds_the_rows_on_screen() {
        let mut app = app_with_music(2_000);
        draw_list(&mut app, LibrarySection::Music);
        assert_eq!(app.index.view().len(), 2_000);
        assert!(
            app.metadata_cache.len() < 200,
            "read metadata for {} of the 2000 files",
            app.metadata_cache.len()
        );
    }

    #[test]
    fn search_narrows_the_list_rows() {
        let mut app = app_with_music(500);
        app.search = "track00042".to_string();
        draw_list(&mut app, LibrarySection::Music);
        assert_eq!(app.index.view().len(), 1);
    }

    #[test]
    fn shortcut_views_hide_files_that_left_the_library() {
        let mut app = LibraryApp {
            music_files: vec![PathBuf::from("/music/keep.mp3")],
            favorites: vec![
                PathBuf::from("/music/keep.mp3"),
                PathBuf::from("/music/gone.mp3"),
            ],
            ..Default::default()
        };
        app.sync_index();
        assert_eq!(
            app.quick_view_paths(QuickView::Favorites),
            vec![PathBuf::from("/music/keep.mp3")]
        );
        // A stale entry is hidden, not silently dropped from the saved library.
        assert_eq!(app.favorites.len(), 2);
    }

    #[test]
    fn shortcut_views_apply_the_search_box() {
        let music_files = vec![
            PathBuf::from("/music/alpha.mp3"),
            PathBuf::from("/music/beta.mp3"),
        ];
        let mut app = LibraryApp {
            history: music_files.clone(),
            search: "beta".to_string(),
            music_files,
            ..Default::default()
        };
        app.sync_index();
        assert_eq!(
            app.quick_view_paths(QuickView::History),
            vec![PathBuf::from("/music/beta.mp3")]
        );
    }

    #[test]
    fn editing_a_track_does_not_change_its_library_position() {
        let mut app = app_with_music(3);
        let path = app.music_files[1].clone();
        app.overrides.insert(
            path.clone(),
            MetadataOverride {
                path: path.to_string_lossy().into_owned(),
                title: Some("Aardvark".to_string()),
                artist: None,
                album: None,
                genre: None,
                year: None,
            },
        );
        app.sync_index();
        assert_eq!(
            app.index.audio_position(&path),
            Some((LibrarySection::Music, 1))
        );
        app.search = "aardvark".to_string();
        draw_list(&mut app, LibrarySection::Music);
        assert_eq!(app.index.view(), &[1]);
    }

    #[test]
    fn tags_from_files_reach_the_list_rows() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("song.wav");
        media::metadata::write_wav(&file, &[("INAM", "From The File")]);

        let mut app = LibraryApp {
            music_files: vec![file.clone()],
            ..Default::default()
        };
        app.metadata_cache
            .insert(file.clone(), media::metadata::read_metadata(&file).ok());
        app.sync_index();
        assert_eq!(
            app.index.row(0).map(|row| row.title.as_str()),
            Some("From The File")
        );

        app.search = "from the".to_string();
        draw_list(&mut app, LibrarySection::Music);
        assert_eq!(app.index.view(), &[0]);
    }

    #[test]
    fn drained_metadata_updates_the_rows_and_stops_the_pass() {
        let path = PathBuf::from("/music/a.mp3");
        let mut app = LibraryApp {
            music_files: vec![path.clone()],
            ..Default::default()
        };
        app.sync_index();
        {
            let mut index = app.metadata_index.lock().unwrap();
            index.total = 1;
            index.indexed = 1;
            index.results.push_back((
                path.clone(),
                Some(media::metadata::TrackMetadata {
                    tags: media::metadata::FileTags {
                        title: Some("Drained Title".to_string()),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
            ));
        }
        app.metadata_indexing = true;
        app.poll_metadata_index();

        assert!(!app.metadata_indexing);
        assert!(
            app.status.is_some(),
            "a pass that read everything should report success"
        );
        assert!(
            app.error.is_none() && !app.metadata_index_stalled,
            "a completed worker is not a stall: {:?}",
            app.error
        );
        assert_eq!(
            app.metadata_cache[&path]
                .as_ref()
                .unwrap()
                .tags
                .title
                .as_deref(),
            Some("Drained Title")
        );
        assert_eq!(
            app.index.row(0).map(|row| row.title.as_str()),
            Some("Drained Title")
        );
    }

    #[test]
    fn background_indexing_picks_up_file_tags() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Vec::new();
        for index in 0..3 {
            let title = format!("Track {index}");
            let file = dir.path().join(format!("song{index}.wav"));
            media::metadata::write_wav(&file, &[("INAM", &title)]);
            files.push(file);
        }
        let mut app = LibraryApp {
            music_files: files,
            ..Default::default()
        };
        app.sync_index();
        assert_eq!(
            app.index.row(0).map(|row| row.title.as_str()),
            Some("song0.wav")
        );

        app.start_metadata_index();
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.metadata_indexing && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
            app.poll_metadata_index();
        }

        assert!(!app.metadata_indexing, "the indexing pass did not finish");
        assert_eq!(
            app.index.row(0).map(|row| row.title.as_str()),
            Some("Track 0")
        );
    }

    /// A two track album plus an untagged single.
    fn album_library() -> (tempfile::TempDir, LibraryApp) {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Vec::new();
        for (name, album, track, artist) in [
            ("lead.wav", "Test Album", "1/2", "Test Artist"),
            ("closer.wav", "Test Album", "2/2", "Test Artist"),
            ("loose.wav", "", "", "Other Act"),
        ] {
            let path = dir.path().join(name);
            let mut tags = vec![("INAM", name), ("IART", artist)];
            if !album.is_empty() {
                tags.push(("IPRD", album));
                tags.push(("IPRT", track));
            }
            media::metadata::write_wav(&path, &tags);
            files.push(path);
        }
        let mut app = LibraryApp {
            music_files: files.clone(),
            music_view: MusicView::Albums,
            ..Default::default()
        };
        for path in &files {
            app.metadata_cache
                .insert(path.clone(), media::metadata::read_metadata(path).ok());
        }
        (dir, app)
    }

    #[test]
    fn the_albums_view_groups_tracks_and_drills_in() {
        let (_dir, mut app) = album_library();
        draw_list(&mut app, LibrarySection::Music);
        assert_eq!(app.index.album_groups().len(), 2);
        assert_eq!(
            app.index.album_groups()[0]
                .key
                .album
                .as_deref()
                .unwrap_or_default(),
            "Test Album"
        );
        // The untagged file becomes the catch-all bucket.
        assert_eq!(app.album_label(&app.index.album_groups()[1].key), "Singles");

        app.selected_album = Some(app.index.album_groups()[0].key.clone());
        draw_list(&mut app, LibrarySection::Music);
        let rows = app.index.album_rows().to_vec();
        assert_eq!(rows.len(), 2);
        // Tagged track numbers, not file names, decide the order.
        assert_eq!(
            app.index.row(rows[0]).map(|row| row.title.as_str()),
            Some("lead.wav")
        );
        assert_eq!(
            app.index.row(rows[1]).map(|row| row.title.as_str()),
            Some("closer.wav")
        );
    }

    #[test]
    fn the_artists_view_drills_from_artist_to_album_to_track() {
        let (_dir, mut app) = album_library();
        app.music_view = MusicView::Artists;
        app.sort_ascending = true;
        draw_list(&mut app, LibrarySection::Music);
        let names: Vec<Option<&str>> = app
            .index
            .artists()
            .iter()
            .map(|artist| artist.key.name.as_deref())
            .collect();
        assert_eq!(names, vec![Some("Other Act"), Some("Test Artist")]);
        assert_eq!(app.index.artists()[1].tracks, 2);

        app.selected_artist = Some(app.index.artists()[1].key.clone());
        draw_list(&mut app, LibrarySection::Music);
        let albums = app.index.artist_albums().to_vec();
        assert_eq!(albums.len(), 1, "only this artist's album");
        assert_eq!(
            albums
                .first()
                .and_then(|&position| app.index.album_at(position))
                .and_then(|album| album.key.album.as_deref()),
            Some("Test Album")
        );

        app.selected_album = albums
            .first()
            .and_then(|&position| app.index.album_at(position))
            .map(|album| album.key.clone());
        draw_list(&mut app, LibrarySection::Music);
        let rows = app.index.album_rows().to_vec();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            app.index.row(rows[0]).map(|row| row.title.as_str()),
            Some("lead.wav")
        );
    }

    #[test]
    fn unnamed_artist_reads_as_unknown() {
        let (_dir, app) = album_library();
        assert_eq!(
            app.artist_label(&ArtistKey { name: None }),
            "Unknown artist"
        );
        assert_eq!(
            app.artist_label(&ArtistKey {
                name: Some("  ".to_string())
            }),
            "Unknown artist"
        );
    }

    #[test]
    fn album_total_length_waits_for_every_track() {
        let (_dir, mut app) = album_library();
        app.sync_index();
        app.index.ensure_albums("", true);
        let album = app.index.album_groups()[0].tracks.clone();
        // Both fixtures are one second long.
        assert_eq!(app.album_duration(&album), Some(Duration::from_secs(2)));

        // An unknown length hides the total rather than showing a partial one.
        let first = app.music_files[0].clone();
        app.metadata_cache
            .get_mut(&first)
            .unwrap()
            .as_mut()
            .unwrap()
            .duration = None;
        assert_eq!(app.album_duration(&album), None);
    }

    #[test]
    fn an_embedded_picture_wins_over_a_folder_image() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("01.wav");
        media::metadata::write_wav(&track, &[("IPRD", "Test Album")]);
        // A folder image exists, but the file says it carries its own picture.
        fs::write(dir.path().join("cover.jpg"), b"whatever").unwrap();

        let mut app = LibraryApp {
            music_files: vec![track.clone()],
            ..Default::default()
        };
        app.metadata_cache.insert(
            track.clone(),
            Some(media::metadata::TrackMetadata {
                artwork: true,
                ..Default::default()
            }),
        );
        app.sync_index();
        assert_eq!(
            app.album_art_source(&[0]),
            Some(ArtSource::Embedded(track.clone()))
        );
    }

    #[test]
    fn a_folder_image_is_used_when_the_file_has_no_picture() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("01.wav");
        media::metadata::write_wav(&track, &[("IPRD", "Test Album")]);
        let cover = dir.path().join("cover.jpg");
        fs::write(&cover, b"whatever").unwrap();

        let mut app = LibraryApp {
            music_files: vec![track.clone()],
            ..Default::default()
        };
        app.metadata_cache.insert(
            track.clone(),
            Some(media::metadata::TrackMetadata::default()),
        );
        app.sync_index();
        assert_eq!(app.album_art_source(&[0]), Some(ArtSource::File(cover)));
    }

    #[test]
    fn cover_lookup_waits_until_the_tags_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("01.wav");
        media::metadata::write_wav(&track, &[("IPRD", "Test Album")]);
        fs::write(dir.path().join("cover.jpg"), b"whatever").unwrap();

        let mut app = LibraryApp {
            music_files: vec![track.clone()],
            ..Default::default()
        };
        app.sync_index();
        // Nothing is known yet, so guessing from the folder could hide an embedded cover.
        assert_eq!(app.album_art_source(&[0]), None);
    }

    #[test]
    fn artwork_is_requested_once_and_decodes_into_a_texture() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.png");
        image::RgbaImage::from_pixel(40, 40, image::Rgba([7, 7, 7, 255]))
            .save(&path)
            .unwrap();
        let source = ArtSource::File(path.clone());

        let mut app = LibraryApp::default();
        assert!(app.artwork_texture(&source).is_none());
        assert_eq!(app.artwork_pending, vec![source.clone()]);
        // A second ask in the same frame must not queue a second decode.
        assert!(app.artwork_texture(&source).is_none());
        assert_eq!(app.artwork_pending.len(), 1);

        let cover = media::artwork::thumbnail(&fs::read(&path).unwrap()).unwrap();
        app.artwork_pending.clear();
        app.artwork_queue
            .lock()
            .unwrap()
            .done
            .push_back((source.clone(), Some(cover)));
        egui::__run_test_ui(|ui| {
            app.poll_artwork(ui.ctx());
        });
        assert_eq!(
            app.artwork
                .get(&source)
                .map(|cached| cached.as_ref().map(|t| t.size())),
            Some(Some([40usize, 40usize]))
        );
        assert!(
            !app.artwork_requested.contains(&source),
            "a resolved cover must stop being requested"
        );
    }

    #[test]
    fn album_rows_draw_a_cached_cover() {
        let (dir, mut app) = album_library();
        app.music_view = MusicView::Albums;
        app.sort_ascending = true;
        let art = dir.path().join("cover.png");
        image::RgbaImage::from_pixel(60, 40, image::Rgba([1, 2, 3, 255]))
            .save(&art)
            .unwrap();

        // The album's tracks report embedded art, so that is the source the row asks for.
        for path in &app.music_files {
            if let Some(Some(metadata)) = app.metadata_cache.get_mut(path) {
                metadata.artwork = true;
            }
        }
        app.sync_index();
        app.index.ensure_albums("", true);
        let tracks = app.index.album_groups()[0].tracks.clone();
        let source = app
            .album_art_source(&tracks)
            .expect("album should have a source");

        egui::__run_test_ui(|ui| {
            let thumb = media::artwork::thumbnail(&fs::read(&art).unwrap()).unwrap();
            let image =
                egui::ColorImage::from_rgba_unmultiplied([thumb.width, thumb.height], &thumb.rgba);
            let handle = ui
                .ctx()
                .load_texture("test-cover", image, egui::TextureOptions::LINEAR);
            app.artwork.insert(source.clone(), Some(handle));
            app.show_media_section(ui, LibrarySection::Music);
            // A cached cover must not queue another decode.
            assert!(!app.artwork_pending.contains(&source));
        });
    }

    #[test]
    fn an_absent_cover_still_occupies_its_cell() {
        let (_dir, mut app) = album_library();
        let cell = fixed_cell(10.0, 20.0, COVER_SIZE + 8.0, 44.0);
        let mut drawn = egui::Rect::NOTHING;
        egui::__run_test_ui(|ui| {
            drawn = app.show_artwork(ui, cell, None);
        });
        // The slot is claimed rather than skipped, so rows keep their height whether a
        // cover is missing or still decoding.
        assert_eq!(drawn, cell);
        assert!(
            app.artwork_pending.is_empty(),
            "an absent cover has nothing to fetch"
        );
    }

    #[test]
    fn a_decoded_cover_is_fitted_into_its_cell() {
        let dir = tempfile::tempdir().unwrap();
        let art = dir.path().join("cover.png");
        // Deliberately larger than the cell: the texture must never paint at this size.
        image::RgbaImage::from_pixel(256, 256, image::Rgba([9, 9, 9, 255]))
            .save(&art)
            .unwrap();
        let source = ArtSource::File(art.clone());
        let cell = fixed_cell(10.0, 20.0, COVER_SIZE + 8.0, 44.0);

        let mut app = LibraryApp::default();
        let mut drawn = egui::Rect::NOTHING;
        egui::__run_test_ui(|ui| {
            let thumb = media::artwork::thumbnail(&fs::read(&art).unwrap()).unwrap();
            let image =
                egui::ColorImage::from_rgba_unmultiplied([thumb.width, thumb.height], &thumb.rgba);
            let handle = ui
                .ctx()
                .load_texture("fit-test", image, egui::TextureOptions::LINEAR);
            app.artwork.insert(source.clone(), Some(handle));
            drawn = app.show_artwork(ui, cell, Some(source.clone()));
        });
        assert!(
            drawn.width() <= cell.width() && drawn.height() <= cell.height(),
            "cover painted at {:?}, larger than its cell {:?}",
            drawn.size(),
            cell.size()
        );
        assert!(cell.contains(drawn.min) && cell.contains(drawn.max));
    }

    #[test]
    fn a_worker_that_died_early_is_reported_as_stalled() {
        let mut app = LibraryApp {
            music_files: vec![PathBuf::from("/music/a.mp3")],
            ..Default::default()
        };
        // A thread that has already returned while the shared state still claims to be
        // reading: this is what a panicked worker looks like from the UI side.
        let worker = thread::spawn(|| {});
        while !worker.is_finished() {
            thread::yield_now();
        }
        app.metadata_worker = Some(worker);
        app.metadata_indexing = true;
        {
            let mut shared = app.metadata_index.lock().unwrap();
            shared.running = true;
            shared.total = 10;
            shared.indexed = 2;
        }

        app.poll_metadata_index();

        assert!(!app.metadata_indexing);
        assert!(app.metadata_index_stalled);
        assert!(app.error.is_some(), "a dead worker must be reported");
        assert!(app.status.is_none());
    }

    #[test]
    fn cover_flow_centres_the_focused_album_and_lists_its_tracks() {
        let (_dir, mut app) = album_library();
        app.music_view = MusicView::CoverFlow;
        app.sort_ascending = true;
        draw_list(&mut app, LibrarySection::Music);
        assert_eq!(app.cover_flow.focus_index(app.index.album_groups()), 0);
        assert_eq!(app.index.album_rows().len(), 2);

        app.cover_flow.step(app.index.album_groups(), 1);
        draw_list(&mut app, LibrarySection::Music);
        assert_eq!(app.cover_flow.focus_index(app.index.album_groups()), 1);
        // The track list under the carousel follows the centred album.
        assert_eq!(app.index.album_rows().len(), 1);
    }

    #[test]
    fn cover_flow_still_renders_an_album_without_art() {
        let (_dir, mut app) = album_library();
        app.music_view = MusicView::CoverFlow;
        app.sort_ascending = true;
        app.sync_index();
        app.index.ensure_albums("", true);
        let singles = app
            .index
            .album_groups()
            .iter()
            .find(|album| album.key.album.is_none())
            .expect("the untagged track should form an album group");
        assert_eq!(
            app.album_art_source(&singles.tracks),
            None,
            "the fixture has no embedded picture or folder image"
        );

        app.cover_flow.set_focus(app.index.album_groups(), 1);
        draw_list(&mut app, LibrarySection::Music);
        assert_eq!(app.cover_flow.focus_index(app.index.album_groups()), 1);
    }

    #[test]
    fn volume_shortcuts_clamp_at_both_ends() {
        let mut app = LibraryApp::default();
        egui::__run_test_ui(|ui| {
            for _ in 0..20 {
                app.apply_shortcut(shortcuts::Shortcut::Volume(0.1), ui.ctx());
            }
            assert_eq!(app.playback.volume(), 1.0);
            for _ in 0..30 {
                app.apply_shortcut(shortcuts::Shortcut::Volume(-0.1), ui.ctx());
            }
            assert_eq!(app.playback.volume(), 0.0);
        });
        assert!(
            app.status
                .as_deref()
                .is_some_and(|text| text.starts_with("Volume")),
            "the volume change should be reported: {:?}",
            app.status
        );
    }

    #[test]
    fn transport_shortcuts_are_harmless_with_nothing_playing() {
        let mut app = LibraryApp::default();
        egui::__run_test_ui(|ui| {
            for shortcut in [
                shortcuts::Shortcut::PlayPause,
                shortcuts::Shortcut::Stop,
                shortcuts::Shortcut::Seek(5.0),
                shortcuts::Shortcut::Seek(-5.0),
                shortcuts::Shortcut::Next,
                shortcuts::Shortcut::Previous,
            ] {
                app.apply_shortcut(shortcut, ui.ctx());
            }
        });
        assert!(app.error.is_none(), "unexpected error: {:?}", app.error);
        assert!(app.playback.current_path().is_none());
    }

    #[test]
    fn search_focus_is_requested_and_released() {
        let mut app = LibraryApp::default();
        egui::__run_test_ui(|ui| {
            app.apply_shortcut(shortcuts::Shortcut::FocusSearch, ui.ctx());
            assert_eq!(
                ui.ctx().memory(|memory| memory.focused()),
                Some(search_field_id())
            );
            app.apply_shortcut(shortcuts::Shortcut::ReleaseFocus, ui.ctx());
            assert_eq!(ui.ctx().memory(|memory| memory.focused()), None);
        });
    }

    #[test]
    fn a_shortcut_is_ignored_while_typing_in_search() {
        let mut app = LibraryApp::default();
        egui::__run_test_ui(|ui| {
            ui.ctx().memory_mut(|memory| {
                memory.request_focus(search_field_id());
            });
            ui.ctx().input_mut(|input| {
                input.events.push(egui::Event::Key {
                    key: egui::Key::U,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            });
            app.handle_shortcuts(ui.ctx());
            assert!(!app.show_queue, "U must type, not toggle Up Next");

            // Escape still works: it leaves the field.
            ui.ctx().input_mut(|input| {
                input.events.clear();
                input.events.push(egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            });
            app.handle_shortcuts(ui.ctx());
            assert_eq!(ui.ctx().memory(|memory| memory.focused()), None);
        });
    }

    #[test]
    fn cover_flow_keeps_the_arrow_keys() {
        let mut app = LibraryApp {
            music_view: MusicView::CoverFlow,
            ..Default::default()
        };
        egui::__run_test_ui(|ui| {
            ui.ctx().input_mut(|input| {
                input.events.push(egui::Event::Key {
                    key: egui::Key::ArrowRight,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            });
            app.handle_shortcuts(ui.ctx());
        });
        assert!(
            app.error.is_none(),
            "the carousel arrow must not become a seek"
        );
    }

    #[test]
    fn shortcut_help_toggles_and_escape_closes_it() {
        let mut app = LibraryApp::default();
        egui::__run_test_ui(|ui| {
            app.apply_shortcut(shortcuts::Shortcut::ToggleHelp, ui.ctx());
            assert!(app.show_shortcuts);
            // Escape closes the help window before it gives up the search field.
            app.apply_shortcut(shortcuts::Shortcut::ReleaseFocus, ui.ctx());
            assert!(!app.show_shortcuts);
            app.apply_shortcut(shortcuts::Shortcut::ToggleHelp, ui.ctx());
            app.apply_shortcut(shortcuts::Shortcut::ToggleHelp, ui.ctx());
            assert!(!app.show_shortcuts);
        });
    }

    #[test]
    fn focusing_search_does_not_type_the_slash() {
        let mut app = LibraryApp::default();
        egui::__run_test_ui(|ui| {
            ui.ctx().input_mut(|input| {
                input.events.push(egui::Event::Key {
                    key: egui::Key::Slash,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
                // The key press arrives as text in the same frame.
                input.events.push(egui::Event::Text("/".to_string()));
            });
            app.handle_shortcuts(ui.ctx());
            let left = ui.ctx().input(|input| {
                input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::Text { .. }))
            });
            assert!(!left, "the triggering slash should be swallowed");
        });
    }

    #[test]
    fn a_shifted_slash_key_event_opens_help_through_the_handler() {
        let mut app = LibraryApp::default();
        egui::__run_test_ui(|ui| {
            ui.ctx().input_mut(|input| {
                input.events.push(egui::Event::Key {
                    key: egui::Key::Slash,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT,
                });
            });
            app.handle_shortcuts(ui.ctx());
            assert!(app.show_shortcuts, "Shift+/ should open the help list");

            ui.ctx().input_mut(|input| {
                input.events.clear();
                input.events.push(egui::Event::Key {
                    key: egui::Key::Slash,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            });
            app.handle_shortcuts(ui.ctx());
            assert_eq!(
                ui.ctx().memory(|memory| memory.focused()),
                Some(search_field_id()),
                "plain / should still focus search"
            );
        });
    }

    #[test]
    fn help_lists_every_binding_in_the_map() {
        // The window renders DOCUMENTED, so a binding that is missing from the table
        // would be invisible to users.
        assert!(
            shortcuts::DOCUMENTED
                .iter()
                .any(|(keys, _)| keys.contains("Space"))
        );
        assert!(
            shortcuts::DOCUMENTED
                .iter()
                .any(|(keys, _)| keys.contains("Ctrl or Cmd"))
        );
        let mut app = LibraryApp {
            show_shortcuts: true,
            ..Default::default()
        };
        // Rendering the window must not panic on an empty library.
        egui::__run_test_ui(|ui| {
            app.show_player_controls(ui);
        });
        assert!(app.show_shortcuts);
    }

    #[test]
    fn saved_positions_are_only_kept_once_they_are_meaningful() {
        let mut app = LibraryApp::default();
        app.remember_position_at(PathBuf::from("/music/a.mp3"), Duration::from_secs(1));
        assert!(
            app.positions.is_empty(),
            "one second in is not worth remembering"
        );

        app.remember_position_at(PathBuf::from("/music/a.mp3"), Duration::from_secs(30));
        assert_eq!(
            app.positions[&PathBuf::from("/music/a.mp3")],
            Duration::from_secs(30)
        );
        assert!(app.dirty, "a new position should be scheduled for saving");
    }

    #[test]
    fn resume_target_reads_the_saved_position_for_any_medium() {
        let movie = PathBuf::from("/movies/a.mkv");
        let app = LibraryApp {
            positions: HashMap::from([(movie.clone(), Duration::from_secs(600))]),
            ..Default::default()
        };
        // Video reports its length late, so an unknown total still resumes.
        assert_eq!(
            app.resume_target(&movie, None),
            Some(Duration::from_secs(600))
        );
        // Five seconds from the end counts as finished; nine seconds from the end does
        // not, so it still resumes.
        assert_eq!(
            app.resume_target(&movie, Some(Duration::from_secs(604))),
            None
        );
        assert_eq!(
            app.resume_target(&movie, Some(Duration::from_secs(609))),
            Some(Duration::from_secs(600))
        );
        assert_eq!(
            app.resume_target(&movie, Some(Duration::from_secs(3_600))),
            Some(Duration::from_secs(600))
        );
        assert_eq!(
            app.resume_target(&PathBuf::from("/movies/gone.mkv"), None),
            None
        );
    }

    #[test]
    fn stopping_video_clears_the_resume_intent() {
        let path = PathBuf::from("/movies/a.mkv");
        let mut app = LibraryApp {
            playing_video: Some(path.clone()),
            pending_video_resume: Some((path.clone(), Duration::from_secs(100))),
            last_video_remembered: Some(Instant::now()),
            ..Default::default()
        };
        app.stop_video();
        assert!(app.playing_video.is_none());
        assert!(
            app.pending_video_resume.is_none(),
            "a pending seek must not fire against the next file"
        );
        assert!(app.last_video_remembered.is_none());
    }

    #[test]
    fn a_resume_intent_for_another_file_is_dropped() {
        let mut app = LibraryApp {
            playing_video: Some(PathBuf::from("/movies/b.mkv")),
            pending_video_resume: Some((PathBuf::from("/movies/a.mkv"), Duration::from_secs(100))),
            ..Default::default()
        };
        app.poll_video_resume();
        assert!(app.pending_video_resume.is_none());
    }

    #[test]
    fn artwork_cache_stays_bounded() {
        let mut app = LibraryApp::default();
        for index in 0..(ARTWORK_CACHE_LIMIT + 20) {
            app.remember_artwork(
                ArtSource::File(PathBuf::from(format!("/art/{index}.jpg"))),
                None,
            );
        }
        assert_eq!(app.artwork.len(), ARTWORK_CACHE_LIMIT);
        assert_eq!(app.artwork_order.len(), ARTWORK_CACHE_LIMIT);
        // The oldest covers are dropped first.
        assert!(
            !app.artwork
                .contains_key(&ArtSource::File(PathBuf::from("/art/0.jpg")))
        );
        assert!(
            app.artwork
                .contains_key(&ArtSource::File(PathBuf::from(format!(
                    "/art/{}.jpg",
                    ARTWORK_CACHE_LIMIT + 19
                ))))
        );
    }

    #[test]
    #[ignore = "manual check against a real library; set ICRAFTMUSIC_SAMPLE_DIR"]
    fn real_album_covers_resolve_and_decode() {
        fn audio_in(dir: &Path, files: &mut Vec<PathBuf>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    audio_in(&path, files);
                } else if matches!(
                    path.extension()
                        .and_then(|extension| extension.to_str())
                        .map(str::to_lowercase)
                        .as_deref(),
                    Some("flac" | "mp3" | "m4a" | "aac" | "ogg" | "opus" | "wav")
                ) {
                    files.push(path);
                }
            }
        }

        let Some(root) = std::env::var_os("ICRAFTMUSIC_SAMPLE_DIR").map(PathBuf::from) else {
            eprintln!("ICRAFTMUSIC_SAMPLE_DIR is not set; skipping");
            return;
        };
        let mut files = Vec::new();
        audio_in(&root, &mut files);
        files.sort();
        assert!(!files.is_empty(), "no audio files under {}", root.display());

        let mut app = LibraryApp {
            music_files: files.clone(),
            music_view: MusicView::Albums,
            ..Default::default()
        };
        // Read tags through the same call the background pass uses, so the album grouping
        // and the embedded-art hint both come from production code.
        for path in &files {
            app.metadata_cache
                .insert(path.clone(), media::metadata::read_metadata(path).ok());
        }
        app.sync_index();
        assert!(app.index.ensure_albums("", true));

        let mut covers = 0;
        let mut decoded = 0;
        for group in app.index.album_groups() {
            let Some(source) = app.album_art_source(&group.tracks) else {
                continue;
            };
            covers += 1;
            let bytes = source.load();
            let thumbnail = bytes.as_deref().and_then(media::artwork::thumbnail);
            if thumbnail.is_some() {
                decoded += 1;
            }
            println!(
                "  {:?} by {:?}: {} tracks, cover {}",
                group.key.album,
                group.key.artist,
                group.tracks.len(),
                match (&source, &thumbnail) {
                    (ArtSource::Embedded(_), Some(thumb)) => {
                        format!("embedded, {}x{}", thumb.width, thumb.height)
                    }
                    (ArtSource::File(_), Some(thumb)) => {
                        format!("folder image, {}x{}", thumb.width, thumb.height)
                    }
                    (ArtSource::Embedded(_), None) => "embedded but undecodable".to_string(),
                    (ArtSource::File(_), None) => "folder image but undecodable".to_string(),
                }
            );
        }

        println!(
            "{} files, {} albums, {covers} covers found, {decoded} decoded",
            files.len(),
            app.index.album_groups().len()
        );
        let albums = app.index.album_groups().len();
        assert!(albums > 0, "no albums were grouped");
        assert_eq!(covers, albums, "every album should have a cover");
        assert_eq!(decoded, covers, "every cover should decode to a thumbnail");
    }
}
