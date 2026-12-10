use rustix::fd::OwnedFd;
use rustix::fs::{self, AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_TEXT: usize = 1024 * 1024;
const TEMP_PREFIX: &str = ".kw-save-";
static TX: AtomicU64 = AtomicU64::new(0);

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

fn save(dir: &OwnedFd, name: &OsStr, text: &str) -> io::Result<String> {
    if text.len() > MAX_TEXT {
        return Err(invalid("File exceeds 1 MiB"));
    }
    match fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(st) if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile => {
            return Err(invalid("Expected a regular file"))
        }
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
        fs::renameat(dir, tmp.as_str(), dir, name)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::unlinkat(dir, tmp.as_str(), AtFlags::empty());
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
        return save(&directories(root, &parts, true)?, file, text);
    }
    let dir = directories(root, &parts, false)?;
    let fd = fs::openat(
        &dir,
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
    f.take(MAX_TEXT as u64 + 1).read_to_string(&mut data)?;
    if data.len() > MAX_TEXT {
        return Err(invalid("File exceeds 1 MiB"));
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
