#![allow(dead_code)]

use std::{
    collections::VecDeque,
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use symphonia::core::{
    formats::FormatOptions,
    io::MediaSourceStream,
    meta::{MetadataOptions, MetadataRevision, StandardTagKey, Value},
    probe::Hint,
};

/// Tag values stored inside the file. Library overrides shadow them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u32>,
    /// Position on its album, used to order tracks inside an album.
    pub track: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMetadata {
    pub duration: Option<Duration>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub codec: Option<String>,
    pub tags: FileTags,
    /// The file carries an embedded picture. Only presence is recorded here; the bytes are
    /// read on demand so a large library does not hold every cover in memory.
    pub artwork: bool,
}

impl TrackMetadata {
    pub fn empty() -> Self {
        Self::default()
    }
}

/// Progress and results of a metadata pass over the library, shared with the UI thread.
#[derive(Debug, Default)]
pub struct MetadataIndex {
    pub running: bool,
    pub total: usize,
    pub indexed: usize,
    /// Files whose metadata was read since the last collection, including failures.
    pub results: VecDeque<(PathBuf, Option<TrackMetadata>)>,
}

pub type SharedMetadataIndex = Arc<Mutex<MetadataIndex>>;

pub fn read_metadata(path: &Path) -> Result<TrackMetadata, String> {
    let file = File::open(path).map_err(|error| format!("Could not open file: {error}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|ext| ext.to_str()) {
        hint.with_extension(extension);
    }

    let format_opts = FormatOptions::default();
    let metadata_opts = MetadataOptions::default();

    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &format_opts, &metadata_opts)
        .map_err(|error| format!("Could not probe format: {error}"))?;

    let mut metadata = TrackMetadata::empty();

    // Tags kept ahead of the container, such as an ID3v2 block in front of an MP3,
    // are only reachable through the probe result.
    if let Some(mut log) = probed.metadata.into_inner() {
        let view = log.metadata();
        if let Some(revision) = view.current() {
            apply_tags(&mut metadata, revision);
            metadata.artwork |= has_picture(revision);
        }
    }

    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "No audio track found".to_string())?;

    metadata.codec = Some(format!("{:?}", track.codec_params.codec));
    metadata.sample_rate = track.codec_params.sample_rate;
    metadata.channels = track
        .codec_params
        .channels
        .map(|channels| channels.count() as u16);

    metadata.duration = track.codec_params.n_frames.and_then(|frames| {
        track
            .codec_params
            .sample_rate
            .map(|rate| Duration::from_secs_f64(frames as f64 / rate as f64))
    });

    let view = format.metadata();
    if let Some(revision) = view.current() {
        apply_tags(&mut metadata, revision);
        metadata.artwork |= has_picture(revision);
    }

    Ok(metadata)
}

/// A picture block counts as artwork only when it carries bytes.
fn has_picture(revision: &MetadataRevision) -> bool {
    revision
        .visuals()
        .iter()
        .any(|visual| !visual.data.is_empty())
}

/// Copy recognized tags into the metadata, leaving values already found alone so a tag
/// nearer the front of the file wins over a duplicate further in.
fn apply_tags(metadata: &mut TrackMetadata, revision: &MetadataRevision) {
    for tag in revision.tags() {
        let Some(key) = tag.std_key else {
            continue;
        };
        match key {
            StandardTagKey::TrackTitle => set_once(&mut metadata.tags.title, tag_text(&tag.value)),
            StandardTagKey::Artist | StandardTagKey::AlbumArtist => {
                set_once(&mut metadata.tags.artist, tag_text(&tag.value))
            }
            StandardTagKey::Album => set_once(&mut metadata.tags.album, tag_text(&tag.value)),
            StandardTagKey::Genre => set_once(&mut metadata.tags.genre, tag_text(&tag.value)),
            StandardTagKey::Date | StandardTagKey::OriginalDate | StandardTagKey::ReleaseDate => {
                metadata.tags.year = metadata
                    .tags
                    .year
                    .or_else(|| tag_text(&tag.value).and_then(parse_year));
            }
            StandardTagKey::TrackNumber => {
                metadata.tags.track = metadata.tags.track.or_else(|| tag_number(&tag.value));
            }
            _ => {}
        }
    }
}

/// Track positions arrive either as text ("3", or "3/12" where the first number is the
/// track) or as a plain integer depending on the tag format.
fn tag_number(value: &Value) -> Option<u32> {
    match value {
        Value::UnsignedInt(number) => u32::try_from(*number).ok(),
        Value::SignedInt(number) => u32::try_from(*number).ok(),
        Value::String(text) => text
            .split(|character: char| !character.is_ascii_digit())
            .find(|part| !part.is_empty())
            .and_then(|part| part.parse().ok()),
        _ => None,
    }
}

fn set_once(field: &mut Option<String>, text: Option<&str>) {
    let Some(text) = text.map(str::trim) else {
        return;
    };
    if field.is_none() && !text.is_empty() {
        *field = Some(text.to_string());
    }
}

/// Only string tags are interpreted here; numeric and binary values are left alone.
fn tag_text(value: &Value) -> Option<&str> {
    match value {
        Value::String(text) => Some(text),
        _ => None,
    }
}

/// A tag date can be a bare year or a full date; only a four-digit group is trusted.
fn parse_year(text: &str) -> Option<u32> {
    text.split(|character: char| !character.is_ascii_digit())
        .find(|part| part.len() == 4)
        .and_then(|part| part.parse().ok())
}

/// Read metadata for every path, publishing results as they arrive. Call this from a
/// worker thread: a library can hold tens of thousands of files.
pub fn index_metadata(paths: Vec<PathBuf>, index: SharedMetadataIndex) {
    for path in paths {
        let read = read_metadata(&path);
        let mut index = index.lock().unwrap();
        index.results.push_back((path, read.ok()));
        index.indexed += 1;
    }
    index.lock().unwrap().running = false;
}

/// A one second mono 16 bit PCM WAV, optionally carrying a RIFF LIST/INFO block.
#[cfg(test)]
pub(crate) fn write_wav(path: &Path, tags: &[(&str, &str)]) {
    use std::io::Write;

    let sample_rate: u32 = 8_000;
    let samples: u32 = sample_rate;
    let data_size = samples * 2;

    let mut info = Vec::new();
    for (id, value) in tags {
        info.extend_from_slice(id.as_bytes());
        info.extend_from_slice(&(value.len() as u32).to_le_bytes());
        info.extend_from_slice(value.as_bytes());
        if value.len() % 2 == 1 {
            info.push(0);
        }
    }
    let list_size = 4 + info.len() as u32;

    let mut file = File::create(path).unwrap();
    let riff_size = 4 + 8 + 16 + if tags.is_empty() { 0 } else { 8 + list_size } + 8 + data_size;
    file.write_all(b"RIFF").unwrap();
    file.write_all(&riff_size.to_le_bytes()).unwrap();
    file.write_all(b"WAVE").unwrap();
    file.write_all(b"fmt ").unwrap();
    file.write_all(&16u32.to_le_bytes()).unwrap();
    file.write_all(&1u16.to_le_bytes()).unwrap();
    file.write_all(&1u16.to_le_bytes()).unwrap();
    file.write_all(&sample_rate.to_le_bytes()).unwrap();
    file.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
    file.write_all(&2u16.to_le_bytes()).unwrap();
    file.write_all(&16u16.to_le_bytes()).unwrap();
    if !tags.is_empty() {
        file.write_all(b"LIST").unwrap();
        file.write_all(&list_size.to_le_bytes()).unwrap();
        file.write_all(b"INFO").unwrap();
        file.write_all(&info).unwrap();
    }
    file.write_all(b"data").unwrap();
    file.write_all(&data_size.to_le_bytes()).unwrap();
    file.write_all(&vec![0u8; data_size as usize]).unwrap();
    file.flush().unwrap();
}

#[cfg(test)]
mod tests {
    use super::{
        FileTags, MetadataIndex, TrackMetadata, index_metadata, parse_year, read_metadata,
        write_wav,
    };
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
    };

    #[test]
    fn empty_metadata_has_no_values() {
        let meta = TrackMetadata::empty();
        assert!(meta.duration.is_none());
        assert!(meta.sample_rate.is_none());
        assert!(meta.channels.is_none());
        assert!(meta.codec.is_none());
        assert_eq!(meta.tags, FileTags::default());
    }

    #[test]
    fn read_metadata_fails_for_missing_file() {
        let result = read_metadata(std::path::Path::new("/nonexistent/file.mp3"));
        assert!(result.is_err());
    }

    #[test]
    fn read_metadata_fails_for_unsupported_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not_audio.txt");
        fs::write(&path, "this is not audio").unwrap();
        assert!(read_metadata(&path).is_err());
    }

    #[test]
    fn read_metadata_fails_for_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.wav");
        fs::write(&path, b"").unwrap();
        assert!(read_metadata(&path).is_err());
    }

    #[test]
    fn read_metadata_reads_wav_duration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        write_wav(&path, &[]);

        let meta = read_metadata(&path).expect("read_metadata failed");
        assert_eq!(meta.sample_rate, Some(8_000));
        assert_eq!(meta.channels, Some(1));
        let duration = meta.duration.unwrap();
        assert!(
            duration.as_secs_f64() > 0.9 && duration.as_secs_f64() < 1.1,
            "duration was {duration:?}"
        );
        assert_eq!(meta.tags, FileTags::default());
    }

    #[test]
    fn read_metadata_reads_embedded_tags() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tagged.wav");
        write_wav(
            &path,
            &[
                ("INAM", "Tagged Title"),
                ("IART", "Tagged Artist"),
                ("IPRD", "Tagged Album"),
                ("IGNR", "Tagged Genre"),
                ("ICRD", "1988-05-04"),
                ("IPRT", "3/12"),
            ],
        );

        let meta = read_metadata(&path).expect("read_metadata failed");
        assert_eq!(
            meta.tags,
            FileTags {
                title: Some("Tagged Title".to_string()),
                artist: Some("Tagged Artist".to_string()),
                album: Some("Tagged Album".to_string()),
                genre: Some("Tagged Genre".to_string()),
                year: Some(1988),
                track: Some(3),
            }
        );
    }

    #[test]
    fn year_comes_from_a_four_digit_group_only() {
        assert_eq!(parse_year("1988"), Some(1988));
        assert_eq!(parse_year("1988-05-04"), Some(1988));
        assert_eq!(parse_year("05/04/1988"), Some(1988));
        assert_eq!(parse_year("88"), None);
        assert_eq!(parse_year(""), None);
    }

    #[test]
    #[ignore = "manual check against a real library; set ICRAFTMUSIC_SAMPLE_DIR"]
    fn reports_tag_and_artwork_coverage_for_a_real_library() {
        use crate::media::artwork;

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
                        .and_then(|ext| ext.to_str())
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

        let mut read = 0;
        let mut failed = 0;
        let mut titled = 0;
        let mut artist = 0;
        let mut album = 0;
        let mut year = 0;
        let mut track = 0;
        let mut embedded_art = 0;
        let mut sidecar_art = 0;
        let mut decoded = 0;
        let mut decode_failed = 0;
        let mut samples: Vec<(PathBuf, TrackMetadata, Option<usize>)> = Vec::new();

        for path in &files {
            let Ok(metadata) = read_metadata(path) else {
                failed += 1;
                continue;
            };
            read += 1;
            titled += usize::from(metadata.tags.title.is_some());
            artist += usize::from(metadata.tags.artist.is_some());
            album += usize::from(metadata.tags.album.is_some());
            year += usize::from(metadata.tags.year.is_some());
            track += usize::from(metadata.tags.track.is_some());

            let bytes = artwork::embedded(path);
            embedded_art += usize::from(bytes.is_some());
            if artwork::sidecar_in(path.parent().unwrap_or(Path::new("."))).is_some() {
                sidecar_art += 1;
            }
            if let Some(bytes) = &bytes {
                match artwork::thumbnail(bytes) {
                    Some(_) => decoded += 1,
                    None => decode_failed += 1,
                }
            }
            if samples.len() < 3 {
                samples.push((path.clone(), metadata, bytes.map(|bytes| bytes.len())));
            }
        }

        println!("sample root: {}", root.display());
        println!(
            "files {read} read, {failed} unreadable; title {titled}, artist {artist}, \
             album {album}, year {year}, track {track}"
        );
        println!(
            "embedded art {embedded_art}, decoded {decoded}, decode failed {decode_failed}, \
             folder images beside {sidecar_art} files"
        );
        for (path, metadata, bytes) in samples {
            println!(
                "  {}: {:?} / {:?} / {:?} art={bytes:?} duration={:?}",
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("?"),
                metadata.tags.title,
                metadata.tags.artist,
                metadata.tags.album,
                metadata.duration,
            );
        }
        assert!(
            read > 0,
            "no readable audio files found under the sample dir"
        );
    }

    #[test]
    fn index_metadata_publishes_results_and_counts_failures() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good.wav");
        write_wav(&good, &[("INAM", "Good Track")]);
        let missing = dir.path().join("missing.wav");
        let unreadable = dir.path().join("unreadable.wav");
        fs::write(&unreadable, b"not audio").unwrap();

        let index = Arc::new(Mutex::new(MetadataIndex::default()));
        {
            let mut shared = index.lock().unwrap();
            shared.running = true;
            shared.total = 3;
        }
        let paths = vec![good.clone(), missing.clone(), unreadable.clone()];
        index_metadata(paths, index.clone());

        let shared = index.lock().unwrap();
        assert!(!shared.running);
        assert_eq!(shared.indexed, 3);
        assert_eq!(shared.results.len(), 3);
        let titled = shared
            .results
            .iter()
            .find(|(path, _)| path == &good)
            .and_then(|(_, metadata)| metadata.as_ref())
            .expect("the readable file should have metadata");
        assert_eq!(titled.tags.title.as_deref(), Some("Good Track"));
        assert!(
            shared
                .results
                .iter()
                .find(|(path, _)| path == &missing)
                .is_some_and(|(_, metadata)| metadata.is_none())
        );
    }
}
