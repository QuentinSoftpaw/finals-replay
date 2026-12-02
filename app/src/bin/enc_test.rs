//! Offline encoder check: pushes numbered solid-colour frames through
//! `ChunkEncoder` faster than real time using the same ring-slot handshake as
//! capture, and reports how many slots the encoder released (Processed fired)
//! and how many frames had to be dropped. Inspect the output to confirm each
//! timestamp shows its own frame's colour.
//!
//! usage: enc-test <out.mp4> [frames] [ring] [--no-gate]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

use finals_core::encoder::{ChunkEncoder, EncoderConfig};
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11SurfaceFromDXGISurface;
use windows::core::Interface;

/// Colour for frame i: red ramps per frame within a second, green = second.
fn colour(i: usize) -> [f32; 4] {
    [(i % 30) as f32 / 29.0, ((i / 30) % 10) as f32 / 9.0, 0.5, 1.0]
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let out = std::path::PathBuf::from(args.get(1).map(String::as_str).unwrap_or("enc_test.mp4"));
    let frames: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(300);
    let ring_n: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(16);
    let gate = !args.iter().any(|a| a == "--no-gate");
    let (w, h) = (1920u32, 1080u32);

    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))?;
    }
    let (device, context) = (device.unwrap(), context.unwrap());

    let mut ring = Vec::new();
    for _ in 0..ring_n {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32, CPUAccessFlags: 0, MiscFlags: 0,
        };
        let mut tex = None;
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex))? };
        let tex: ID3D11Texture2D = tex.unwrap();
        let mut rtv = None;
        unsafe { device.CreateRenderTargetView(&tex, None, Some(&mut rtv))? };
        let dxgi: IDXGISurface = tex.cast()?;
        let surf: IDirect3DSurface = unsafe { CreateDirect3D11SurfaceFromDXGISurface(&dxgi)? }.cast()?;
        ring.push((rtv.unwrap(), surf, Arc::new(AtomicI64::new(0))));
    }

    let cfg = EncoderConfig { src_width: w, src_height: h, out_width: 1280, out_height: 720, fps: 30, bitrate: 2_500_000, audio: false };
    let mut enc = ChunkEncoder::new(&out, cfg)?;
    let t0 = Instant::now();
    let (mut sent, mut dropped, mut idx) = (0usize, 0usize, 0usize);
    for i in 0..frames {
        let now = finals_core::clock::qpc_100ns();
        let free = (0..ring_n).map(|k| (idx + k) % ring_n).find(|&s| !gate || finals_core::encoder::slot_free(ring[s].2.load(Ordering::Acquire), now));
        let Some(s) = free else {
            dropped += 1;
            std::thread::sleep(std::time::Duration::from_millis(4));
            continue;
        };
        idx = s + 1;
        ring[s].2.store(now.max(1), Ordering::Release);
        unsafe {
            context.ClearRenderTargetView(&ring[s].0, &colour(i));
            context.Flush();
        }
        enc.send_frame(ring[s].1.clone(), i as i64 * 10_000_000 / 30, ring[s].2.clone())?;
        sent += 1;
        // Faster than real time (about 3x), to provoke a backlog.
        std::thread::sleep(std::time::Duration::from_millis(11));
    }
    let busy_before = ring.iter().filter(|r| r.2.load(Ordering::Acquire) != 0).count();
    enc.finish()?;
    let busy_after = ring.iter().filter(|r| r.2.load(Ordering::Acquire) != 0).count();
    println!("sent {sent}, dropped {dropped}, slots busy at end {busy_before} -> after finish {busy_after}, {:.1}s", t0.elapsed().as_secs_f32());
    Ok(())
}
