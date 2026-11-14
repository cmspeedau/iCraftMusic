use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::AppSink;
use gstreamer_video::VideoInfo;

pub struct VideoPlayer {
    playbin: Option<gst::Element>,
    appsink: Option<AppSink>,
    texture: Option<TextureHandle>,
    position: Duration,
    duration: Option<Duration>,
    playing: bool,
    error: Option<String>,
    path: Option<PathBuf>,
}

impl Default for VideoPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoPlayer {
    pub fn new() -> Self {
        let _ = gst::init();
        Self {
            playbin: None,
            appsink: None,
            texture: None,
            position: Duration::ZERO,
            duration: None,
            playing: false,
            error: None,
            path: None,
        }
    }

    pub fn play_file(&mut self, path: PathBuf, ctx: &egui::Context) -> Result<(), String> {
        self.stop();
        let uri = gst::glib::filename_to_uri(&path, None)
            .map_err(|e| e.to_string())?
            .to_string();

        let playbin = gst::ElementFactory::make("playbin")
            .property("uri", &uri)
            .build()
            .map_err(|e| format!("Could not create playbin: {e}"))?;

        let appsink = AppSink::builder()
            .caps(
                &gst::Caps::builder("video/x-raw")
                    .field("format", "RGB")
                    .build(),
            )
            .max_buffers(2)
            .drop(true)
            .build();
        appsink.set_wait_on_eos(false);
        playbin.set_property("video-sink", &appsink);

        playbin
            .set_state(gst::State::Playing)
            .map_err(|e| format!("Could not start playback: {e}"))?;

        self.playbin = Some(playbin);
        self.appsink = Some(appsink);
        self.path = Some(path);
        self.playing = true;
        self.error = None;
        self.duration = None;
        self.position = Duration::ZERO;

        // Force a repaint so the first frame is requested.
        ctx.request_repaint();
        Ok(())
    }

    pub fn update(&mut self, ctx: &egui::Context) {
        // Drain bus messages.
        if let Some(pb) = &self.playbin {
            if let Some(bus) = pb.bus() {
                while let Some(msg) = bus.pop() {
                    use gst::MessageView;
                    match msg.view() {
                        MessageView::Error(e) => {
                            self.error = Some(e.error().to_string());
                            self.playing = false;
                        }
                        MessageView::Eos(_) => {
                            self.playing = false;
                        }
                        _ => {}
                    }
                }
            }
        }

        // Pull the latest video frame.
        if let Some(sink) = &self.appsink {
            let mut last = None;
            while let Some(sample) = sink.try_pull_sample(gst::ClockTime::ZERO) {
                last = Some(sample);
            }
            if let Some(sample) = last {
                if let Some(buffer) = sample.buffer() {
                    if let Ok(map) = buffer.map_readable() {
                        if let Some(caps) = sample.caps() {
                            if let Ok(info) = VideoInfo::from_caps(caps) {
                                let w = info.width() as usize;
                                let h = info.height() as usize;
                                if w > 0 && h > 0 && map.as_slice().len() >= w * h * 3 {
                                    let image =
                                        ColorImage::from_rgb([w, h], &map.as_slice()[..w * h * 3]);
                                    match &mut self.texture {
                                        Some(tex) => tex.set(image, TextureOptions::default()),
                                        None => {
                                            self.texture = Some(ctx.load_texture(
                                                "video-frame",
                                                image,
                                                TextureOptions::default(),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Query position and duration.
        if let Some(pb) = &self.playbin {
            if let Some(pos) = pb.query_position::<gst::ClockTime>() {
                self.position = Duration::from_nanos(pos.nseconds());
            }
            if self.duration.is_none() {
                if let Some(dur) = pb.query_duration::<gst::ClockTime>() {
                    self.duration = Some(Duration::from_nanos(dur.nseconds()));
                }
            }
        }

        if self.playing {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    pub fn toggle(&mut self) {
        if let Some(pb) = &self.playbin {
            if self.playing {
                let _ = pb.set_state(gst::State::Paused);
                self.playing = false;
            } else {
                let _ = pb.set_state(gst::State::Playing);
                self.playing = true;
            }
        }
    }

    pub fn seek(&mut self, position: Duration) {
        if let Some(pb) = &self.playbin {
            let target = gst::ClockTime::from_nseconds(position.as_nanos() as u64);
            let _ = pb.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, target);
            self.position = position;
        }
    }

    pub fn stop(&mut self) {
        if let Some(pb) = self.playbin.take() {
            let _ = pb.set_state(gst::State::Null);
        }
        self.appsink = None;
        self.playing = false;
        self.position = Duration::ZERO;
        self.duration = None;
        self.error = None;
        self.path = None;
        // Keep texture so the last frame stays visible? Drop it to free memory.
        self.texture = None;
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn position(&self) -> Duration {
        self.position
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }
}
