#![allow(dead_code)]
//! Minimal RIFF/WAVE reader and writer. Supports PCM16 and IEEE float32.

use std::fs;
use std::path::Path;

pub const IEEE_FLOAT_GUID: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    Pcm16,
    Float32,
}

pub struct Wav {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

fn u16le(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn fourcc(bytes: &[u8], offset: usize) -> Option<[u8; 4]> {
    let slice = bytes.get(offset..offset + 4)?;
    Some([slice[0], slice[1], slice[2], slice[3]])
}

pub fn read_wav(path: &Path) -> Result<Wav, String> {
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if fourcc(&bytes, 0) != Some(*b"RIFF") || fourcc(&bytes, 8) != Some(*b"WAVE") {
        return Err("not a RIFF/WAVE file".into());
    }

    let mut format_tag = None;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits = 0u16;
    let mut block_align = 0u16;
    let mut is_float = false;
    let mut data: Option<&[u8]> = None;

    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = fourcc(&bytes, pos).unwrap();
        let size = u32le(&bytes, pos + 4).unwrap() as usize;
        let body = pos + 8;
        let end = body.checked_add(size).ok_or("chunk size overflow")?;
        if end > bytes.len() {
            return Err("truncated chunk".into());
        }

        match &id {
            b"fmt " => {
                format_tag = u16le(&bytes, body);
                channels = u16le(&bytes, body + 2).unwrap_or(0);
                sample_rate = u32le(&bytes, body + 4).unwrap_or(0);
                block_align = u16le(&bytes, body + 12).unwrap_or(0);
                bits = u16le(&bytes, body + 14).unwrap_or(0);
                let tag = format_tag.unwrap_or(0);
                is_float = tag == 3;
                if tag == 0xFFFE {
                    let sub = bytes.get(body + 24..body + 40).unwrap_or(&[]);
                    is_float = sub == IEEE_FLOAT_GUID;
                }
            }
            b"data" => data = Some(&bytes[body..end]),
            _ => {}
        }
        pos = end + (size & 1);
    }

    let tag = format_tag.ok_or("missing fmt chunk")?;
    let data = data.ok_or("missing data chunk")?;
    if channels == 0 || sample_rate == 0 {
        return Err("invalid channel count or sample rate".into());
    }
    if tag != 1 && tag != 3 && tag != 0xFFFE {
        return Err(format!("unsupported WAV format tag {tag:#x}"));
    }

    let bytes_per_sample = if bits == 16 {
        2
    } else if bits == 32 && is_float {
        4
    } else {
        return Err(format!("unsupported bit depth {bits} (float={is_float})"));
    };
    if block_align as usize != channels as usize * bytes_per_sample {
        return Err("unexpected block alignment".into());
    }

    let mut samples = Vec::with_capacity(data.len() / bytes_per_sample);
    if is_float {
        for chunk in data.chunks_exact(4) {
            let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            samples.push(if v.is_finite() { v } else { 0.0 });
        }
    } else {
        for chunk in data.chunks_exact(2) {
            let v = i16::from_le_bytes([chunk[0], chunk[1]]);
            samples.push(v as f32 / 32768.0);
        }
    }

    Ok(Wav {
        sample_rate,
        channels,
        samples,
    })
}

pub fn write_wav(path: &Path, wav: &Wav, format: SampleFormat) -> Result<(), String> {
    let (tag, bits, bytes_per_sample) = match format {
        SampleFormat::Pcm16 => (1u16, 16u16, 2usize),
        SampleFormat::Float32 => (3u16, 32u16, 4usize),
    };
    let block_align = wav.channels as usize * bytes_per_sample;
    let data_len = wav.samples.len() * bytes_per_sample;
    let riff_len = 36 + data_len;

    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(riff_len as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&wav.channels.to_le_bytes());
    out.extend_from_slice(&wav.sample_rate.to_le_bytes());
    out.extend_from_slice(&((wav.sample_rate as usize * block_align) as u32).to_le_bytes());
    out.extend_from_slice(&(block_align as u16).to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());

    match format {
        SampleFormat::Pcm16 => {
            for &sample in &wav.samples {
                let v = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        SampleFormat::Float32 => {
            for &sample in &wav.samples {
                let v = if sample.is_finite() { sample } else { 0.0 };
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }

    fs::write(path, out).map_err(|e| format!("write {}: {e}", path.display()))
}
