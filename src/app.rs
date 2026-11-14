use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eframe::egui;

use crate::domain;
use crate::domain::LibrarySection;
use crate::l10n::{self, Locale};
use crate::media;
use crate::storage;
use crate::storage::{MetadataOverride, PositionEntry};
use playback::{Playback, UpNext};

use storage::LibraryData;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QuickView {
    Favorites,
    History,
    RecentlyAdded,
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
    pub queue: UpNext,
    pub show_queue: bool,
    pub playback: Playback,
    pub video: crate::video::VideoPlayer,
    pub playing_video: Option<PathBuf>,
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
    pub status: Option<String>,
    pub error: Option<String>,
    pub storage_error: Option<String>,
    pub dirty: bool,
}

impl LibraryApp {
    pub fn load() -> Self {
        let mut app = Self::default();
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
            self.dirty = true;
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
            self.dirty = true;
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
                    self.dirty = true;
                    self.status = Some(format!("Added {count} file(s) from folder."));
                }
                Err(error) => {
                    self.error = Some(error);
                }
            }
        }
    }

    /// Save the current audio position for the track that is playing, so it can
    /// be resumed later (Continue Listening).
    fn remember_position(&mut self) {
        if let Some(path) = self.playback.current_path().cloned() {
            let position = self.playback.position();
            if position > Duration::from_secs(2) {
                self.positions.insert(path, position);
                self.dirty = true;
            }
        }
    }

    /// Seek to a saved position if there is a meaningful one to resume from.
    /// Returns true when playback was moved to the saved position.
    fn resume_position(&mut self, path: &PathBuf) -> bool {
        let Some(saved) = self.positions.get(path).copied() else {
            return false;
        };
        if saved <= Duration::from_secs(3) {
            return false;
        }
        if let Some(duration) = self.playback.duration() {
            if saved >= duration.saturating_sub(Duration::from_secs(5)) {
                return false; // near the end, start fresh
            }
        }
        if self.playback.seek(saved).is_ok() {
            self.status = Some(format!("Resumed at {}", domain::format_time(saved)));
            return true;
        }
        false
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
                if self.playing_video.is_some() {
                    self.video.stop();
                    self.playing_video = None;
                }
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
                if self.playing_video.is_some() {
                    self.video.stop();
                    self.playing_video = None;
                }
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
        let files = self.files_for_section(section).clone();
        let is_audio = Self::is_audio_section(section);

        // Embedded video surface (like iTunes): when a video is playing, the
        // content area becomes the player instead of the file list.
        if !is_audio && self.playing_video.is_some() {
            self.show_video_surface(ui);
            return;
        }

        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} files", files.len()));
            let sort_key = if self.sort_ascending {
                "button.sort_asc"
            } else {
                "button.sort_desc"
            };
            let sort_label = self.tr(sort_key);
            if ui.button(sort_label).clicked() {
                self.sort_ascending = !self.sort_ascending;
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

        if files.is_empty() {
            self.show_empty_state(ui);
            if is_audio {
                ui.label("Playback supports local MP3, FLAC, WAV, Ogg/Vorbis, and MP4/M4A audio in this build.");
            } else {
                ui.label("Video playback uses GStreamer on Linux; an embedded player opens when you press Play.");
            }
            return;
        }

        let title_of = |path: &PathBuf| -> String {
            self.overrides
                .get(path)
                .and_then(|o| o.title.clone())
                .unwrap_or_else(|| {
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("Unknown file")
                        .to_string()
                })
        };

        let query = self.search.trim().to_lowercase();
        // Filename matches via the domain helper, plus override-only matches.
        let mut matched: Vec<(usize, PathBuf)> = domain::filter_tracks(&files, &self.search);
        if !query.is_empty() {
            let seen: std::collections::HashSet<usize> = matched.iter().map(|(i, _)| *i).collect();
            for (i, path) in files.iter().enumerate() {
                if seen.contains(&i) {
                    continue;
                }
                let ovr = self.overrides.get(path.as_path());
                let hit = ovr
                    .and_then(|o| o.title.as_ref())
                    .is_some_and(|t| t.to_lowercase().contains(&query))
                    || ovr
                        .and_then(|o| o.artist.as_ref())
                        .is_some_and(|a| a.to_lowercase().contains(&query))
                    || ovr
                        .and_then(|o| o.album.as_ref())
                        .is_some_and(|a| a.to_lowercase().contains(&query));
                if hit {
                    matched.push((i, path.clone()));
                }
            }
        }
        let mut visible = matched;
        visible.sort_by(|a, b| {
            let at = title_of(&a.1).to_lowercase();
            let bt = title_of(&b.1).to_lowercase();
            if self.sort_ascending {
                at.cmp(&bt)
            } else {
                bt.cmp(&at)
            }
        });

        if visible.is_empty() {
            ui.label("No files match this search.");
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            for (_index, path) in visible {
                // Lazily read and cache metadata so the UI stays responsive.
                if !self.metadata_cache.contains_key(&path) {
                    let meta = media::metadata::read_metadata(&path).ok();
                    self.metadata_cache.insert(path.clone(), meta);
                }
                let cached = self.metadata_cache.get(&path).cloned().flatten();

                ui.push_id(path.as_os_str(), |ui| {
                    ui.horizontal(|ui| {
                        let ovr = self.overrides.get(path.as_path());
                        if is_audio {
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
                        }
                        let title = ovr.and_then(|o| o.title.clone()).unwrap_or_else(|| {
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("Unknown file")
                                .to_string()
                        });
                        let artist = ovr.and_then(|o| o.artist.clone());
                        if let Some(artist) = artist {
                            ui.label(title);
                            ui.label(egui::RichText::new(format!("({})", artist)).weak());
                        } else {
                            ui.label(title);
                        }
                        if let Some(meta) = &cached {
                            if let Some(duration) = meta.duration {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "({})",
                                        crate::domain::format_time(duration)
                                    ))
                                    .small()
                                    .weak(),
                                );
                            }
                        }
                        if is_audio
                            && ui.button(self.tr("button.play_now")).clicked()
                            && let Some(real_index) = files.iter().position(|p| p == &path)
                        {
                            self.play_track_for_section(section, real_index);
                        }
                        if !is_audio && ui.button("Play").clicked() {
                            self.playing_video = Some(path.clone());
                            if let Err(error) = self.video.play_file(path.clone(), ui.ctx()) {
                                self.error = Some(error);
                                self.playing_video = None;
                            } else {
                                domain::push_history(&mut self.history, path.clone());
                                self.dirty = true;
                            }
                        }
                        if is_audio && ui.button(self.tr("button.add_to_up_next")).clicked() {
                            self.queue.enqueue(path.clone());
                            self.dirty = true;
                        }
                        if is_audio
                            && !self.playlists.is_empty()
                            && ui.button(self.tr("button.add_to_playlist")).clicked()
                        {
                            let target = self.selected_playlist.unwrap_or(0);
                            if let Some(pl) = self.playlists.get_mut(target) {
                                if !pl.tracks.contains(&path.to_string_lossy().into_owned()) {
                                    pl.tracks.push(path.to_string_lossy().into_owned());
                                    self.dirty = true;
                                }
                            }
                        }
                        let editing_this = self.editing.as_ref().is_some_and(|d| d.path == path);
                        let edit_label = if editing_this {
                            self.tr("button.close_edit")
                        } else {
                            self.tr("button.edit")
                        };
                        if ui.button(edit_label).clicked() {
                            if self.editing.as_ref().is_some_and(|d| d.path == path) {
                                self.editing = None;
                            } else {
                                let ovr = self.overrides.get(path.as_path());
                                self.editing = Some(EditDraft {
                                    path: path.clone(),
                                    title: ovr.and_then(|o| o.title.clone()).unwrap_or_default(),
                                    artist: ovr.and_then(|o| o.artist.clone()).unwrap_or_default(),
                                    album: ovr.and_then(|o| o.album.clone()).unwrap_or_default(),
                                    genre: ovr.and_then(|o| o.genre.clone()).unwrap_or_default(),
                                    year: ovr
                                        .and_then(|o| o.year)
                                        .map(|y| y.to_string())
                                        .unwrap_or_default(),
                                });
                            }
                        }
                    });
                    if self.editing.as_ref().is_some_and(|d| d.path == path) {
                        self.show_editor(ui);
                    }
                    ui.separator();
                });
            }
        });
    }

    fn show_quick_view(&mut self, ui: &mut egui::Ui, view: QuickView) {
        // Build the candidate order for the view.
        let mut paths: Vec<PathBuf> = match view {
            QuickView::Favorites => self.favorites.clone(),
            QuickView::History => self.history.clone(),
            QuickView::RecentlyAdded => {
                let mut files = self.music_files.clone();
                files.sort_by(|a, b| {
                    let ma = a.metadata().and_then(|m| m.modified()).ok();
                    let mb = b.metadata().and_then(|m| m.modified()).ok();
                    mb.cmp(&ma)
                });
                files
            }
        };
        // Drop entries whose files are no longer in the library and apply search.
        let all: Vec<PathBuf> = {
            let mut v = self.music_files.clone();
            v.extend(self.podcast_files.clone());
            v.extend(self.movie_files.clone());
            v.extend(self.tv_files.clone());
            v
        };
        let query = self.search.trim().to_lowercase();
        paths.retain(|p| {
            let known = all.contains(p);
            if !known {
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
                        if ui.button(self.tr("button.play")).clicked() {
                            if let Some(real_index) =
                                self.music_files.iter().position(|p| p == &path)
                            {
                                self.play_track_for_section(LibrarySection::Music, real_index);
                            } else if let Some(pod_index) =
                                self.podcast_files.iter().position(|p| p == &path)
                            {
                                self.play_track_for_section(LibrarySection::Podcasts, pod_index);
                            }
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

    fn show_editor(&mut self, ui: &mut egui::Ui) {
        let mut d = self.editing.clone().unwrap_or_default();
        egui::Frame::group(ui.style())
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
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
                    self.dirty = true;
                } else if cancel {
                    self.editing = None;
                    return;
                }
            });
        self.editing = Some(d);
    }

    fn show_video_surface(&mut self, ui: &mut egui::Ui) {
        if ui.button("← Back to list").clicked() {
            self.video.stop();
            self.playing_video = None;
            return;
        }
        ui.add_space(8.0);

        if let Some(error) = self.video.error().map(str::to_owned) {
            ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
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
                self.video.stop();
                self.playing_video = None;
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
                        if ui.button("Play").clicked() {
                            if let Some(real_index) =
                                self.music_files.iter().position(|p| p == &path)
                            {
                                self.play_track_for_section(LibrarySection::Music, real_index);
                            }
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

    fn show_player_controls(&mut self, ui: &mut egui::Ui) {
        let current = self.playback.current_path().cloned();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(current.is_some(), |ui| {
                if ui.button("⏮").on_hover_text("Previous track").clicked() {
                    self.skip_track(false);
                }
                if ui
                    .button(if self.playback.paused() { "▶" } else { "⏸" })
                    .on_hover_text(if self.playback.paused() {
                        "Play"
                    } else {
                        "Pause"
                    })
                    .clicked()
                {
                    self.playback.toggle();
                }
                if ui.button("⏹").on_hover_text("Stop").clicked() {
                    self.remember_position();
                    self.playback.stop();
                    self.queue.set_current(None);
                }
                if ui.button("⏭").on_hover_text("Next track").clicked() {
                    self.skip_track(true);
                }
            });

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
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.ctx().set_visuals(egui::Visuals::dark());
        if self.playback.current_path().is_some() || self.scanning || self.video.is_playing() {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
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
                self.dirty = true;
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
        self.video.update(ui.ctx());

        egui::Panel::top("top_bar")
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(20, 14)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("iCraftMusic");
                    ui.add_space(20.0);
                    let hint = self.tr("search.hint");
                    ui.add_sized(
                        [ui.available_width().min(420.0), 32.0],
                        egui::TextEdit::singleline(&mut self.search).hint_text(hint),
                    );
                    ui.add_space(8.0);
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

                if let Some(status) = &self.status {
                    ui.add_space(8.0);
                    ui.label(status);
                }
                if let Some(error) = &self.error {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
                if let Some(error) = &self.storage_error {
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new(error).color(egui::Color32::LIGHT_RED));
                }
            });

        self.save_if_needed();
    }
}
