# iCraftMusic Roadmap

This roadmap is a starting point for planning. Priorities and sequencing may change as the project’s platform, architecture, and community needs become clearer. “Done” means the milestone has a usable, documented outcome, not just a placeholder.

## Guiding principles

- Keep the experience polished, approachable, and responsive for large libraries.
- Protect users’ media and metadata; make destructive actions explicit and recoverable where practical.
- Prefer open, documented formats and avoid locking users into a service.
- Treat device compatibility as a first-class feature, with safe transfer and clear diagnostics.
- Ship incremental, testable milestones and document supported platforms and formats.

## Phase 0: Define the foundation

- [x] Decide target desktop platforms and application architecture.
  - Target **macOS, Windows, and Linux** desktop releases.
  - Use **Rust** for the application, with **egui** for the UI and **eframe** as the application framework.
  - Keep platform-specific integrations behind clear boundaries so platform behavior can be handled without changing the cross-platform UI and core library logic.
  - Package Linux releases as **AppImage** with **zsync** metadata; macOS and Windows release packaging details remain to be specified.
- [ ] Establish project contribution guidelines, coding standards, and issue templates.
- [ ] Document initial supported media formats and metadata sources.
  - **Music:** target broad format support across common and less common audio formats. Define and publish the exact import, playback, tagging, and codec support matrix before implementation; format support may differ by operation and platform.
  - **Movies and TV:** target H.264/AVC and H.265/HEVC video, with GPU-accelerated decoding where supported by the operating system, hardware, and playback backend. Provide a compatible software-decoding fallback where feasible and report when hardware acceleration is unavailable.
  - **Podcasts:** use the music/audio format support policy for episode media; document feed and metadata handling separately.
  - Identify metadata/tag sources and rules for conflicting or missing values, including preserving embedded metadata and avoiding source-file edits unless explicitly requested.
  - Treat these as planned targets, not claims of currently implemented support; publish a tested format and hardware-acceleration compatibility matrix as the playback stack is selected.
- [x] Define data-storage and backup principles, including how original files are handled.
  - Provide an iTunes-like library experience: users can add media to a central library and organize it into media-type views, playlists, and collections.
  - By default, importing **adds media to the library without moving, renaming, transcoding, or modifying the original files**. Offer an explicit, understandable option to copy imported media into a user-selected managed media folder; never silently relocate existing files.
  - Keep the library database, preferences, playlists, play history, and app-managed artwork/cache in the application’s library data, separate from media files. Store references to media paths and detect missing or moved files; support a user-directed relink workflow.
  - Make the managed media folder optional and user-configurable. Explain whether files are referenced in place or copied into the managed folder during import, and preserve that choice consistently.
  - Treat metadata edits as library-only by default. If writing tags/artwork into media files is supported later, make it an explicit per-action choice, show what will change, and preserve/recover prior values where practical.
  - Provide a documented library backup/export and restore/migration path covering the database, playlists, settings, and app-managed artwork; clarify that media files are included only when the user chooses a managed-media backup or copies them separately. Avoid implying that backing up the database alone protects the media.
  - Ensure backup and restore do not overwrite or delete existing media without explicit confirmation; validate backups and provide clear recovery guidance.
- [x] Create a UX prototype for library browsing, search, and device status.
  - Provide a low-fidelity, platform-neutral desktop prototype that can be translated into the Rust/egui/eframe application; use sample content only, with no real media or device integration implied.
  - Show persistent navigation for **Music, Movies, TV Shows, Podcasts**, and playlists/collections, with the selected library view, clear hierarchy, and a useful empty-library state.
  - Include a global search field with an explicit scope (current view or entire library), a results state spanning relevant media types, and clear no-results behavior.
  - Define the main browsing layouts: music albums/tracks with artwork fallback; movie posters; TV shows with season/episode hierarchy; podcasts with show/episode hierarchy.
  - Include a persistent device-status area with distinct disconnected and connected states. Connected state should summarize device identity and available/used storage when known; unsupported or unavailable details must be communicated rather than guessed.
  - Specify representative navigation and search interactions, keyboard focus/order, loading and error states, and responsive behavior for narrower windows; keep destructive device actions out of the prototype’s implicit flows.
  - Deliver annotated wireframes or equivalent prototype screens plus a short interaction/state specification, and review them before implementation.
- [x] Review the proposed foundation decisions and publish the resulting product and technical plan.
  - See [PRODUCT-TECHNICAL-PLAN.md](PRODUCT-TECHNICAL-PLAN.md) for the reviewed planning baseline, delivery sequence, and open decisions. It describes intended direction, not implemented or verified capabilities.

**Milestone:** A reviewed product and technical plan that can guide a first implementation, including platform/architecture decisions, initial format and metadata policy, data-safety principles, contribution basics, and a core library/device UX prototype.

## Phase 1: Core library MVP

- [x] Build the initial application shell and responsive library interface.
  - Provides persistent navigation for Music, Movies, TV Shows, and Podcasts, an initial playlists/collections area, a global-search entry point, a disconnected-device status, and media-specific empty states.
  - Folder import, scanning, and persistence are wired up (see the following items); device integration is not implemented. Music and video playback are tracked under Phase 2.
- [x] Import local folders without moving or modifying original media by default.
  - "Add files…" and "Add folder…" buttons recursively scan a chosen folder for supported media files and add them as path references for the selected section (Music, Movies, TV Shows, Podcasts). Drag-and-drop of files and folders targets the currently selected section. Original files are never moved, copied, or modified.
- [x] Scan, index, and refresh a collection, with useful progress and error reporting.
  - Folders added via "Add folder…" or drag-and-drop are tracked as scan roots. A "Refresh library" button re-scans all roots in a background thread, reporting progress (files found count) and errors in the UI. Newly discovered files are merged into the appropriate section. Scan roots are persisted between sessions.
- [x] Browse and search music, movies, TV shows, and podcasts.
  - Each section lists its files with a sort toggle (A-Z / Z-A) and lazy duration metadata. Search matches the file name, any library metadata override, and the file's own embedded tags (title, artist, album, genre, year) once the background tag pass has read them. Artwork is not yet available because no artwork pipeline exists.
- [x] Display and edit core metadata; define safe conflict handling.
  - Duration is read via Symphonia and displayed in library lists, along with the embedded title, artist, album, genre, year, and track number. Title, artist, album, genre, and year are editable as **library-only overrides** stored in `library.json`; the editor labels the fields as "this file is not modified", and clearing every field removes the override so the display value returns. Track number is read only, and is not editable or used outside album ordering. Display and search use the precedence **override → embedded file tag → file name**. No tag write-back to media files is performed; artwork is tracked separately below.
- [ ] Display and edit artwork.
  - **Display is implemented** for music: a cover comes from the picture embedded in one of the album's tracks, otherwise from a `cover`/`folder`/`front`/`album` image (`.jpg`, `.jpeg`, `.png`) in that folder, and is drawn at 44px in the Albums and Artists lists and 96px above an opened album. Decoding runs on a worker thread for on-screen rows only, results are cached as 256px thumbnails capped at 192 covers, and a placeholder box holds the slot so virtualized rows keep their height.
  - The decoder is the `image` crate with `jpeg` and `png` only: `eframe` already depends on `image` (PNG), so enabling JPEG activates packages already present in `Cargo.lock` rather than adding a tree.
  - Still outstanding: **editing** artwork, any artwork write-back into media files, and artwork for movies and TV shows (their tags are not read at all). Verified against a real FLAC collection; embedded pictures in other containers remain unconfirmed.
- [x] Add playlists or collections and basic library organization.
  - Create, name, delete, and populate playlists; add tracks from the music list; remove tracks; playlists persist to `library.json` and restore on startup.
- [x] Persist the library between sessions and provide a documented backup/export path.
  - All four sections, the Up Next queue, scan roots, playlists, and metadata overrides are persisted to `library.json` under the platform config directory and restored on startup. A "Backup library…" button writes `library.backup.json`. This is an initial JSON path, not the final database/migration design.
- [x] Add automated tests for scanning, metadata, persistence, and common failure cases.
  - Tests cover folder scanning (nested, hidden, missing root, file path), metadata reading (generated WAV duration/channels, missing file, unsupported file, empty file), and persistence (sections, playlists, overrides round-trip and corrupt-JSON handling).

**Milestone:** Users can build and manage a dependable local media library.

## Phase 2: Playback and polish

- [ ] Add playback appropriate to supported media types and platforms.
  - Audio playback uses Rodio/Symphonia with play, pause, stop, seek, and skip across the persisted library and the saved Up Next queue.
  - Video playback uses an embedded GStreamer surface on Linux (GPU/iGPU preferred, CPU fallback) with play/pause, stop, and a seek bar. **Unverified in practice:** the development machine's GStreamer has `avdec_h264` and `openh264dec` but no `qtdemux`, `matroskademux`, or `avdemux_mp4`, so `playbin` fails with "missing a plug-in" on every container tried, including a video-only H.264 file. The code path compiles and starts a pipeline; nothing has ever been observed playing.
  - This does not yet satisfy the milestone: video has not been observed playing on any platform, the playback stack has not been validated at runtime on macOS or Windows, video reports no codec/output-device capability or fallback status, and no tested format or hardware-acceleration matrix is published. Audio decoder features are MP3, FLAC, WAV/PCM, Ogg/Vorbis, and MP4/AAC (including common M4A files); FLAC is confirmed against real files, the others still need platform testing.
- [ ] Provide queue, playback controls, and useful library views.
  - Transport controls, the seek bar, and the Up Next queue are in the bottom player bar and persist with the library; each section lists its files with sort and search.
  - Library rows show the title and artist from each file's own tags unless an override says otherwise, so lists read as a music library instead of a list of file names.
  - Music groups two ways beyond the flat track list: **Albums** lists each album with its artist, track count, and total length (shown only once every track's length is known), drilling in lists that album's tracks in tagged track-number order, and Play queues the whole album from its first track; **Artists** lists artists with their album and track counts, then that artist's albums, then the album's tracks, and Play queues every album in album then track order. Tracks with no album tag collect under "Singles" beside their own artist, and tracks with no artist collect under "Unknown artist"; both buckets stay last whichever way the list is sorted.
  - Still outstanding: other music groupings (genre, year), TV season/episode and podcast show/episode hierarchies, and artwork in any view.
- [x] Add an **Up Next** queue so users can manage upcoming playback independently of saved playlists.
  - A queue drawer supports enqueueing selected music, play-now, reorder, remove, clear, previous/next history, and advancing when a track ends. The pending queue is persisted to `library.json` and restored on startup. It is independent of playlists.
- [x] Track favorites and play history, with clear controls for viewing and clearing history.
  - Favorite tracks can be toggled (star) from the library and quick views and are persisted. Every successful audio or video playback records the track in play history (most-recent first, deduplicated, capped at 200). The History shortcut lists plays and offers "Clear history" and per-item "Remove".
- [ ] Track ratings.
  - Split out of the favorites/history item above: there is no rating data model, no control to set a rating, and nothing to persist or filter on.
- [x] Add useful shortcuts such as Recently Added and Continue Listening/Watching, where playback progress is supported.
  - Sidebar shortcuts for Favorites, Play history, and Recently added (the 100 most recent music files by modification time). Continue Listening is implemented for audio: the saved position for a track is restored on the next play (near the start or the end it plays from the beginning) and cleared when the track finishes, with a "Resumed at M:SS" status. Continue Watching is now implemented the same way for video: the position is written on every transition, every ten seconds while playing, and on exit; it is sought back once the pipeline reports its length, since video cannot decide at open time; and it is dropped when the item reaches the end or would resume within five seconds of it. **Not runtime-verified**, because no video plays on this machine at all (see the playback item above): the shared save-and-restore policy is unit-tested and the pipeline behaviours have a manual test, but the seek itself has never been observed.
- [x] Add an optional **Cover Flow** album-browsing view, with artwork navigation, keyboard support, and a useful fallback for albums without artwork.
  - A fourth grouping in the music toolbar centres one album with two neighbours either side, each scaled down and overlapping the next. **Left** and **Right** move the focus, **Enter** or **Space** plays the focused album, **Escape** returns to Albums, and clicking a side cover brings it to the front. Below the carousel the focused album shows its title, artist, track count, total length, Play, and Open album, and its tracks are listed underneath so every row control still works. Selection is stored as the album's identity, so it survives a search or a re-sort instead of jumping to whatever album now sits at that index, and it stops at both ends rather than wrapping.
  - Albums without artwork fall back to a placeholder box of the same size, so the layout does not shift while a cover decodes or when an album has none.
  - Not implemented: the tilted, perspective-projected side covers of the original (these are scaled and overlapped, not rotated), drag or swipe to browse, and animated transitions. Verified by sending real key events to the running app over X11 and capturing the frames, plus headless tests for the selection model and the no-artwork path.
- [ ] Improve accessibility, keyboard navigation, localization readiness, and empty/error states.
  - Localization readiness: user-facing strings now route through `src/l10n.rs` (section names, empty states, nav headers, primary buttons) with English as the fallback and an unknown-key passthrough so missing strings are visible, not blank. Accessibility: transport controls have hover tooltips, as do the favorite toggle and the grouping control, and Escape closes the Up Next window. Error and success messaging is separated (neutral status vs. red error) and rendered above the scroll area so it is never pushed off-screen. Library lists are laid out in fixed columns — star, title, artist, duration, then actions — so controls line up between rows, long titles truncate instead of pushing buttons out of view, and narrow windows drop the secondary columns rather than overlap them. Layout was checked against captured frames of the running app over a real library. Keyboard: a global shortcut map now covers play/pause, stop, seek, previous/next, volume, search focus, Up Next, and Escape (`src/shortcuts.rs`, documented in the README table); it stands aside while a text field has focus, and Cover Flow keeps the arrows while it is open. The transport buttons and the volume slider name their key in the tooltip, and the top bar's "?" button or the "?" key opens a window listing the map. Not covered: per-section navigation keys. Remaining: OS locale detection, a language picker, and a screen-reader pass.
- [ ] Validate performance with large libraries and improve indexing/search as needed.
  - Library lists are virtualized: a frame builds only the rows inside the viewport instead of every file in a section, and audio duration is read lazily and cached per file for the session.
  - Search and sort run against cached per-file keys (file name plus title, artist, and album overrides) that are rebuilt only when the library contents, the overrides, or the selected section change; typing no longer re-lowercases every path on every frame.
  - Shortcut and playlist views resolve paths through a library-wide path set and a path → section position map instead of scanning each list per row, and Recently Added is capped at the 100 most recent music files with its modification-time scan repeated only when the library changes.
  - Verified by unit tests (cache reuse, search, case-insensitive sort, stale-entry filtering, caps) and a headless egui render test asserting that a 2,000-file list builds only the visible rows. The release-mode scaling check (`cargo test --release -- --ignored`) indexes 50,000 rows in ~54 ms and costs ~1.6 ms per frame when the search query changes every frame, measured on one Linux dev machine.
  - Search and sort also cover embedded tags (title, artist, album, genre, year, track number), gathered by a background pass that reports "Reading tags... n of m" in the top bar and folds results into the lists in throttled batches, so a large first run never blocks the interface. Verified with a threaded test that watches rows change from file names to tag titles.
  - The album and artist groupings behind those views are cached beside the row list and rebuilt only when rows change, so browsing costs nothing per frame: the scaling check groups 50,000 rows into 500 albums in ~7 ms and 100 artists in ~0.06 ms.
  - Remaining: profiling against real user libraries with artwork and long playlists on macOS and Windows, and tag coverage for video containers (movies and TV shows still list file names).
- [ ] Document supported formats, known limitations, and troubleshooting.

**Milestone:** A polished day-to-day media browsing and playback experience.

## Phase 3: Playlists and library care

- [ ] Support **smart playlists** built from user-defined rules (for example, genre, rating, date added, or play count), with predictable updates as library items change.
- [ ] Add library health tools to identify missing files, duplicates, and incomplete metadata; provide review and confirmation before applying fixes.
- [ ] Add playlist and metadata import/export in documented, portable formats where practical.

**Milestone:** Users can organize collections flexibly and maintain them without risking unintended changes.

## Phase 4: Audiophile library and playback

- [ ] Document supported lossless and high-resolution audio formats, sample rates, bit depths, and metadata/tagging limitations.
- [ ] Display audio properties (codec, lossless/lossy status, sample rate, bit depth, channel count, and bitrate) and make them searchable/filterable.
- [ ] Provide optional **bit-perfect playback** where the operating system, audio device, and output backend support it; clearly indicate when system mixing, resampling, or other processing prevents bit-perfect output.
- [ ] Offer configurable output device selection and sample-rate handling, with safe fallbacks and transparent status rather than claiming unsupported exclusive-mode behavior.
- [ ] Add optional ReplayGain/R128 track and album loudness analysis/playback normalization, disabled or configurable by the listener and without altering source files.
- [ ] Support gapless playback and configurable crossfade behavior, ensuring gapless mode does not introduce a crossfade.
- [ ] Add a configurable **10-band equalizer** for music playback, with per-band controls, a flat/reset option, and saved presets; make it clear when EQ processing is enabled since it affects bit-perfect output.
- [ ] Provide a waveform/spectrum visualizer as an optional, non-invasive display feature.

**Milestone:** Listeners can understand their files and configure high-quality playback with honest, device-dependent capability reporting.

## Phase 5: Device syncing foundation

- [ ] Define a device capability model and a safe sync workflow.
- [ ] Detect and identify supported devices, showing connection and storage status.
- [ ] Preview sync changes before applying them; handle insufficient space and interruptions.
- [ ] Keep device changes separate from the source library and avoid deleting device content unexpectedly.
- [ ] Add sync profiles so users can choose playlists and media types to sync; show an estimate/preview of required space and proposed changes.
- [ ] Add sync logs, recovery guidance, and tests using simulated devices.

**Milestone:** A reliable, transparent sync engine with a tested device abstraction.

## Phase 6: iPod and Rockbox support

- [ ] Research and document supported iPod models, connection modes, and limitations.
- [ ] Implement and test iPod syncing, including playlists and artwork where supported.
- [ ] Research Rockbox-compatible device and database workflows.
- [ ] Implement Rockbox syncing, including playlists and metadata where supported.
- [ ] Publish a compatibility matrix and device-specific troubleshooting guide.

**Milestone:** Users can sync to explicitly documented iPod and Rockbox configurations.

## Phase 7: Expand and mature

- [ ] Improve podcast workflows, such as episode status and organization, based on user needs.
- [ ] Consider additional metadata providers, subtitle/artwork support, and portable players.
- [ ] Add migration tools for common library formats where practical.
- [ ] Establish release automation, platform packaging, and a stable support process.
- [ ] Prioritize features from user feedback and maintain the compatibility matrix.

**Milestone:** A stable, maintainable project with a clear release and support lifecycle.

## Out of scope until explicitly planned

Cloud accounts, streaming services, remote hosting, and automatic destructive library/device cleanup are not promised by this roadmap. Any such capability should be evaluated separately, with privacy, security, and data-loss risks documented first.

## How to contribute

Open an issue to discuss a feature, platform, format, or device before beginning substantial implementation. Bug reports should include the application version, operating system, relevant media/device details, and steps to reproduce, without sharing private media or personal data.
