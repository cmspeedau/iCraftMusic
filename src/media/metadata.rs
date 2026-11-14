#![allow(dead_code)]

use std::{fs::File, path::Path, time::Duration};

use symphonia::core::{
    formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint,
};

#[derive(Debug, Clone, PartialEq)]
pub struct TrackMetadata {
    pub duration: Option<Duration>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub codec: Option<String>,
}

impl TrackMetadata {
    pub fn empty() -> Self {
        Self {
            duration: None,
            sample_rate: None,
            channels: None,
            codec: None,
        }
    }
}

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

    let format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "No audio track found".to_string())?;

    let codec = Some(format!("{:?}", track.codec_params.codec));
    let sample_rate = track.codec_params.sample_rate;
    let channels = track.codec_params.channels.map(|c| c.count() as u16);

    // Try to get duration from codec params or format
    let duration = track.codec_params.n_frames.and_then(|frames| {
        track
            .codec_params
            .sample_rate
            .map(|rate| Duration::from_secs_f64(frames as f64 / rate as f64))
    });

    Ok(TrackMetadata {
        duration,
        sample_rate,
        channels,
        codec,
    })
}

#[cfg(test)]
mod tests {
    use super::TrackMetadata;

    #[test]
    fn empty_metadata_has_no_values() {
        let meta = TrackMetadata::empty();
        assert!(meta.duration.is_none());
        assert!(meta.sample_rate.is_none());
        assert!(meta.channels.is_none());
        assert!(meta.codec.is_none());
    }

    #[test]
    fn read_metadata_fails_for_missing_file() {
        let result = super::read_metadata(std::path::Path::new("/nonexistent/file.mp3"));
        assert!(result.is_err());
    }

    #[test]
    fn read_metadata_fails_for_unsupported_file() {
        // Create a temp text file
        let dir = std::env::temp_dir();
        let path = dir.join("test_not_audio.txt");
        std::fs::write(&path, "this is not audio").unwrap();
        let result = super::read_metadata(&path);
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }

    #[test]
    fn read_metadata_reads_wav_duration() {
        use std::io::Write;
        let dir = std::env::temp_dir();
        let path = dir.join("test_tone.wav");
        let sample_rate: u32 = 8000;
        let num_samples: u32 = sample_rate; // 1 second
        let bits_per_sample: u16 = 16;
        let num_channels: u16 = 1;
        let byte_rate = sample_rate * num_channels as u32 * bits_per_sample as u32 / 8;
        let block_align = num_channels * bits_per_sample / 8;
        let data_size = num_samples * num_channels as u32 * bits_per_sample as u32 / 8;

        let mut file = std::fs::File::create(&path).unwrap();
        // RIFF header
        file.write_all(b"RIFF").unwrap();
        file.write_all(&(36 + data_size).to_le_bytes()).unwrap();
        file.write_all(b"WAVE").unwrap();
        file.write_all(b"fmt ").unwrap();
        file.write_all(&16u32.to_le_bytes()).unwrap();
        file.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        file.write_all(&num_channels.to_le_bytes()).unwrap();
        file.write_all(&sample_rate.to_le_bytes()).unwrap();
        file.write_all(&byte_rate.to_le_bytes()).unwrap();
        file.write_all(&block_align.to_le_bytes()).unwrap();
        file.write_all(&bits_per_sample.to_le_bytes()).unwrap();
        file.write_all(b"data").unwrap();
        file.write_all(&data_size.to_le_bytes()).unwrap();
        // silence samples
        file.write_all(&vec![0u8; data_size as usize]).unwrap();
        file.flush().unwrap();

        let result = super::read_metadata(&path);
        let _ = std::fs::remove_file(&path);
        assert!(result.is_ok(), "read_metadata failed: {:?}", result.err());
        let meta = result.unwrap();
        assert_eq!(meta.sample_rate, Some(sample_rate));
        assert_eq!(meta.channels, Some(num_channels));
        // duration should be approximately 1 second
        let dur = meta.duration.unwrap();
        assert!(
            dur.as_secs_f64() > 0.9 && dur.as_secs_f64() < 1.1,
            "duration was {:?}",
            dur
        );
    }

    #[test]
    fn read_metadata_fails_for_empty_file() {
        let dir = std::env::temp_dir();
        let path = dir.join("test_empty.wav");
        std::fs::write(&path, b"").unwrap();
        let result = super::read_metadata(&path);
        let _ = std::fs::remove_file(&path);
        assert!(result.is_err());
    }
}
