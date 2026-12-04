//! Experimental "Hardware" capture engine: an `IMFSinkWriter` writing H.264 +
//! AAC to MP4, sharing the capture's D3D11 device through an
//! `IMFDXGIDeviceManager`.
//!
//! Frames stay on the GPU end to end: capture copies each frame into one of
//! its ring textures and this encoder wraps that texture in a DXGI surface
//! buffer (`MFCreateDXGISurfaceBuffer`). The sink writer's video processor
//! converts BGRA→NV12 and scales on the GPU before the hardware encoder. All
//! of that runs on the same D3D11 immediate context as the capture copy, so
//! the GPU executes the copy before the conversion reads it and capture does
//! not need to block on an event query (the Standard engine has to, because
//! the transcoder reads the texture on its own device schedule).
//!
//! Ring slots are released through `IMFTrackedSample`: when Media Foundation
//! drops its last reference to a sample, its allocator callback marks the slot
//! free. Nothing relies on a timed grace period.
//!
//! Anything that fails here makes capture fall back to the Standard engine.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;

use anyhow::{Context, Result, anyhow};
use crossbeam_channel::{Receiver, Sender, unbounded};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Multithread, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, HSTRING, Interface, implement};

use crate::encoder::{AUDIO_BLOCK, AUDIO_CHANNELS, AUDIO_RATE, EncoderConfig, SlotFlag};

/// D3D11 objects handed between threads. The device is created by
/// windows-capture and made multithread-protected before use here.
pub struct SendDevice(pub ID3D11Device);
unsafe impl Send for SendDevice {}
unsafe impl Sync for SendDevice {}

struct SendTex(ID3D11Texture2D);
unsafe impl Send for SendTex {}

enum Msg {
    Video(SendTex, i64, i64, SlotFlag),
    Audio(Vec<u8>, i64, i64),
}

struct Writer {
    w: IMFSinkWriter,
    video: u32,
    audio: Option<u32>,
    _mgr: IMFDXGIDeviceManager,
}
unsafe impl Send for Writer {}

pub struct HwEncoder {
    tx: Option<Sender<Msg>>,
    thread: Option<JoinHandle<Result<()>>>,
    failed: Arc<AtomicBool>,
    fail_reason: Arc<parking_lot::Mutex<Option<String>>>,
    consumed: Arc<AtomicU64>,
    pub cfg: EncoderConfig,
    audio_samples_sent: u64,
    pub frames_sent: u64,
    frame_dur: i64,
}

/// Allocator callback of an `IMFTrackedSample`: MF has released the sample,
/// so the ring texture inside it may be overwritten.
#[implement(IMFAsyncCallback)]
struct Release(SlotFlag);

impl IMFAsyncCallback_Impl for Release_Impl {
    fn GetParameters(&self, _flags: *mut u32, _queue: *mut u32) -> windows::core::Result<()> {
        Err(windows::Win32::Foundation::E_NOTIMPL.into())
    }
    fn Invoke(&self, _r: windows::core::Ref<IMFAsyncResult>) -> windows::core::Result<()> {
        self.0.store(0, Ordering::Release);
        Ok(())
    }
}

fn mf_start() -> Result<()> {
    use std::sync::OnceLock;
    static STARTED: OnceLock<bool> = OnceLock::new();
    let ok = *STARTED.get_or_init(|| unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_ok()
    });
    if ok { Ok(()) } else { Err(anyhow!("Media Foundation unavailable")) }
}

fn pack(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}

unsafe fn video_type(subtype: &GUID, w: u32, h: u32, fps: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        Ok(t)
    }
}

/// The transforms the sink writer put in front of the file for `stream`:
/// each one's role and name, and the encoder's output headers.
unsafe fn describe_chain(w: &IMFSinkWriter, stream: u32) -> String {
    unsafe {
        let Ok(ex) = w.cast::<IMFSinkWriterEx>() else { return "transforms unknown".into() };
        let mut parts = Vec::new();
        for i in 0..8u32 {
            let mut cat = GUID::zeroed();
            let mut t: Option<IMFTransform> = None;
            if ex.GetTransformForStream(stream, i, Some(&mut cat), &mut t).is_err() {
                break;
            }
            let Some(t) = t else { break };
            let role = if cat == MFT_CATEGORY_VIDEO_ENCODER {
                "encoder"
            } else if cat == MFT_CATEGORY_VIDEO_PROCESSOR {
                "processor"
            } else {
                "transform"
            };
            let attrs = t.GetAttributes().ok();
            let name = attrs.as_ref().and_then(|a| attr_string(a, &MFT_FRIENDLY_NAME_Attribute)).unwrap_or_else(|| "unnamed".into());
            let hw = attrs.as_ref().is_some_and(|a| a.GetStringLength(&MFT_ENUM_HARDWARE_URL_Attribute).is_ok());
            let mut d = format!("{role} \"{name}\"{}", if hw { " (hardware)" } else { "" });
            if role == "encoder" {
                match t.GetOutputCurrentType(0) {
                    Ok(o) => {
                        let seq = o.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0);
                        let prof = o.GetUINT32(&MF_MT_MPEG2_PROFILE).map(|v| v.to_string()).unwrap_or("?".into());
                        let lvl = o.GetUINT32(&MF_MT_MPEG2_LEVEL).map(|v| v.to_string()).unwrap_or("?".into());
                        d += &format!(", output profile {prof} level {lvl}, sequence header {seq} bytes");
                    }
                    Err(e) => d += &format!(", output type unavailable ({e})"),
                }
            }
            parts.push(d);
        }
        if parts.is_empty() { "no transforms reported".into() } else { parts.join(" -> ") }
    }
}

unsafe fn attr_string(a: &IMFAttributes, key: &GUID) -> Option<String> {
    unsafe {
        let n = a.GetStringLength(key).ok()? as usize;
        let mut buf = vec![0u16; n + 1];
        a.GetString(key, &mut buf, None).ok()?;
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

unsafe fn audio_type(subtype: &GUID, bytes_per_sec: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, AUDIO_CHANNELS)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_sec)?;
        Ok(t)
    }
}

impl HwEncoder {
    pub fn new(path: &Path, cfg: EncoderConfig, device: &ID3D11Device) -> Result<Self> {
        mf_start()?;
        // Test hook for the fallback path: FR_HW_FORCE_FAIL=create|write.
        let force = std::env::var("FR_HW_FORCE_FAIL").unwrap_or_default();
        if force == "create" {
            return Err(anyhow!("forced failure (FR_HW_FORCE_FAIL=create)"));
        }
        let fail_after = if force == "write" { Some(90u64) } else { None };
        let gop = (cfg.fps * 2).max(1);
        let writer = unsafe {
            // MF's workers use the device's immediate context alongside capture.
            if let Ok(mt) = device.GetImmediateContext().and_then(|c| c.cast::<ID3D11Multithread>()) {
                let _ = mt.SetMultithreadProtected(true);
            }
            let mut token = 0u32;
            let mut mgr = None;
            MFCreateDXGIDeviceManager(&mut token, &mut mgr).context("MFCreateDXGIDeviceManager")?;
            let mgr = mgr.ok_or_else(|| anyhow!("no device manager"))?;
            mgr.ResetDevice(device, token).context("device manager ResetDevice (device lacks video support?)")?;

            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 6)?;
            let attrs = attrs.unwrap();
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &mgr)?;
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;

            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let abs = std::path::absolute(path)?;
            let w = MFCreateSinkWriterFromURL(&HSTRING::from(abs.as_os_str()), None, &attrs).context("MFCreateSinkWriterFromURL")?;

            let out = video_type(&MFVideoFormat_H264, cfg.out_width, cfg.out_height, cfg.fps)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, cfg.bitrate)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
            out.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, gop)?;
            let video = w.AddStream(&out).context("AddStream(h264)")?;
            let vin = video_type(&MFVideoFormat_ARGB32, cfg.src_width, cfg.src_height, cfg.fps)?;
            // Hand the encoder its settings before the input type locks it in.
            let enc_attrs = {
                let mut a = None;
                MFCreateAttributes(&mut a, 4)?;
                let a = a.unwrap();
                a.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR.0 as u32)?;
                a.SetUINT32(&CODECAPI_AVEncMPVGOPSize, gop)?;
                a.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
                a.SetUINT32(&CODECAPI_AVEncCommonLowLatency, 1)?;
                a
            };
            w.SetInputMediaType(video, &vin, &enc_attrs).context("SetInputMediaType(video BGRA)")?;
            // Belt and braces: B-frames caused WebView2 playback jitter.
            let mut codec: Option<ICodecAPI> = None;
            if w.GetServiceForStream(video, &GUID::zeroed(), &ICodecAPI::IID, &mut codec as *mut _ as *mut *mut core::ffi::c_void).is_ok() {
                if let Some(c) = codec {
                    let _ = c.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
                    let _ = c.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(gop));
                    let _ = c.SetValue(&CODECAPI_AVEncCommonRateControlMode, &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32));
                    let _ = c.SetValue(&CODECAPI_AVEncCommonLowLatency, &VARIANT::from(true));
                }
            }

            let audio = if cfg.audio {
                let aout = audio_type(&MFAudioFormat_AAC, 20_000)?;
                aout.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
                let s = w.AddStream(&aout).context("AddStream(aac)")?;
                let ain = audio_type(&MFAudioFormat_PCM, AUDIO_RATE * AUDIO_BLOCK)?;
                ain.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, AUDIO_BLOCK)?;
                w.SetInputMediaType(s, &ain, None).context("SetInputMediaType(pcm)")?;
                Some(s)
            } else {
                None
            };
            w.BeginWriting().context("BeginWriting")?;
            // Once per run: what Windows built, for diagnosing footage that
            // doesn't play on some graphics cards (issue #1).
            static LOGGED: AtomicBool = AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                log::info!("hardware encoder: {}x{} -> {}x{} @{} fps, {} bps, low latency on; {}", cfg.src_width, cfg.src_height, cfg.out_width, cfg.out_height, cfg.fps, cfg.bitrate, describe_chain(&w, video));
            }
            Writer { w, video, audio, _mgr: mgr }
        };

        let (tx, rx) = unbounded::<Msg>();
        let failed = Arc::new(AtomicBool::new(false));
        let fail_reason = Arc::new(parking_lot::Mutex::new(None));
        let consumed = Arc::new(AtomicU64::new(0));
        let (f2, r2, c2) = (failed.clone(), fail_reason.clone(), consumed.clone());
        let thread = std::thread::Builder::new().name("hw-encode".into()).spawn(move || -> Result<()> {
            let r = run_writer(writer, rx, &c2, fail_after, &f2, &r2);
            if let Err(e) = &r {
                f2.store(true, Ordering::Relaxed);
                *r2.lock() = Some(format!("{e:#}"));
                log::error!("hardware encoder failed: {e:#}");
            }
            r
        })?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
            failed,
            fail_reason,
            consumed,
            cfg,
            audio_samples_sent: 0,
            frames_sent: 0,
            frame_dur: 10_000_000 / cfg.fps.max(1) as i64,
        })
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }

    pub fn fail_reason(&self) -> Option<String> {
        self.fail_reason.lock().clone()
    }

    /// Frames handed over but not yet written.
    pub fn queued(&self) -> u64 {
        self.frames_sent.saturating_sub(self.consumed.load(Ordering::Relaxed))
    }

    /// `ts_100ns` is relative to the chunk start. `slot` must be > 0 (queued);
    /// it's cleared once Media Foundation lets go of the texture.
    pub fn send_frame(&mut self, tex: &ID3D11Texture2D, ts_100ns: i64, slot: SlotFlag) -> Result<()> {
        if self.failed() {
            return Err(anyhow!("hardware encoder failed"));
        }
        let tx = self.tx.as_ref().ok_or_else(|| anyhow!("encoder closed"))?;
        tx.send(Msg::Video(SendTex(tex.clone()), ts_100ns.max(0), self.frame_dur, slot)).map_err(|_| anyhow!("encoder closed"))?;
        self.frames_sent += 1;
        Ok(())
    }

    pub fn send_audio(&mut self, pcm: Vec<u8>) -> Result<()> {
        if !self.cfg.audio || pcm.is_empty() {
            return Ok(());
        }
        let ts = self.audio_position_100ns();
        let n = (pcm.len() / AUDIO_BLOCK as usize) as u64;
        self.audio_samples_sent += n;
        let dur = (n as i128 * 10_000_000 / AUDIO_RATE as i128) as i64;
        let tx = self.tx.as_ref().ok_or_else(|| anyhow!("encoder closed"))?;
        tx.send(Msg::Audio(pcm, ts, dur)).map_err(|_| anyhow!("encoder closed"))?;
        Ok(())
    }

    pub fn audio_position_100ns(&self) -> i64 {
        (self.audio_samples_sent as i128 * 10_000_000 / AUDIO_RATE as i128) as i64
    }

    pub fn finish(mut self) -> Result<()> {
        drop(self.tx.take());
        if let Some(t) = self.thread.take() {
            t.join().map_err(|_| anyhow!("hw-encode thread panicked"))??;
        }
        Ok(())
    }
}

impl Drop for HwEncoder {
    fn drop(&mut self) {
        drop(self.tx.take());
    }
}

fn run_writer(
    wr: Writer,
    rx: Receiver<Msg>,
    consumed: &AtomicU64,
    fail_after: Option<u64>,
    failed: &AtomicBool,
    reason: &parking_lot::Mutex<Option<String>>,
) -> Result<()> {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let mut err = None;
    while let Ok(m) = rx.recv() {
        if err.is_some() {
            // Keep draining so capture never blocks; free slots straight away.
            if let Msg::Video(_, _, _, slot) = m {
                slot.store(0, Ordering::Release);
                consumed.fetch_add(1, Ordering::Relaxed);
            }
            continue;
        }
        let r = match m {
            Msg::Video(tex, ts, dur, slot) => {
                let r = if fail_after.is_some_and(|n| consumed.load(Ordering::Relaxed) >= n) {
                    Err(anyhow!("forced failure (FR_HW_FORCE_FAIL=write)"))
                } else {
                    unsafe { write_video(&wr, &tex.0, ts, dur, &slot) }
                };
                if r.is_err() {
                    slot.store(0, Ordering::Release);
                }
                consumed.fetch_add(1, Ordering::Relaxed);
                r
            }
            Msg::Audio(pcm, ts, dur) => match wr.audio {
                Some(s) => unsafe { write_audio(&wr.w, s, &pcm, ts, dur) },
                None => Ok(()),
            },
        };
        if let Err(e) = r {
            // Tell capture straight away so it cuts the chunk and falls back.
            *reason.lock() = Some(format!("{e:#}"));
            failed.store(true, Ordering::Relaxed);
            log::error!("hardware encoder failed mid-chunk: {e:#}");
            err = Some(e);
        }
    }
    if let Some(e) = err {
        unsafe {
            let _ = wr.w.Finalize();
        }
        return Err(e);
    }
    unsafe { wr.w.Finalize().context("Finalize")? };
    Ok(())
}

unsafe fn write_video(wr: &Writer, tex: &ID3D11Texture2D, ts: i64, dur: i64, slot: &SlotFlag) -> Result<()> {
    unsafe {
        let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false).context("MFCreateDXGISurfaceBuffer")?;
        if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
            let len = b2.GetContiguousLength()?;
            buf.SetCurrentLength(len)?;
        }
        let tracked = MFCreateTrackedSample().context("MFCreateTrackedSample")?;
        let cb: IMFAsyncCallback = Release(slot.clone()).into();
        tracked.SetAllocator(&cb, None)?;
        let sample: IMFSample = tracked.cast()?;
        drop(tracked);
        sample.AddBuffer(&buf)?;
        sample.SetSampleTime(ts)?;
        sample.SetSampleDuration(dur)?;
        wr.w.WriteSample(wr.video, &sample).context("WriteSample(video)")?;
        Ok(())
        // `sample` drops here; MF's own references keep it until it's done,
        // then the allocator callback frees the ring slot.
    }
}

unsafe fn write_audio(w: &IMFSinkWriter, stream: u32, pcm: &[u8], ts: i64, dur: i64) -> Result<()> {
    unsafe {
        let buf = MFCreateMemoryBuffer(pcm.len() as u32)?;
        let mut p = std::ptr::null_mut();
        buf.Lock(&mut p, None, None)?;
        std::ptr::copy_nonoverlapping(pcm.as_ptr(), p, pcm.len());
        buf.Unlock()?;
        buf.SetCurrentLength(pcm.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        s.SetSampleTime(ts)?;
        s.SetSampleDuration(dur)?;
        w.WriteSample(stream, &s).context("WriteSample(audio)")?;
        Ok(())
    }
}
