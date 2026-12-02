//! System audio via WASAPI loopback on the default output device.
//!
//! Loopback delivers nothing while nothing is playing, so this thread pads the
//! stream with silence to keep it continuous and in step with the QPC clock.
//! It reinitialises automatically if the default device changes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow};
use crossbeam_channel::Sender;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};

use crate::clock;
use crate::encoder::{AUDIO_BLOCK, AUDIO_CHANNELS, AUDIO_RATE};

/// Continuous PCM (s16 stereo 48k) starting at `qpc_100ns`.
pub struct AudioPacket {
    pub qpc_100ns: i64,
    pub pcm: Vec<u8>,
}

impl AudioPacket {
    pub fn frames(&self) -> i64 {
        self.pcm.len() as i64 / AUDIO_BLOCK as i64
    }
    pub fn duration_100ns(&self) -> i64 {
        self.frames() * 10_000_000 / AUDIO_RATE as i64
    }
}

pub fn spawn(tx: Sender<AudioPacket>, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("audio-loopback".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let mut cursor: Option<i64> = None;
            while !stop.load(Ordering::Relaxed) {
                if let Err(e) = run(&tx, &stop, &mut cursor) {
                    log::warn!("audio loopback: {e:#}; retrying");
                }
                // While the device is unavailable keep emitting silence.
                let until = std::time::Instant::now() + Duration::from_millis(1000);
                while std::time::Instant::now() < until && !stop.load(Ordering::Relaxed) {
                    pad_silence_to(&tx, &mut cursor, clock::qpc_100ns() - 300_000);
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        })
        .expect("spawn audio thread")
}

fn samples_for(d100ns: i64) -> i64 {
    d100ns * AUDIO_RATE as i64 / 10_000_000
}

fn pad_silence_to(tx: &Sender<AudioPacket>, cursor: &mut Option<i64>, target: i64) {
    let Some(c) = *cursor else {
        *cursor = Some(target);
        return;
    };
    let n = samples_for(target - c);
    if n >= (AUDIO_RATE as i64 / 100) {
        let n = n.min(AUDIO_RATE as i64 * 2);
        let pkt = AudioPacket { qpc_100ns: c, pcm: vec![0u8; (n * AUDIO_BLOCK as i64) as usize] };
        *cursor = Some(c + pkt.duration_100ns());
        let _ = tx.try_send(pkt);
    }
}

fn run(tx: &Sender<AudioPacket>, stop: &AtomicBool, cursor: &mut Option<i64>) -> Result<()> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = en.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let fmt = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: AUDIO_CHANNELS as u16,
            nSamplesPerSec: AUDIO_RATE,
            nAvgBytesPerSec: AUDIO_RATE * AUDIO_BLOCK,
            nBlockAlign: AUDIO_BLOCK as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            2_000_000, // 200 ms
            0,
            &fmt,
            None,
        )?;
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let default_id = dev.GetId()?.to_string().unwrap_or_default();
        let mut last_device_check = std::time::Instant::now();

        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(10));
            let mut got_any = false;
            loop {
                let n = cap.GetNextPacketSize()?;
                if n == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                let mut qpc = 0u64;
                cap.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
                let bytes = frames as usize * AUDIO_BLOCK as usize;
                let pcm = if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                    vec![0u8; bytes]
                } else {
                    std::slice::from_raw_parts(data, bytes).to_vec()
                };
                cap.ReleaseBuffer(frames)?;
                got_any = true;
                push(tx, cursor, qpc as i64, pcm);
            }
            if !got_any {
                // Nothing playing: keep the stream continuous, lagging real time a
                // little so late real packets are rarely trimmed.
                pad_silence_to(tx, cursor, clock::qpc_100ns() - 300_000);
            }
            if last_device_check.elapsed() > Duration::from_secs(3) {
                last_device_check = std::time::Instant::now();
                let cur = en.GetDefaultAudioEndpoint(eRender, eConsole)?.GetId()?.to_string().unwrap_or_default();
                if cur != default_id {
                    let _ = client.Stop();
                    return Err(anyhow!("default output device changed"));
                }
            }
        }
        let _ = client.Stop();
        Ok(())
    }
}

/// Emit a real packet, trimming overlap or padding a gap against the cursor.
fn push(tx: &Sender<AudioPacket>, cursor: &mut Option<i64>, qpc: i64, mut pcm: Vec<u8>) {
    let c = cursor.unwrap_or(qpc);
    let gap = qpc - c;
    if gap > 150_000 {
        pad_silence_to(tx, cursor, qpc);
    } else if gap < 0 {
        let drop_frames = samples_for(-gap) as usize;
        let drop_bytes = (drop_frames * AUDIO_BLOCK as usize).min(pcm.len());
        pcm.drain(..drop_bytes);
    }
    if pcm.is_empty() {
        return;
    }
    let start = cursor.unwrap_or(qpc);
    let pkt = AudioPacket { qpc_100ns: start, pcm };
    *cursor = Some(start + pkt.duration_100ns());
    let _ = tx.try_send(pkt);
}
