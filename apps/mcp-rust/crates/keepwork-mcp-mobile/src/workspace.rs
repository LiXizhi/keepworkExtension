use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const MAX_TEXT: usize = 1024 * 1024;
const TEMP_PREFIX: &str = ".kw-save-";
static TX: AtomicU64 = AtomicU64::new(0);
// Include legacy writes so no in-process save can slip between verification and rename.
static WRITES: Mutex<()> = Mutex::new(());

enum Condition<'a> {
    Unconditional,
    CreateOnly,
    Match(&'a str),
}

fn condition(args: &Value) -> io::Result<Condition<'_>> {
    match (args.get("createOnly"), args.get("expectedSha256")) {
        (None, None) => Ok(Condition::Unconditional),
        (Some(Value::Bool(true)), None) => Ok(Condition::CreateOnly),
        (None, Some(Value::String(hash)))
            if hash.len() == 64 && hash.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            Ok(Condition::Match(hash))
        }
        (Some(_), Some(_)) => Err(invalid(
            "createOnly and expectedSha256 are mutually exclusive",
        )),
        (Some(_), None) => Err(invalid("createOnly must be true")),
        (None, Some(_)) => Err(invalid(
            "Expected 64 lowercase hex digits for expectedSha256",
        )),
    }
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}
fn directories(root: &Path, parts: &[&OsStr], create: bool) -> io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut dir = fs::open(root, flags, Mode::empty())?;
    for name in parts {
        if create {
            match fs::mkdirat(&dir, *name, Mode::RWXU) {
                Ok(()) | Err(Errno::EXIST) => (),
                Err(e) => return Err(e.into()),
            }
        }
        dir = fs::openat(&dir, *name, flags, Mode::empty())?;
    }
    Ok(dir)
}

fn save(dir: &OwnedFd, name: &OsStr, text: &str, condition: Condition<'_>) -> io::Result<String> {
    match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile => {
            return Err(invalid("Expected a regular file"))
        }
        Ok(st) if st.st_nlink != 1 => return Err(invalid("Linked files are not supported")),
        Ok(_) | Err(Errno::NOENT) => (),
        Err(e) => return Err(e.into()),
    }
    let (tmp, fd) = loop {
        let tmp = format!(
            "{TEMP_PREFIX}{}-{}",
            std::process::id(),
            TX.fetch_add(1, Ordering::Relaxed)
        );
        match fs::openat(
            dir,
            tmp.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        ) {
            Ok(fd) => break (tmp, fd),
            Err(Errno::EXIST) => continue,
            Err(e) => return Err(e.into()),
        }
    };
    let result = (|| -> io::Result<()> {
        let mut file = File::from(fd);
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        if matches!(condition, Condition::CreateOnly) {
            // Android app sandboxes may reject hard links. Publish the synced
            // file in one rename that cannot replace a competing writer's file.
            #[cfg(target_os = "android")]
            fs::renameat_with(dir, tmp.as_str(), dir, name, fs::RenameFlags::NOREPLACE)?;
            #[cfg(not(target_os = "android"))]
            fs::linkat(dir, tmp.as_str(), dir, name, AtFlags::empty())?;
        } else {
            if let Condition::Match(hash) = condition {
                read(dir, name, Some(hash))?;
            }
            fs::renameat(dir, tmp.as_str(), dir, name)?;
        }
        Ok(())
    })();
    let linked = cfg!(not(target_os = "android")) && matches!(condition, Condition::CreateOnly);
    if result.is_err() || linked {
        let cleanup = fs::unlinkat(dir, tmp.as_str(), AtFlags::empty());
        if result.is_ok() && cleanup.is_err() {
            return Err(io::Error::other(
                "File created but temporary link cleanup failed",
            ));
        }
    }
    result.map(|()| "Saved".to_owned())
}

pub fn call(root: &Path, name: &str, args: &Value) -> io::Result<String> {
    if name == "mcp_status" {
        return Ok(format!("# Keepwork local MCP\n\n- name: keepwork-mcp-mobile {}\n- workspaceRoot: /workspace\n- transport: in-process\n- tools: mcp_status, grep_files, workspace_list, read_file, write_file\n- fileLimitBytes: {MAX_TEXT}",env!("CARGO_PKG_VERSION")));
    }
    let listing = name == "workspace_list";
    let searching = name == "grep_files";
    if !matches!(
        name,
        "grep_files" | "workspace_list" | "read_file" | "write_file"
    ) {
        return Err(invalid("Unknown tool"));
    }
    let path = match args.get("path") {
        None if listing || searching => "",
        Some(Value::String(path)) => path,
        _ => return Err(invalid("Expected path string")),
    };
    let mut parts = Vec::new();
    let path = Path::new(path);
    let path = path.strip_prefix("/workspace").unwrap_or(path);
    for part in path.components() {
        match part {
            Component::Normal(s) if !s.to_string_lossy().starts_with(TEMP_PREFIX) => parts.push(s),
            Component::CurDir => (),
            _ => return Err(invalid("Invalid workspace path")),
        }
    }
    if searching {
        return search(root, &parts, args);
    }
    if listing {
        return Ok(serde_json::json!(entries(root, &parts)?).to_string());
    }
    let file = parts.pop().ok_or_else(|| invalid("Expected file path"))?;
    if name == "write_file" {
        let text = args["content"]
            .as_str()
            .ok_or_else(|| invalid("Expected content string"))?;
        if text.len() > MAX_TEXT {
            return Err(invalid("File exceeds 1 MiB"));
        }
        let condition = condition(args)?;
        let _guard = WRITES
            .lock()
            .map_err(|_| io::Error::other("Write lock poisoned"))?;
        let dir = directories(root, &parts, !matches!(condition, Condition::Match(_)))?;
        return save(&dir, file, text, condition);
    }
    read(&directories(root, &parts, false)?, file, None)
}

fn read(dir: &OwnedFd, file: &OsStr, expected_sha256: Option<&str>) -> io::Result<String> {
    let fd = fs::openat(
        dir,
        file,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let f = File::from(fd);
    let meta = f.metadata()?;
    if !meta.is_file() {
        return Err(invalid("Expected a regular file"));
    }
    // Reject external hard links in an imported workspace as well as symlinks.
    use std::os::unix::fs::MetadataExt;
    if meta.nlink() != 1 {
        return Err(invalid("Linked files are not supported"));
    }
    let mut data = String::new();
    (&f).take(MAX_TEXT as u64 + 1).read_to_string(&mut data)?;
    if data.len() > MAX_TEXT {
        return Err(invalid("File exceeds 1 MiB"));
    }
    if let Some(hash) = expected_sha256 {
        if format!("{:x}", Sha256::digest(data.as_bytes())) != hash {
            return Err(invalid("File changed; reload before saving"));
        }
        // Detect replacement or modification while reading and hashing. External
        // writers are not covered by WRITES, so this is not a filesystem CAS.
        let opened = fs::fstat(&f)?;
        let modified = f.metadata()?.modified()?;
        let current = fs::statat(dir, file, AtFlags::SYMLINK_NOFOLLOW)?;
        if current.st_dev != opened.st_dev
            || current.st_ino != opened.st_ino
            || current.st_nlink != 1
            || current.st_size != data.len() as i64
            || modified != meta.modified()?
        {
            return Err(invalid("File changed; reload before saving"));
        }
    }
    Ok(data)
}

fn entries(root: &Path, parts: &[&OsStr]) -> io::Result<Vec<String>> {
    let dir = directories(root, parts, false)?;
    let mut names = Vec::new();
    for entry in Dir::read_from(&dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if name == "." || name == ".." || name.starts_with(TEMP_PREFIX) {
            continue;
        }
        let stat = match fs::statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(st) => st,
            Err(Errno::NOENT) => continue,
            Err(e) => return Err(e.into()),
        };
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::Directory => names.push(format!("{name}/")),
            FileType::RegularFile if stat.st_nlink == 1 => names.push(name.to_owned()),
            _ => continue,
        }
    }
    names.sort();
    Ok(names)
}

fn search(root: &Path, start: &[&OsStr], args: &Value) -> io::Result<String> {
    let pattern = args["pattern"]
        .as_str()
        .ok_or_else(|| invalid("Expected regex pattern"))?;
    let re = regex::Regex::new(pattern).map_err(|_| invalid("Invalid regular expression"))?;
    let glob = args["glob"].as_str().unwrap_or("");
    let filter = keepwork_mcp_protocol::glob_to_regex(glob);
    let limit = args
        .get("maxMatches")
        .or_else(|| args.get("maxResults"))
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 200) as usize;
    let start_path: std::path::PathBuf = start.iter().collect();
    let mut stack = vec![start_path.clone()];
    let mut hits = Vec::new();
    let mut visited = 0;
    let mut bytes = 0;
    while let Some(path) = stack.pop() {
        visited += 1;
        if visited > 8192 || bytes > 64 * 1024 * 1024 {
            hits.push("…search limit reached".to_string());
            break;
        }
        let components: Vec<_> = path.iter().collect();
        match entries(root, &components) {
            Ok(names) => {
                for name in names.into_iter().rev() {
                    stack.push(path.join(name));
                }
                continue;
            }
            Err(e) if e.raw_os_error() == Some(Errno::NOTDIR.raw_os_error()) => (),
            Err(e) if path == start_path => return Err(e),
            Err(_) => continue,
        }
        let display = path.to_string_lossy();
        if filter
            .as_ref()
            .is_some_and(|g| !g.is_match(&display) && !g.is_match(format!("./{display}").as_str()))
        {
            continue;
        }
        let text = match call(root, "read_file", &serde_json::json!({"path":display})) {
            Ok(text) => text,
            Err(e) if path == start_path => return Err(e),
            Err(_) => continue,
        };
        bytes += text.len();
        for (index, line) in text
            .lines()
            .enumerate()
            .filter(|(_, line)| re.is_match(line))
        {
            hits.push(format!(
                "{}:{}:{}",
                display,
                index + 1,
                line.chars().take(400).collect::<String>()
            ));
            if hits.len() == limit {
                hits.push("…max matches reached".into());
                return Ok(hits.join("\n"));
            }
        }
    }
    if hits.is_empty() {
        return Ok(format!(
            "No matches for /{pattern}/ under /workspace/{} (rust)",
            start_path.display()
        ));
    }
    Ok(hits.join("\n"))
}
