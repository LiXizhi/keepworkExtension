//! WebView2 can report successful MP4 playback for just the AAC track of
//! an HEVC clip. Convert those clips locally when FFmpeg is available.
//! The renderer never supplies a command, a filename, or any executable bytes.
use super::{open_folder, read_mp4, MAX_VIDEO};
use std::{
    env, fs,
    os::windows::process::CommandExt,
    path::{Component, Path, PathBuf, Prefix},
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

static CONVERSION: Mutex<()> = Mutex::new(());

fn ffmpeg() -> Option<PathBuf> {
    // Do not let a working directory, relative entry or UNC share supply the executable.
    let local = |p: &Path| {
        p.is_absolute()
            && matches!(p.components().next(), Some(Component::Prefix(x)) if matches!(x.kind(),Prefix::Disk(_)))
            && p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("ffmpeg.exe"))
            && p.is_file()
    };
    if let Some(path) = env::var_os("AICHAT_FFMPEG_PATH") {
        return Some(PathBuf::from(path)).filter(|p| local(p));
    }
    let paths = env::var_os("PATH")?;
    env::split_paths(&paths)
        .map(|p| p.join("ffmpeg.exe"))
        .find(|p| local(p))
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("in.mp4"));
        let _ = fs::remove_file(self.0.join("out.mp4"));
        let _ = fs::remove_dir(&self.0);
    }
}

fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let len = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let (len, header) = match len {
            0 => (data.len(), 8),
            1 => (
                usize::try_from(u64::from_be_bytes(data.get(8..16)?.try_into().ok()?)).ok()?,
                16,
            ),
            _ => (len, 8),
        };
        let chunk = data.get(..len)?;
        let body = chunk.get(header..)?;
        data = &data[len..];
        Some((&chunk[4..8], body))
    })
}

fn part<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(name, _)| *name == kind).map(|(_, b)| b)
}

fn movie(data: &[u8]) -> Option<&[u8]> {
    part(data, b"moov")
}

// The movie header uses a 32-bit timescale and either 32- or 64-bit ticks.
// Require a video track too. An audio-only MP4 must not be auto-saved.
fn duration(data: &[u8]) -> Option<f64> {
    let meta = movie(data)?;
    if !boxes(meta).any(|(name, track)| {
        name == b"trak"
            && part(track, b"mdia")
                .and_then(|m| part(m, b"hdlr"))
                .is_some_and(|h| h.get(8..12) == Some(&b"vide"[..]))
    }) {
        return None;
    }
    let header = part(meta, b"mvhd")?;
    let offset = match header.first()? {
        0 => 12,
        1 => 20,
        _ => return None,
    };
    let scale = u32::from_be_bytes(header.get(offset..offset + 4)?.try_into().ok()?);
    let ticks = if offset == 12 {
        u32::from_be_bytes(header.get(16..20)?.try_into().ok()?) as u64
    } else {
        u64::from_be_bytes(header.get(24..32)?.try_into().ok()?)
    };
    (scale != 0 && ticks != 0).then(|| ticks as f64 / scale as f64)
}

pub(super) fn matches_duration(data: &[u8], seconds: u32) -> bool {
    duration(data).is_some_and(|v| (v - f64::from(seconds)).abs() <= 1.)
}

// Only accept a plausible decoder configuration box. An incidental text
// marker in a file is not sufficient to trigger a conversion.

fn hevc(data: &[u8]) -> bool {
    data.windows(9).any(|b| {
        &b[4..9] == b"hvcC\x01"
            && (31..=65536).contains(&u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    })
}

fn convert(data: &[u8], executable: &Path) -> Option<Vec<u8>> {
    let _lock = CONVERSION.try_lock().ok()?;
    let temp = env::temp_dir();
    let (_pins, _) = open_folder(&temp).ok()?;
    let dir = temp.join(format!("keepwork-video-{}", Uuid::new_v4()));
    fs::create_dir(&dir).ok()?;
    let scratch = Scratch(dir);
    let (_guards, _) = open_folder(&scratch.0).ok()?;
    fs::write(scratch.0.join("in.mp4"), data).ok()?;
    // Local MOV demuxer only. Keep audio and discard metadata.
    let mut child = Command::new(executable)
        .current_dir(&scratch.0)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-n",
            "-protocol_whitelist",
            "file",
            "-threads",
            "2",
            "-f",
            "mov",
            "-enable_drefs",
            "0",
            "-use_absolute_path",
            "0",
            "-i",
            "in.mp4",
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-threads",
            "2",
            "-crf",
            "21",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "copy",
            "-map_metadata",
            "-1",
            "-map_chapters",
            "-1",
            "-movflags",
            "+faststart",
            "-fs",
        ])
        .arg(MAX_VIDEO.to_string())
        .arg("out.mp4")
        .env_remove("FFREPORT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => break,
            Ok(None) if start.elapsed() < Duration::from_secs(60) => {
                thread::sleep(Duration::from_millis(80))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let bytes = read_mp4(&scratch.0.join("out.mp4"))?;
    (movie(&bytes)?.windows(4).any(|b| b == b"avcC")).then_some(bytes)
}

pub(super) fn playable(bytes: Vec<u8>) -> Vec<u8> {
    if movie(&bytes).is_some_and(hevc) {
        if let Some(mp4) = ffmpeg().and_then(|exe| convert(&bytes, &exe)) {
            return mp4;
        }
    }
    // A machine with native HEVC support can also play the original.
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_hevc_configuration_requests_conversion() {
        assert!(!hevc(b"\0\0\0\x20avcC\x01"));
        assert_eq!(
            movie(b"\0\0\0\x08ftyp\0\0\0\x0cmoovtest"),
            Some(&b"test"[..])
        );
        assert!(movie(b"\0\0\0\x07moov").is_none());
        assert!(!hevc(b"some text hvcC\x01"));
        assert!(!hevc(b"\0\0\0\x08hvcC\x01"));
        assert!(hevc(b"\0\0\0\x40hvcC\x01"));
        assert_eq!(playable(b"original".to_vec()), b"original");
    }
}
