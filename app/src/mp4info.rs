//! An MP4's structure, for diagnosing footage that won't play: whether the
//! H.264 setup headers a decoder needs (SPS/PPS in the avcC box) are there,
//! how frames are packed and how big they are. Normal-sized frames with
//! missing headers point at the container; tiny identical frames at blank
//! input to the encoder.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::Serialize;

#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct Mp4Info {
    pub codec: Option<String>,
    pub width: u16,
    pub height: u16,
    pub profile: Option<u8>,
    pub level: Option<u8>,
    /// SPS / PPS stored in the avcC box (both needed to decode anything).
    pub sps: usize,
    pub pps: usize,
    /// Bytes before each NAL unit in a sample (avcC lengthSizeMinusOne + 1).
    pub nal_length_size: Option<u8>,
    pub samples: usize,
    pub sample_min: u32,
    pub sample_max: u32,
    pub sample_avg: u32,
    /// NAL unit types in the first frame (7 SPS, 8 PPS, 5 IDR, 1 slice, 9 AUD, 6 SEI).
    pub first_nals: Vec<u8>,
    /// The first frame starts with an Annex B start code instead of a length.
    pub first_annexb: bool,
    pub error: Option<String>,
}

impl Mp4Info {
    pub fn summary(&self) -> String {
        if let Some(e) = &self.error {
            return format!("unreadable MP4: {e}");
        }
        format!(
            "{} {}x{} profile {} level {}, avcC {} SPS {} PPS, {}-byte NAL lengths; {} frames {}..{} bytes (avg {}); first frame NALs {:?}{}",
            self.codec.as_deref().unwrap_or("?"),
            self.width,
            self.height,
            self.profile.map(|p| p.to_string()).unwrap_or("?".into()),
            self.level.map(|p| p.to_string()).unwrap_or("?".into()),
            self.sps,
            self.pps,
            self.nal_length_size.map(|n| n.to_string()).unwrap_or("?".into()),
            self.samples,
            self.sample_min,
            self.sample_max,
            self.sample_avg,
            self.first_nals,
            if self.first_annexb { " (Annex B start code)" } else { "" }
        )
    }
}

fn be16(b: &[u8], i: usize) -> Option<u16> {
    b.get(i..i + 2).map(|x| u16::from_be_bytes([x[0], x[1]]))
}
fn be32(b: &[u8], i: usize) -> Option<u32> {
    b.get(i..i + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]))
}
fn be64(b: &[u8], i: usize) -> Option<u64> {
    b.get(i..i + 8).map(|x| u64::from_be_bytes(x.try_into().unwrap()))
}

/// The boxes directly inside `b`: (type, body).
fn boxes(b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 8 <= b.len() {
        let size = be32(b, i).unwrap_or(0) as u64;
        let kind: [u8; 4] = b[i + 4..i + 8].try_into().unwrap();
        let (head, size) = match size {
            1 => (16usize, be64(b, i + 8).unwrap_or(0)),
            0 => (8, (b.len() - i) as u64),
            s => (8, s),
        };
        if size < head as u64 || i as u64 + size > b.len() as u64 {
            break;
        }
        out.push((kind, &b[i + head..i + size as usize]));
        i += size as usize;
    }
    out
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).into_iter().find(|(k, _)| k == kind).map(|(_, v)| v)
}

/// Fills in the avcC fields from its body.
pub fn parse_avcc(b: &[u8], info: &mut Mp4Info) {
    info.profile = b.get(1).copied();
    info.level = b.get(3).copied();
    info.nal_length_size = b.get(4).map(|x| (x & 3) + 1);
    let mut i = 5;
    let n_sps = b.get(i).map(|x| (x & 0x1f) as usize).unwrap_or(0);
    i += 1;
    for _ in 0..n_sps {
        let Some(l) = be16(b, i) else { return };
        if i + 2 + l as usize > b.len() {
            return;
        }
        i += 2 + l as usize;
        info.sps += 1;
    }
    let n_pps = b.get(i).copied().unwrap_or(0) as usize;
    i += 1;
    for _ in 0..n_pps {
        let Some(l) = be16(b, i) else { return };
        if i + 2 + l as usize > b.len() {
            return;
        }
        i += 2 + l as usize;
        info.pps += 1;
    }
}

/// Reads the video track out of a `moov` body. Returns the first frame's
/// file offset and size.
pub fn parse_moov(moov: &[u8], info: &mut Mp4Info) -> Option<(u64, u32)> {
    for (k, trak) in boxes(moov) {
        if &k != b"trak" {
            continue;
        }
        let Some(mdia) = child(trak, b"mdia") else { continue };
        if child(mdia, b"hdlr").and_then(|h| h.get(8..12)) != Some(b"vide") {
            continue;
        }
        let stbl = child(mdia, b"minf").and_then(|m| child(m, b"stbl"))?;
        if let Some(stsd) = child(stbl, b"stsd") {
            // Full box (4) + entry count (4), then the first sample entry.
            if let Some((kind, entry)) = boxes(stsd.get(8..)?).into_iter().next() {
                info.codec = Some(String::from_utf8_lossy(&kind).into_owned());
                info.width = be16(entry, 24).unwrap_or(0);
                info.height = be16(entry, 26).unwrap_or(0);
                // A visual sample entry's fields take 78 bytes; boxes follow.
                if let Some(avcc) = entry.get(78..).and_then(|e| child(e, b"avcC")) {
                    parse_avcc(avcc, info);
                }
            }
        }
        let mut sizes: Vec<u32> = Vec::new();
        if let Some(stsz) = child(stbl, b"stsz") {
            let fixed = be32(stsz, 4).unwrap_or(0);
            let n = be32(stsz, 8).unwrap_or(0) as usize;
            sizes = if fixed != 0 { vec![fixed; n] } else { (0..n).filter_map(|i| be32(stsz, 12 + i * 4)).collect() };
        }
        info.samples = sizes.len();
        if !sizes.is_empty() {
            info.sample_min = *sizes.iter().min().unwrap();
            info.sample_max = *sizes.iter().max().unwrap();
            info.sample_avg = (sizes.iter().map(|&s| s as u64).sum::<u64>() / sizes.len() as u64) as u32;
        }
        let first_off = if let Some(stco) = child(stbl, b"stco") {
            be32(stco, 8).map(|o| o as u64)
        } else {
            child(stbl, b"co64").and_then(|c| be64(c, 8))
        };
        return first_off.zip(sizes.first().copied());
    }
    None
}

/// NAL unit types in a frame, read with `len_size`-byte lengths.
pub fn nal_types(frame: &[u8], len_size: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + len_size < frame.len() && out.len() < 32 {
        let l = frame[i..i + len_size].iter().fold(0usize, |a, &b| (a << 8) | b as usize);
        if l == 0 || i + len_size + l > frame.len() {
            break;
        }
        out.push(frame[i + len_size] & 0x1f);
        i += len_size + l;
    }
    out
}

pub fn inspect(path: &Path) -> Mp4Info {
    let mut info = Mp4Info::default();
    if let Err(e) = inspect_into(path, &mut info) {
        info.error = Some(e);
    }
    info
}

fn inspect_into(path: &Path, info: &mut Mp4Info) -> Result<(), String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let mut pos = 0u64;
    let mut moov = None;
    // Top-level boxes, skipping the media data.
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8]).map_err(|e| e.to_string())?;
        let mut size = u32::from_be_bytes(h[0..4].try_into().unwrap()) as u64;
        let mut head = 8u64;
        if size == 1 {
            f.read_exact(&mut h[8..16]).map_err(|e| e.to_string())?;
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
            head = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < head {
            return Err(format!("bad box at {pos}"));
        }
        if &h[4..8] == b"moov" {
            if size > 64 << 20 {
                return Err("moov box too large".into());
            }
            let mut b = vec![0u8; (size - head) as usize];
            f.read_exact(&mut b).map_err(|e| e.to_string())?;
            moov = Some(b);
            break;
        }
        pos += size;
    }
    let moov = moov.ok_or("no moov box (the file wasn't finished)")?;
    let Some((off, size)) = parse_moov(&moov, info) else {
        return Err("no video track".into());
    };
    let mut frame = vec![0u8; size.min(4 << 20) as usize];
    f.seek(SeekFrom::Start(off)).map_err(|e| e.to_string())?;
    f.read_exact(&mut frame).map_err(|e| e.to_string())?;
    info.first_annexb = frame.starts_with(&[0, 0, 0, 1]) || frame.starts_with(&[0, 0, 1]);
    info.first_nals = nal_types(&frame, info.nal_length_size.unwrap_or(4) as usize);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_avcc_headers() {
        // Version 1, Main (77), level 3.1, 4-byte lengths, 1 SPS, 1 PPS.
        let ok = [1, 77, 0, 31, 0xff, 0xe1, 0, 2, 0x67, 0x4d, 1, 0, 2, 0x68, 0xee];
        let mut i = Mp4Info::default();
        parse_avcc(&ok, &mut i);
        assert_eq!((i.profile, i.level, i.nal_length_size, i.sps, i.pps), (Some(77), Some(31), Some(4), 1, 1));
        // An avcC with no parameter sets: nothing can be decoded.
        let empty = [1, 77, 0, 31, 0xff, 0xe0, 0];
        let mut i = Mp4Info::default();
        parse_avcc(&empty, &mut i);
        assert_eq!((i.sps, i.pps), (0, 0));
    }

    #[test]
    fn splits_nal_units() {
        // SPS (2 bytes), PPS (1 byte), IDR (3 bytes) with 4-byte lengths.
        let f = [0, 0, 0, 2, 0x67, 1, 0, 0, 0, 1, 0x68, 0, 0, 0, 3, 0x65, 9, 9];
        assert_eq!(nal_types(&f, 4), vec![7, 8, 5]);
        // Annex B read as lengths: "00 00 00 01" is a 1-byte unit, then junk.
        let annexb = [0, 0, 0, 1, 0x67, 0x4d, 0, 0x1f];
        assert_eq!(nal_types(&annexb, 4).len(), 1);
    }
}
