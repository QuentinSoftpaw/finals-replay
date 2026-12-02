//! Export a game as one video file: the chunks' compressed H.264 and AAC
//! samples are copied into a single MP4 (no re-encoding, so it's fast and
//! lossless). Gaps between chunks (recording paused in menus) are closed up.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Media::MediaFoundation::*;
use windows::core::HSTRING;

use crate::session::Session;

/// File name for an exported game: mode, map and start time, with anything
/// Windows won't take in a file name replaced.
pub fn export_name(s: &Session) -> String {
    let when = chrono::DateTime::from_timestamp_millis(s.started_ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H-%M").to_string())
        .unwrap_or_else(|| s.id.clone());
    let mut parts: Vec<String> = Vec::new();
    if let Some(m) = s.mode.as_deref().filter(|m| !m.trim().is_empty()) {
        parts.push(m.trim().to_string());
    }
    if let Some(m) = s.map.as_deref().filter(|m| !m.trim().is_empty()) {
        parts.push(m.trim().to_string());
    }
    parts.push(when);
    let name: String = parts.join(" - ").chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    format!("{}.mp4", name.trim().trim_end_matches('.'))
}

/// A path in `dir` for `name` that doesn't exist yet ("x.mp4", "x (2).mp4", ...).
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "mp4"));
    (2..).map(|n| dir.join(format!("{stem} ({n}).{ext}"))).find(|p| !p.exists()).unwrap()
}

/// Where a sample lands in the merged file: its time within its chunk
/// (from the chunk's first sample) plus everything written before it.
pub fn shifted(ts: i64, chunk_base: i64, offset: i64) -> i64 {
    (ts - chunk_base).max(0) + offset
}

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

fn open(path: &Path) -> Result<IMFSourceReader> {
    unsafe {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or_else(|| anyhow!("no attributes"))?;
        Ok(MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs).with_context(|| format!("open {}", path.display()))?)
    }
}

fn blob(t: &IMFMediaType, key: &windows::core::GUID) -> Vec<u8> {
    unsafe {
        let n = t.GetBlobSize(key).unwrap_or(0) as usize;
        let mut v = vec![0u8; n];
        if n > 0 && t.GetBlob(key, &mut v, None).is_err() {
            v.clear();
        }
        v
    }
}

/// Merges `chunks` (in order) into `out`. `progress` gets 0..1 as input bytes
/// are copied; `cancel` stops early (the partial file is removed).
pub fn merge_chunks(chunks: &[PathBuf], out: &Path, progress: &mut dyn FnMut(f32), cancel: &dyn Fn() -> bool) -> Result<()> {
    crate::health::mf_start()?;
    if chunks.is_empty() {
        bail!("no footage to export");
    }
    let total: u64 = chunks.iter().map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)).sum::<u64>().max(1);
    let tmp = out.with_extension("mp4.part");
    let res = (|| -> Result<()> {
        unsafe {
            let first = open(&chunks[0])?;
            let vtype = first.GetNativeMediaType(VIDEO, 0).context("no video in the first chunk")?;
            let atype = first.GetNativeMediaType(AUDIO, 0).ok();
            let size = vtype.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0);
            let header = blob(&vtype, &MF_MT_MPEG_SEQUENCE_HEADER);
            drop(first);

            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2)?;
            let attrs = attrs.ok_or_else(|| anyhow!("no attributes"))?;
            attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
            let w = MFCreateSinkWriterFromURL(&HSTRING::from(tmp.as_os_str()), None, &attrs).context("create the output file")?;
            let vs = w.AddStream(&vtype)?;
            w.SetInputMediaType(vs, &vtype, None)?;
            let as_ = match &atype {
                Some(t) => {
                    let i = w.AddStream(t)?;
                    w.SetInputMediaType(i, t, None)?;
                    Some(i)
                }
                None => None,
            };
            w.BeginWriting()?;

            let mut offset = 0i64;
            let mut done = 0u64;
            for path in chunks {
                let r = open(path)?;
                let vt = r.GetNativeMediaType(VIDEO, 0).with_context(|| format!("no video in {}", path.display()))?;
                if vt.GetUINT64(&MF_MT_FRAME_SIZE).unwrap_or(0) != size || blob(&vt, &MF_MT_MPEG_SEQUENCE_HEADER) != header {
                    bail!("the footage changes size or quality partway through the game");
                }
                r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
                r.SetStreamSelection(VIDEO, true)?;
                let has_audio = as_.is_some() && r.SetStreamSelection(AUDIO, true).is_ok();
                let mut base: Option<i64> = None;
                let mut end = 0i64;
                loop {
                    if cancel() {
                        bail!("cancelled");
                    }
                    let mut stream = 0u32;
                    let mut flags = 0u32;
                    let mut ts = 0i64;
                    let mut sample: Option<IMFSample> = None;
                    r.ReadSample(MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut stream), Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
                    if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        // ANY_STREAM reports end once every selected stream has ended.
                        break;
                    }
                    let Some(s) = sample else { continue };
                    let b = *base.get_or_insert(ts);
                    let dur = s.GetSampleDuration().unwrap_or(0);
                    let t = shifted(ts, b, offset);
                    s.SetSampleTime(t)?;
                    end = end.max(t + dur);
                    done += s.GetTotalLength().unwrap_or(0) as u64;
                    let is_video = r.GetCurrentMediaType(stream).ok().and_then(|m| m.GetGUID(&MF_MT_MAJOR_TYPE).ok()) == Some(MFMediaType_Video);
                    let target = if is_video { vs } else if has_audio { as_.unwrap() } else { continue };
                    w.WriteSample(target, &s)?;
                    progress((done as f64 / total as f64).min(1.0) as f32);
                }
                offset = end.max(offset);
            }
            w.Finalize().context("finish the output file")?;
        }
        Ok(())
    })();
    match res {
        Ok(()) => {
            std::fs::rename(&tmp, out).with_context(|| format!("save {}", out.display()))?;
            progress(1.0);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_names_are_safe_and_unique() {
        let mut s = Session::new(0, "P");
        s.mode = Some("Ranked".into());
        s.map = Some("SYS$HORIZON: A/B?".into());
        let n = export_name(&s);
        assert!(n.starts_with("Ranked - SYS$HORIZON_ A_B_ - "), "{n}");
        assert!(n.ends_with(".mp4"));
        assert!(!n.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']));

        let dir = std::env::temp_dir().join(format!("fr-export-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_path(&dir, "a.mp4"), dir.join("a.mp4"));
        std::fs::write(dir.join("a.mp4"), b"").unwrap();
        assert_eq!(unique_path(&dir, "a.mp4"), dir.join("a (2).mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chunks_play_back_to_back() {
        // Chunk 1 ran 0..120 s from a base of 5 s; chunk 2's samples follow on.
        let s = 10_000_000i64;
        assert_eq!(shifted(5 * s, 5 * s, 0), 0);
        assert_eq!(shifted(125 * s, 5 * s, 0), 120 * s);
        assert_eq!(shifted(2 * s, 2 * s, 120 * s), 120 * s);
        // A sample stamped before its chunk's first one never goes negative.
        assert_eq!(shifted(s, 2 * s, 120 * s), 120 * s);
    }
}
