//! Optional tuning captures: periodic JPEG screenshots plus a JSONL log of every
//! OCR observation and detector signal. `hud-replay` re-runs detection over
//! these so the HUD profile can be tuned offline against real matches.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use windows_capture::encoder::{ImageEncoder, ImageEncoderPixelFormat, ImageFormat};

use crate::ocr::Image;
use crate::types::{Observation, Signal};

pub struct Diagnostics {
    dir: PathBuf,
    layout: Option<crate::layout::HudLayout>,
    obs: Option<BufWriter<File>>,
    sig: Option<BufWriter<File>>,
    last_shot_ms: i64,
    pub shot_interval_ms: i64,
    encoder: Option<ImageEncoder>,
}

#[derive(Serialize)]
struct SigLine<'a> {
    #[serde(flatten)]
    sig: &'a Signal,
}

impl Diagnostics {
    pub fn new(root: &Path) -> Self {
        let dir = root.join(chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string());
        Self { dir, obs: None, sig: None, last_shot_ms: 0, shot_interval_ms: 2_000, encoder: None, layout: None }
    }

    fn ensure(&mut self) -> std::io::Result<()> {
        if self.obs.is_none() {
            fs::create_dir_all(self.dir.join("frames"))?;
            let open = |n: &str| OpenOptions::new().create(true).append(true).open(self.dir.join(n)).map(BufWriter::new);
            self.obs = Some(open("observations.jsonl")?);
            self.sig = Some(open("signals.jsonl")?);
        }
        Ok(())
    }

    pub fn log_observation(&mut self, o: &Observation) {
        if self.ensure().is_ok() {
            if let Some(w) = self.obs.as_mut() {
                let _ = serde_json::to_writer(&mut *w, o);
                let _ = w.write_all(b"\n");
            }
        }
    }

    pub fn log_signal(&mut self, s: &Signal) {
        if self.ensure().is_ok() {
            if let Some(w) = self.sig.as_mut() {
                let _ = serde_json::to_writer(&mut *w, &SigLine { sig: s });
                let _ = w.write_all(b"\n");
                let _ = w.flush();
            }
        }
    }

    /// The game's screen layout, kept beside the frames (saved as captured)
    /// so they can be read again the same way.
    pub fn note_layout(&mut self, l: &crate::layout::HudLayout) {
        if self.layout.as_ref() == Some(l) || self.ensure().is_err() {
            return;
        }
        if let Ok(j) = serde_json::to_string_pretty(l) {
            let _ = fs::write(self.dir.join("layout.json"), j);
        }
        self.layout = Some(*l);
    }

    /// Save a frame if the interval elapsed, or always when `force`.
    /// `slow`: outside recording (menus, pre-game screens) shots are sparser.
    pub fn maybe_save_frame(&mut self, t_ms: i64, img: &Image, force: bool, slow: bool) {
        let every = if slow { self.shot_interval_ms * 2 } else { self.shot_interval_ms };
        if !force && t_ms - self.last_shot_ms < every {
            return;
        }
        if self.ensure().is_err() {
            return;
        }
        self.last_shot_ms = t_ms;
        if self.encoder.is_none() {
            self.encoder = ImageEncoder::new(ImageFormat::Jpeg, ImageEncoderPixelFormat::Bgra8).ok();
        }
        if let Some(enc) = &self.encoder {
            if let Ok(bytes) = enc.encode(&img.bgra, img.width, img.height) {
                let _ = fs::write(self.dir.join("frames").join(format!("{t_ms}.jpg")), bytes);
            }
        }
    }

    pub fn flush(&mut self) {
        if let Some(w) = self.obs.as_mut() {
            let _ = w.flush();
        }
        if let Some(w) = self.sig.as_mut() {
            let _ = w.flush();
        }
    }
}

/// Delete the oldest diagnostics folders until under `cap_bytes`.
pub fn prune(root: &Path, cap_bytes: u64) {
    let Ok(rd) = fs::read_dir(root) else { return };
    let mut dirs: Vec<(PathBuf, u64)> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let p = e.path();
            let size = dir_size(&p);
            (p, size)
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0)); // names are timestamps -> oldest first
    let mut total: u64 = dirs.iter().map(|d| d.1).sum();
    for (p, s) in dirs {
        if total <= cap_bytes {
            break;
        }
        let _ = fs::remove_dir_all(&p);
        total = total.saturating_sub(s);
    }
}

fn dir_size(p: &Path) -> u64 {
    let mut n = 0;
    if let Ok(rd) = fs::read_dir(p) {
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                n += dir_size(&path);
            } else if let Ok(m) = e.metadata() {
                n += m.len();
            }
        }
    }
    n
}
