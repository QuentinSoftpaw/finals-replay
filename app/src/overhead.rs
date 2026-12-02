//! Overhead test: what each part of the app costs the game.
//!
//! The game's own performance overlay (FPS, frame time, CPU and GPU time,
//! along the top edge) is read once a second from a small crop, the same in
//! every stage. The app adds its parts one stage at a time; the difference
//! between neighbouring stages is that part's cost. Stages run up, down and
//! up again so a busy minute of play doesn't land on one stage.

use crate::types::OcrLine;

/// Seconds per stage.
pub const STAGE_MS: i64 = 45_000;
/// Readings this soon after a stage switch are left out (things settle).
pub const SETTLE_MS: i64 = 6_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Capture hook only (plus the overlay reading every stage has).
    Minimal = 1,
    /// + full-frame copies off the GPU, three a second, thrown away.
    Copies = 2,
    /// Recording, no screen reading: "record now, process after the match".
    Record = 3,
    /// Screen reading (OCR), no recording.
    Ocr = 4,
    /// Recording and screen reading: the app as it normally runs.
    Full = 5,
}

impl Stage {
    pub fn from_u8(v: u8) -> Option<Stage> {
        Some(match v {
            1 => Stage::Minimal,
            2 => Stage::Copies,
            3 => Stage::Record,
            4 => Stage::Ocr,
            5 => Stage::Full,
            _ => return None,
        })
    }
    pub fn label(self) -> &'static str {
        match self {
            Stage::Minimal => "capture hook only",
            Stage::Copies => "+ full-frame copies",
            Stage::Record => "recording only (no OCR)",
            Stage::Ocr => "OCR only (no recording)",
            Stage::Full => "recording + OCR (normal app)",
        }
    }
    pub fn grabs_frames(self) -> bool {
        matches!(self, Stage::Copies | Stage::Ocr | Stage::Full)
    }
    pub fn reads_screen(self) -> bool {
        matches!(self, Stage::Ocr | Stage::Full)
    }
    /// Diagnostics cost nothing measurable (first test); kept off throughout.
    pub fn diagnostics(self) -> bool {
        false
    }
    pub fn records(self) -> bool {
        matches!(self, Stage::Record | Stage::Full)
    }
}

const ORDER: [Stage; 15] = {
    use Stage::*;
    [Minimal, Copies, Record, Ocr, Full, Full, Ocr, Record, Copies, Minimal, Minimal, Copies, Record, Ocr, Full]
};

/// One reading of the game's overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub fps: f32,
    pub frame_ms: Option<f32>,
    pub cpu_ms: Option<f32>,
    pub gpu_ms: Option<f32>,
}

/// "FPS 68 | Frame Time (ms) 14.6 | CPU - Game (ms) 13.9 | CPU - Render (ms)
/// | GPU (ms) 5.9 | GPU Utilization 55%", as OCR reads it: labels misread
/// ("Garne", "Frane", "fits)"), decimal points dropped ("164'" for 16.4,
/// "52" for 5.2) and letters for digits ("6B" for 68, "14S" for 14.5).
pub fn parse_overlay(lines: &[OcrLine]) -> Option<Reading> {
    let mut words: Vec<(f32, String)> = lines.iter().flat_map(|l| l.words.iter().map(|w| (w.x, w.text.clone()))).collect();
    words.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let toks: Vec<String> = words.into_iter().map(|w| w.1).collect();
    let up = |i: usize| toks[i].to_ascii_uppercase();
    // Where each field's label starts; a value is never taken past the next one.
    let is_label = |i: usize| {
        let u = up(i);
        ["FP", "FRA", "CPU", "REN", "GPU", "UTI", "I-I"].iter().any(|l| u.starts_with(l)) || ((u.starts_with("GA")) && u.len() <= 6)
    };
    let digits = |t: &str| -> Option<(f32, bool)> {
        if !t.chars().any(|c| c.is_ascii_digit()) {
            return None;
        }
        let fixed: String = t
            .chars()
            .filter_map(|c| match c {
                '0'..='9' | '.' => Some(c),
                'B' => Some('8'),
                'S' | 's' => Some('5'),
                'O' | 'o' => Some('0'),
                'I' | 'l' => Some('1'),
                _ => None,
            })
            .collect();
        let fixed = fixed.trim_matches('.');
        let v: f32 = fixed.parse().ok()?;
        Some((v, fixed.contains('.')))
    };
    let value_after = |i: usize| -> Option<(f32, bool)> {
        (i + 1..toks.len().min(i + 5)).take_while(|&j| !is_label(j)).find_map(|j| digits(&toks[j]))
    };
    let label = |pred: &dyn Fn(&str) -> bool| (0..toks.len()).find(|&i| pred(&up(i)));
    // Milliseconds always show one decimal: put a dropped point back.
    let ms = |v: Option<(f32, bool)>| v.map(|(v, dot)| if dot { v } else { v / 10.0 }).filter(|v| (0.5..=200.0).contains(v));
    let frame_ms = ms(label(&|t| t.starts_with("FRA")).and_then(value_after));
    let cpu_ms = ms(label(&|t| t.starts_with("GA") && t.len() <= 6).and_then(value_after));
    // GPU (ms), not GPU Utilization.
    let gpu_ms = ms((0..toks.len()).find(|&i| up(i).starts_with("GPU") && toks.get(i + 1).is_some_and(|n| !n.to_ascii_uppercase().starts_with("UT"))).and_then(value_after));
    let fps_read = label(&|t| t.starts_with("FP")).and_then(value_after).map(|(v, _)| v).filter(|v| (5.0..=1000.0).contains(v));
    // FPS and frame time describe the same thing: keep them only if they agree.
    // When they disagree one of them is misread, and there's no telling which.
    let fps = match (fps_read, frame_ms) {
        (Some(f), Some(ft)) => (((f - 1000.0 / ft) / f).abs() <= 0.2).then_some(f),
        (None, Some(ft)) => Some((1000.0 / ft).round()),
        (Some(f), None) => Some(f),
        (None, None) => None,
    }
    .filter(|f| (20.0..=400.0).contains(f))?;
    // A part can't take longer than the whole frame.
    let within = |v: Option<f32>| v.filter(|v| frame_ms.is_none_or(|ft| *v <= ft * 1.3));
    Some(Reading { fps, frame_ms, cpu_ms: within(cpu_ms), gpu_ms: within(gpu_ms) })
}

#[derive(Debug, Clone)]
pub struct OverheadTest {
    pub started_ms: i64,
    pub samples: Vec<(Stage, Reading)>,
}

impl OverheadTest {
    pub fn new(now: i64) -> Self {
        Self { started_ms: now, samples: Vec::new() }
    }

    /// The stage at `now`, or None once the test is over.
    pub fn stage_at(&self, now: i64) -> Option<Stage> {
        let i = ((now - self.started_ms).max(0) / STAGE_MS) as usize;
        ORDER.get(i).copied()
    }

    pub fn total_ms() -> i64 {
        STAGE_MS * ORDER.len() as i64
    }

    pub fn add(&mut self, now: i64, r: Reading) {
        let into = (now - self.started_ms).max(0) % STAGE_MS;
        if into < SETTLE_MS {
            return;
        }
        if let Some(s) = self.stage_at(now) {
            self.samples.push((s, r));
        }
    }

    /// Per stage: readings, median FPS, the slow end (10th percentile) and
    /// median frame/CPU/GPU times, with the FPS each stage cost.
    pub fn report(&self) -> String {
        fn pct(v: &mut Vec<f32>, p: f32) -> Option<f32> {
            if v.is_empty() {
                return None;
            }
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            Some(v[((v.len() - 1) as f32 * p).round() as usize])
        }
        let f = |v: Option<f32>| v.map(|x| format!("{x:6.1}")).unwrap_or_else(|| "     -".into());
        let mut out = String::from("Finals Replay overhead test\n\nstage                         reads  FPS med  FPS p10  frame ms  CPU-game ms  GPU ms   cost\n");
        let mut prev: Option<f32> = None;
        for s in [Stage::Minimal, Stage::Copies, Stage::Record, Stage::Ocr, Stage::Full] {
            let pick = |g: &dyn Fn(&Reading) -> Option<f32>| self.samples.iter().filter(|(st, _)| *st == s).filter_map(|(_, r)| g(r)).collect::<Vec<f32>>();
            let mut fps = pick(&|r| Some(r.fps));
            let n = fps.len();
            let med = pct(&mut fps, 0.5);
            let low = pct(&mut fps, 0.1);
            let cost = match (prev, med) {
                (Some(p), Some(m)) => format!("{:+6.1} FPS", m - p),
                _ => String::new(),
            };
            out += &format!(
                "{:<29} {:5}  {}   {}   {}      {}     {}   {}\n",
                s.label(),
                n,
                f(med),
                f(low),
                f(pct(&mut pick(&|r| r.frame_ms), 0.5)),
                f(pct(&mut pick(&|r| r.cpu_ms), 0.5)),
                f(pct(&mut pick(&|r| r.gpu_ms), 0.5)),
                cost
            );
            if s == Stage::Minimal {
                prev = med;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OcrLine, OcrWord};

    fn line(words: &[(&str, f32)]) -> OcrLine {
        OcrLine::from_words(words.iter().map(|(t, x)| OcrWord { text: (*t).into(), x: *x, y: 0.2, w: 0.02, h: 0.5, rgb: None }).collect())
    }

    #[test]
    fn reads_the_overlay_as_ocr_sees_it() {
        // Real reads of a 4x crop of the overlay.
        let l = vec![
            line(&[("FPS", 0.068), ("68", 0.112)]),
            line(&[("Frame", 0.161), ("Time", 0.19), ("tns)", 0.22), ("14.6", 0.28)]),
            line(&[("CPU", 0.34), ("•", 0.36), ("Garne", 0.37), ("trts)", 0.41), ("13.9", 0.463)]),
            line(&[("CPU", 0.522), ("-", 0.54), ("Render", 0.55), ("tns)", 0.6)]),
            line(&[("GPU", 0.714), ("lms)", 0.74), ("5.9", 0.796)]),
            line(&[("GPU", 0.85), ("Utiization", 0.87)]),
        ];
        let r = parse_overlay(&l).unwrap();
        assert_eq!(r, Reading { fps: 68.0, frame_ms: Some(14.6), cpu_ms: Some(13.9), gpu_ms: Some(5.9) });
        // Real misreads: decimal points dropped, letters for digits, a
        // missing FPS number (taken from the frame time instead).
        let toks = |ws: &[&str]| vec![line(&ws.iter().enumerate().map(|(i, t)| (*t, i as f32 * 0.05)).collect::<Vec<_>>())];
        let r = parse_overlay(&toks(&["FPS", "Frarne", "Time", "fits)", "164'", "CPU", "-", "Garne", "Irnsl", "157", "CPU", "Render", "tnsl", "6.8", "GPU", "56", "GPU", "I-Itiitzat•on"])).unwrap();
        assert_eq!(r, Reading { fps: 61.0, frame_ms: Some(16.4), cpu_ms: Some(15.7), gpu_ms: Some(5.6) });
        let r = parse_overlay(&toks(&["FPS", "6B", "Frane", "Tine", "fits)", "14S", "CPU", "•", "Gane", "fits)", "14.0", "CPU", "-", "Render", "fits)", "62", "GPU", "52", "GPU", "Utiization", "56%"])).unwrap();
        assert_eq!(r, Reading { fps: 68.0, frame_ms: Some(14.5), cpu_ms: Some(14.0), gpu_ms: Some(5.2) });
        // No overlay: nothing.
        assert!(parse_overlay(&[line(&[("WINNERS", 0.4)])]).is_none());
    }

    #[test]
    fn stages_run_up_down_up_and_settle() {
        let mut t = OverheadTest::new(0);
        assert_eq!(t.stage_at(0), Some(Stage::Minimal));
        assert_eq!(t.stage_at(STAGE_MS * 4 + 1), Some(Stage::Full));
        assert_eq!(t.stage_at(STAGE_MS * 5 + 1), Some(Stage::Full));
        assert_eq!(t.stage_at(STAGE_MS * 9 + 1), Some(Stage::Minimal));
        assert_eq!(t.stage_at(OverheadTest::total_ms()), None);
        let r = Reading { fps: 70.0, frame_ms: None, cpu_ms: None, gpu_ms: None };
        t.add(1_000, r); // settling
        t.add(10_000, r);
        t.add(STAGE_MS + 10_000, Reading { fps: 60.0, ..r });
        assert_eq!(t.samples.len(), 2);
        let rep = t.report();
        assert!(rep.contains("-10.0 FPS"), "{rep}");
    }
}
