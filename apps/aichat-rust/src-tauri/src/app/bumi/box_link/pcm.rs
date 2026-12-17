//! Pure PCM/WAV encoding for the box audio link: sample conversion, resampling,
//! enhancement, wire-frame packing, and strict WAV encode/decode.
use super::audio::{AudioEvent, MAX_RECORDING};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{fs, io::Write, path::Path};

pub(super) fn resample_to_16k(raw: &[u8], rate: u32) -> Vec<u8> {
    if rate == 16_000 {
        return raw.to_vec();
    }
    let input = samples(raw);
    if input.is_empty() {
        return Vec::new();
    }
    let output_len = (input.len() as u64 * 16_000 / rate as u64) as usize;
    let mut output = Vec::with_capacity(output_len * 2);
    for index in 0..output_len {
        let position = index as f64 * (input.len() - 1) as f64 / (output_len - 1).max(1) as f64;
        let left = position.floor() as usize;
        let right = (left + 1).min(input.len() - 1);
        let fraction = position - left as f64;
        let value = input[left] as f64 * (1.0 - fraction) + input[right] as f64 * fraction;
        output.extend_from_slice(&(value.round() as i16).to_le_bytes());
    }
    output
}

pub(super) fn make_wav(raw: Vec<u8>, rate: u32) -> AudioEvent {
    let pcm = enhance(&resample_to_16k(&raw, rate));
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&16_000_u32.to_le_bytes());
    wav.extend_from_slice(&32_000_u32.to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);
    AudioEvent::Recording {
        wav: STANDARD.encode(wav),
        seconds: pcm.len() as f64 / 32_000.0,
    }
}

pub(super) fn samples(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|value| i16::from_le_bytes([value[0], value[1]]))
        .collect()
}

/// Match the demo's trim, high-pass filter and bounded normalization gain.
pub(super) fn enhance(raw: &[u8]) -> Vec<u8> {
    let mut input = samples(raw);
    if input.len() > 12_800 {
        input.drain(..6_400);
    }
    if input.len() < 1_600 {
        return raw.to_vec();
    }
    let mean = input.iter().map(|value| *value as f64).sum::<f64>() / input.len() as f64;
    let alpha = 1.0 / (1.0 + 2.0 * std::f64::consts::PI * 100.0 / 16_000.0);
    let mut previous_input = 0.0;
    let mut previous_output = 0.0;
    let mut peak = 0.0_f64;
    let mut output = Vec::with_capacity(input.len());
    for sample in input {
        let value = sample as f64 - mean;
        previous_output = alpha * (previous_output + value - previous_input);
        previous_input = value;
        peak = peak.max(previous_output.abs());
        output.push(previous_output);
    }
    let scale = (0.7079 * 32_767.0 / peak.max(1.0)).min(15.8489);
    output
        .into_iter()
        .flat_map(|value| ((value * scale).round().clamp(-32_768.0, 32_767.0) as i16).to_le_bytes())
        .collect()
}

pub(super) fn pack_frame(payload: &[u8], sequence: u16, timestamp: u32, kind: u8) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 8);
    frame.extend_from_slice(&[1, kind]);
    frame.extend_from_slice(&sequence.to_le_bytes());
    frame.extend_from_slice(&timestamp.to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

pub(super) fn pcm_bytes(samples: Vec<i16>, maximum: usize) -> Result<Vec<u8>, String> {
    if samples.is_empty() || samples.len() > maximum {
        return Err("盒子音频数据无效或超出大小限制。".into());
    }
    Ok(samples.into_iter().flat_map(i16::to_le_bytes).collect())
}

pub(super) fn decode_wav(data: &str) -> Result<Vec<u8>, String> {
    if data.len() > MAX_RECORDING.div_ceil(3) * 4 {
        return Err("盒子录音超过大小限制。".into());
    }
    let bytes = STANDARD.decode(data).map_err(|_| "盒子录音数据无效。")?;
    if bytes.len() < 48
        || bytes.len() > MAX_RECORDING
        || &bytes[..4] != b"RIFF"
        || &bytes[8..12] != b"WAVE"
        || &bytes[12..16] != b"fmt "
        || &bytes[36..40] != b"data"
        || u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize != bytes.len() - 8
        || u32::from_le_bytes(bytes[16..20].try_into().unwrap()) != 16
        || u16::from_le_bytes(bytes[20..22].try_into().unwrap()) != 1
        || u16::from_le_bytes(bytes[22..24].try_into().unwrap()) != 1
        || u32::from_le_bytes(bytes[24..28].try_into().unwrap()) != 16_000
        || u32::from_le_bytes(bytes[28..32].try_into().unwrap()) != 32_000
        || u16::from_le_bytes(bytes[32..34].try_into().unwrap()) != 2
        || u16::from_le_bytes(bytes[34..36].try_into().unwrap()) != 16
        || u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize != bytes.len() - 44
    {
        return Err("请保存由盒子收音生成的 16 kHz 单声道 WAV。".into());
    }
    Ok(bytes)
}

pub(super) fn write_audio_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_file_name(format!(".keepwork-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
