//! Album artwork: where a cover comes from and how it becomes a small image.
//!
//! Covers are read only for what the interface actually shows and decoded to a
//! thumbnail, because a library can hold tens of thousands of files with
//! multi-megabyte scans inside them.

use std::collections::VecDeque;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use symphonia::core::{
    formats::FormatOptions,
    io::MediaSourceStream,
    meta::{MetadataOptions, MetadataRevision, StandardVisualKey},
    probe::Hint,
};

/// Sidecar image names checked inside an album folder, most common first.
pub const SIDECAR_NAMES: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "front.jpg",
    "front.png",
    "album.jpg",
    "album.png",
];

/// Folder names that still count as artwork when no known name is present.
const SIDECAR_STEMS: &[&str] = &[
    "cover", "folder", "front", "album", "art", "artwork", "tile",
];

/// Longest side of a decoded thumbnail.
pub const THUMBNAIL_MAX_PX: u32 = 256;

/// Largest encoded image that will be decoded, so a stray scan cannot stall a frame.
pub const MAX_ENCODED_BYTES: u64 = 16 * 1024 * 1024;

/// A decoded, resized image ready for an egui texture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Where a cover can be read from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ArtSource {
    /// Picture embedded in this audio file.
    Embedded(PathBuf),
    /// Image file beside the audio files.
    File(PathBuf),
}

impl ArtSource {
    pub fn load(&self) -> Option<Vec<u8>> {
        match self {
            Self::Embedded(path) => embedded(path),
            Self::File(path) => read_sidecar(path),
        }
    }
}

/// Work shared with the artwork worker thread.
#[derive(Default)]
pub struct ArtworkQueue {
    pub jobs: VecDeque<ArtSource>,
    pub done: VecDeque<(ArtSource, Option<Thumbnail>)>,
}

pub type SharedArtworkQueue = Arc<Mutex<ArtworkQueue>>;

/// How long the worker waits between checks of the queue.
const WORKER_POLL: Duration = Duration::from_millis(50);

/// Decode requested covers until the process ends. Covers are only requested for rows the
/// user can see, so the queue is small and the thread is idle most of the time.
pub fn serve_artwork(queue: SharedArtworkQueue) {
    loop {
        let job = queue
            .lock()
            .ok()
            .and_then(|mut queue| queue.jobs.pop_front());
        match job {
            Some(source) => {
                let cover = source.load().as_deref().and_then(thumbnail);
                if let Ok(mut queue) = queue.lock() {
                    queue.done.push_back((source, cover));
                }
            }
            None => std::thread::sleep(WORKER_POLL),
        }
    }
}

/// Find the cover image stored next to an album's tracks.
pub fn sidecar_in(dir: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<(u8, String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let lower = name.to_lowercase();
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_lowercase();
        if !matches!(extension.as_str(), "jpg" | "jpeg" | "png") {
            continue;
        }
        // Known names win in list order, then recognisable stems, and unknown images are
        // left alone so a scanned lyric sheet is not mistaken for a cover.
        let rank = SIDECAR_NAMES
            .iter()
            .position(|wanted| *wanted == lower)
            .map(|position| position as u8)
            .or_else(|| {
                let stem = lower.trim_end_matches(|character: char| character != '.');
                SIDECAR_STEMS
                    .iter()
                    .position(|wanted| stem.starts_with(wanted))
                    .map(|_| 100)
            });
        let Some(rank) = rank else {
            continue;
        };
        candidates.push((rank, lower, path));
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    candidates.into_iter().next().map(|(_, _, path)| path)
}

/// Read a sidecar file, refusing anything implausibly large.
pub fn read_sidecar(path: &Path) -> Option<Vec<u8>> {
    let size = fs::metadata(path).ok()?.len();
    if size == 0 || size > MAX_ENCODED_BYTES {
        return None;
    }
    fs::read(path).ok()
}

/// The picture embedded in an audio file, preferring the front cover.
pub fn embedded(path: &Path) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
        hint.with_extension(extension);
    }

    let format_opts = FormatOptions::default();
    let metadata_opts = MetadataOptions::default();
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &format_opts, &metadata_opts)
        .ok()?;

    let mut best: Option<(u8, Vec<u8>)> = None;
    if let Some(mut log) = probed.metadata.into_inner() {
        let view = log.metadata();
        if let Some(revision) = view.current() {
            prefer_visual(revision, &mut best);
        }
    }
    let mut format = probed.format;
    let view = format.metadata();
    if let Some(revision) = view.current() {
        prefer_visual(revision, &mut best);
    }

    best.map(|(_, data)| data)
}

/// Front covers win over other pictures, and logos or icons lose to both.
fn prefer_visual(revision: &MetadataRevision, best: &mut Option<(u8, Vec<u8>)>) {
    for visual in revision.visuals() {
        if visual.data.is_empty() {
            continue;
        }
        let rank = match visual.usage {
            Some(StandardVisualKey::FrontCover) => 0,
            Some(
                StandardVisualKey::FileIcon
                | StandardVisualKey::OtherIcon
                | StandardVisualKey::BandArtistLogo
                | StandardVisualKey::PublisherStudioLogo,
            ) => 3,
            _ => 1,
        };
        if best.as_ref().is_none_or(|(current, _)| *current > rank) {
            *best = Some((rank, visual.data.to_vec()));
        }
    }
}

/// Decode and shrink artwork bytes. Anything unsupported or oversized fails quietly so
/// the caller can fall through to the next source.
pub fn thumbnail(bytes: &[u8]) -> Option<Thumbnail> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_ENCODED_BYTES {
        return None;
    }
    let reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let image = reader.decode().ok()?;
    // `thumbnail` scales up as well as down, which would turn a 40px icon into a blurry
    // 256px texture, so small images are kept as they are.
    let image = if image.width() <= THUMBNAIL_MAX_PX && image.height() <= THUMBNAIL_MAX_PX {
        image
    } else {
        image.thumbnail(THUMBNAIL_MAX_PX, THUMBNAIL_MAX_PX)
    };
    let image = image.to_rgba8();
    let (width, height) = image.dimensions();
    Some(Thumbnail {
        width: width as usize,
        height: height as usize,
        rgba: image.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny lossless PNG, so the test does not depend on a bundled sample.
    fn png(path: &Path, red: bool) {
        let (r, g, b) = if red { (255, 0, 0) } else { (0, 0, 255) };
        let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([r, g, b, 255]));
        image
            .save_with_format(path, image::ImageFormat::Png)
            .unwrap();
    }

    #[test]
    fn known_cover_names_win_in_order() {
        let dir = tempfile::tempdir().unwrap();
        png(&dir.path().join("folder.jpg"), false);
        png(&dir.path().join("cover.png"), false);
        assert_eq!(sidecar_in(dir.path()), Some(dir.path().join("cover.png")));
    }

    #[test]
    fn names_are_matched_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        png(&dir.path().join("COVER.JPG"), false);
        assert_eq!(sidecar_in(dir.path()), Some(dir.path().join("COVER.JPG")));
    }

    #[test]
    fn unrelated_images_are_not_taken_for_covers() {
        let dir = tempfile::tempdir().unwrap();
        png(&dir.path().join("lyrics-page.png"), false);
        png(&dir.path().join("notes.jpg"), false);
        assert_eq!(sidecar_in(dir.path()), None);
    }

    #[test]
    fn stem_matches_are_accepted() {
        let dir = tempfile::tempdir().unwrap();
        png(&dir.path().join("cover-art.jpg"), false);
        assert!(sidecar_in(dir.path()).is_some());
    }

    #[test]
    fn non_images_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("cover.txt"), b"not an image").unwrap();
        assert_eq!(sidecar_in(dir.path()), None);
    }

    #[test]
    fn empty_sidecar_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.jpg");
        fs::write(&path, b"").unwrap();
        assert_eq!(read_sidecar(&path), None);
    }

    #[test]
    fn thumbnails_decode_and_shrink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.png");
        let image = image::RgbaImage::from_pixel(900, 600, image::Rgba([10, 200, 30, 255]));
        image.save(&path).unwrap();
        let bytes = read_sidecar(&path).expect("sidecar should be readable");

        let thumb = thumbnail(&bytes).expect("png should decode");
        assert!(thumb.width <= THUMBNAIL_MAX_PX as usize);
        assert!(thumb.height <= THUMBNAIL_MAX_PX as usize);
        assert_eq!(thumb.rgba.len(), thumb.width * thumb.height * 4);
    }

    #[test]
    fn small_images_are_not_scaled_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("small.png");
        png(&path, true);

        let thumb = thumbnail(&fs::read(&path).unwrap()).unwrap();
        assert_eq!([thumb.width, thumb.height], [2, 2]);
    }

    #[test]
    fn junk_bytes_do_not_decode() {
        assert!(thumbnail(b"not an image at all").is_none());
        assert!(thumbnail(&[]).is_none());
    }

    #[test]
    fn embedded_artwork_needs_a_real_file() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope.flac");
        assert_eq!(embedded(&missing), None);
        let not_audio = dir.path().join("notes.txt");
        fs::write(&not_audio, b"hello").unwrap();
        assert_eq!(embedded(&not_audio), None);
    }
}
