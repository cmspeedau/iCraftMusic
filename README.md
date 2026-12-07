# iCraftMusic

A sleek, modern media manager for your personal collection of music, movies, TV shows, and podcasts, with syncing support for iPod and Rockbox devices.

## Vision

Bring the familiar, all-in-one library experience of iTunes up to date. iCraftMusic organizes your music, movies, TV shows, and podcasts in one application, with clear media-specific views, polished browsing, and straightforward device syncing, without losing sight of your personal collection.

## Experience

- **One library, tailored views:** Browse each media type in the way that suits it, while keeping everything together in a single application.
- **Familiar organization:** Find your way around a collection with library sections, metadata, artwork, playlists, and search.
- **Modern feel:** Reimagine the convenience of iTunes with a clean, responsive interface designed for today’s devices and large libraries.
- **Your media, your devices:** Manage a local collection and take favorites with you using iPod and Rockbox-compatible players.

## Technology direction

The application will be written in **Rust**, with **egui** for the UI library and **eframe** as the application framework.

## Planned capabilities

- Organize and browse music, movies, TV shows, and podcasts.
- Import local media and keep titles, artwork, playlists, and library details tidy.
- Sync to supported iPod and Rockbox devices.
- Package desktop releases for **macOS**, **Windows**, and **Linux**. Linux releases are planned as **AppImage** downloads, with **zsync** metadata to support incremental updates.

## Project status

The initial Rust/egui/eframe desktop shell is implemented, with navigation for the four planned media sections and a music playback prototype with an Up Next queue. Users can add files or folders for music, movies, TV shows, and podcasts; reorder/remove queued items; and play, pause, stop, seek, adjust volume, or skip audio. Drag-and-drop of files and folders is supported and targets the currently selected section. The library and queue are persisted to the platform config directory between sessions, and a backup can be written on demand. Audio metadata (duration, sample rate, channels, codec) and embedded tags (title, artist, album, genre, year, track number) are read via Symphonia, with library overrides taking precedence over file tags and file tags over file names. Tags and embedded pictures are gathered by background passes that report progress in the top bar, so a first run over a large library stays responsive; tag and artwork extraction are verified against a real FLAC collection, while other containers (MP3, M4A, Ogg) still need confirmation against real files. Importing files does not move or modify them. Folders are tracked as scan roots and can be refreshed with progress reporting. Metadata display and library-only metadata editing are implemented, and album artwork is read and displayed for music (the picture embedded in a track, otherwise a `cover`/`folder`/`front`/`album` image in the album folder) — decoded on a background thread into cached 256px thumbnails and never written back into media files. Artwork editing, artwork for movies and TV shows (whose tags are not read), video playback on macOS and Windows, and device integration are not implemented yet. Video playback is implemented on Linux via an embedded GStreamer surface (GPU/iGPU preferred, CPU fallback), but **it has never been verified to run**: the GStreamer install on the development machine has H.264 decoders yet no MP4/MKV/WAV demuxer (`qtdemux`, `matroskademux` and `avdemux_mp4` are all absent), so `playbin` reports "Your GStreamer installation is missing a plug-in" for every container tried, including a video-only H.264 file. Treat Linux video playback as unverified until it is exercised on a machine with the full plugin set; the app now says so under the error. Decoder features are enabled for MP3, FLAC, WAV/PCM, Ogg/Vorbis, and MP4/AAC; actual file and platform compatibility remains to be tested. Large libraries stay responsive by building only the rows inside the list viewport and by caching search, sort, lookup, album-grouping, and artist-grouping keys until the library changes; Recently Added shows the 100 most recent music files, and the music section switches between Tracks, Albums, Artists, and Cover Flow — albums group by album and artist with tagged track-number order and one-click album playback, the artist view drills from artist to album to tracks, and Cover Flow centres one album with its neighbours either side, moved by the arrow keys, Enter, Escape, or a click on a side cover. See [ROADMAP.md](ROADMAP.md) and [PRODUCT-TECHNICAL-PLAN.md](PRODUCT-TECHNICAL-PLAN.md) for scope and verification status. Packaging targets above describe intended release formats; release automation and update behavior have not yet been implemented.

Run the desktop application with `cargo run`.

### Checking the interface

List layout is worth looking at, not just testing: a virtualized row grid breaks
silently when a widget grows past its allotted height. On a Wayland session the app's
window is not reachable through X11 grabbing, so either ask the compositor for it —
KWin exposes `org.kde.KWin.ScreenShot2` `CaptureActiveWindow`, which writes raw pixels
into a pipe you pass it — or run the app on its X11 backend by clearing
`WAYLAND_DISPLAY` and read the window with `XGetImage`.

`ICRAFTMUSIC_VIEW=tracks|albums|artists` starts the music section in a chosen view so a
screenshot run can reach the grouped views without needing to click. It is a
verification aid only; nothing else about startup reads the environment.

## Keyboard shortcuts

Shortcuts work whenever no text field has focus, so typing is never captured. The
Cover Flow view owns the left and right arrows while it is open, and Escape leaves
the search field, then closes the Up Next or shortcut window. The map is also
available in the app: press `?` or use the `?` button in the top bar.

On layouts where `?` shares the `/` key, Shift decides which one fires: `/` focuses
search and `?` opens the list.

| Key | Action |
| --- | --- |
| Space | Play or pause |
| Backspace | Stop |
| Left / Right | Seek five seconds back or forward |
| Ctrl or Cmd + Left / Right | Previous or next track |
| Up / Down | Volume down or up |
| / | Focus the search field |
| U | Show or hide Up Next |
| ? | Show or hide the shortcut list |
| Escape | Leave the search field or close an overlay |

The map lives in `src/shortcuts.rs`, with the table above mirrored in `DOCUMENTED` and
kept in step by a test.

## Contributing

Ideas, issue reports, and contributions are welcome. Please open an issue to discuss significant changes before starting implementation.
