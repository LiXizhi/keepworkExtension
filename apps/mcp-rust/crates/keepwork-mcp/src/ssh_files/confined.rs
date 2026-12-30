//! POSIX descriptor-relative access. Never resolve a client path via another root.
use super::{error, MAX_FILE};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub struct Root {
    file: File,
    identity: (u64, u64),
}

fn private_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || name.len() > 180
        || name.chars().any(|c| c.is_control())
        || [
            "id_rsa",
            "id_ed25519",
            "authorized_keys",
            "known_hosts",
            "credentials",
            "auth.json",
        ]
        .contains(&lower.as_str())
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

fn parts(path: &str) -> Result<Vec<&str>, String> {
    if path.len() > 1024 || path.contains(['\\', ':', '%', '\0']) || path.starts_with('/') {
        return Err(error());
    }
    if path.is_empty() {
        return Ok(vec![]);
    }
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() > 24
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == ".." || private_name(part))
    {
        return Err(error());
    }
    Ok(parts)
}

fn open_at(fd: i32, name: &str, directory: bool) -> Result<File, String> {
    let name = CString::new(name).map_err(|_| error())?;
    let flags = libc::O_RDONLY
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    // The directory descriptor pins the parent across renames. O_NOFOLLOW is
    // applied to every component, not just the final filename.
    let fd = unsafe { libc::openat(fd, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file.metadata().map_err(|_| error())?;
    if directory && !meta.is_dir() || !directory && (!meta.is_file() || meta.nlink() != 1) {
        return Err(error());
    }
    Ok(file)
}

impl Root {
    pub fn open(path: &Path) -> Result<Self, String> {
        if !path.is_absolute()
            || path.parent().is_none()
            || crate::config::home_dir().is_some_and(|home| home.starts_with(path))
            || ["/etc", "/private/etc", "/proc", "/sys", "/dev"]
                .iter()
                .any(|base| path.starts_with(base))
        {
            return Err(error());
        }
        let mut file = File::open("/").map_err(|_| error())?;
        for component in path.components().skip(1) {
            let std::path::Component::Normal(name) = component else {
                return Err(error());
            };
            if private_name(name.to_str().ok_or_else(error)?) {
                return Err(error());
            }
            file = open_at(file.as_raw_fd(), name.to_str().ok_or_else(error)?, true)?;
        }
        let meta = file.metadata().map_err(|_| error())?;
        Ok(Self {
            file,
            identity: (meta.dev(), meta.ino()),
        })
    }
    pub fn same(&self, path: &Path) -> bool {
        Self::open(path).is_ok_and(|root| root.identity == self.identity)
    }
    pub(super) fn identity(&self) -> (u64, u64) {
        self.identity
    }
    fn resolve(&self, path: &str, directory: bool) -> Result<File, String> {
        let names = parts(path)?;
        if names.is_empty() {
            if !directory {
                return Err(error());
            }
            // dup/try_clone shares the directory cursor. Each page needs a fresh scan.
            return open_at(self.file.as_raw_fd(), ".", true);
        }
        let mut file = self.file.try_clone().map_err(|_| error())?;
        for (index, name) in names.iter().enumerate() {
            file = open_at(
                file.as_raw_fd(),
                name,
                directory || index + 1 != names.len(),
            )?;
        }
        Ok(file)
    }
    fn still_at(&self, path: &str, directory: bool, file: &File) -> Result<(), String> {
        let current = self
            .resolve(path, directory)?
            .metadata()
            .map_err(|_| error())?;
        let pinned = file.metadata().map_err(|_| error())?;
        if current.dev() != pinned.dev() || current.ino() != pinned.ino() {
            return Err(error());
        }
        Ok(())
    }
    pub fn list(&self, path: &str) -> Result<(Vec<serde_json::Value>, bool), String> {
        let file = self.resolve(path, true)?;
        // fdopendir owns the duplicated descriptor until closedir below.
        let duplicate = unsafe { libc::dup(file.as_raw_fd()) };
        if duplicate < 0 {
            return Err(error());
        }
        let dir = unsafe { libc::fdopendir(duplicate) };
        if dir.is_null() {
            unsafe {
                libc::close(duplicate);
            }
            return Err(error());
        }
        let mut names = Vec::new();
        let mut scanned = 0;
        loop {
            let entry = unsafe { libc::readdir(dir) };
            if entry.is_null() {
                break;
            }
            scanned += 1;
            if scanned > 4096 {
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            if name.is_empty() || private_name(&name) || name.contains(['/', '\\', ':', '%']) {
                continue;
            }
            let name_c = match CString::new(name.as_str()) {
                Ok(name) => name,
                Err(_) => continue,
            };
            let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe {
                libc::fstatat(
                    file.as_raw_fd(),
                    name_c.as_ptr(),
                    info.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            } != 0
            {
                continue;
            }
            let info = unsafe { info.assume_init() };
            let kind = info.st_mode & libc::S_IFMT;
            if kind != libc::S_IFDIR && (kind != libc::S_IFREG || info.st_nlink != 1) {
                continue;
            }
            names.push(serde_json::json!({"name":name,"directory":kind == libc::S_IFDIR}));
        }
        unsafe {
            libc::closedir(dir);
        }
        names.sort_by(|a, b| {
            b["directory"]
                .as_bool()
                .cmp(&a["directory"].as_bool())
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        self.still_at(path, true, &file)?;
        Ok((names, scanned > 4096))
    }
    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        self.read_limited(path, MAX_FILE)
    }
    pub(super) fn read_limited(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        let file = self.resolve(path, false)?;
        let before = file.metadata().map_err(|_| error())?;
        if before.len() > limit as u64 {
            return Err("ssh-file-too-large".into());
        }
        let mut bytes = Vec::new();
        (&file)
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| error())?;
        let after = file.metadata().map_err(|_| error())?;
        if bytes.len() > limit
            || before.dev() != after.dev()
            || before.ino() != after.ino()
            || before.len() != after.len()
            || before.mtime() != after.mtime()
            || before.mtime_nsec() != after.mtime_nsec()
            || after.nlink() != 1
        {
            return Err(error());
        }
        self.still_at(path, false, &file)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn rejects_all_alternate_roots_links_and_special_paths() {
        let base = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let base = base
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .join(base.file_name().unwrap());
        std::fs::create_dir_all(base.join("shared/sub")).unwrap();
        std::fs::write(base.join("secret"), b"private").unwrap();
        std::fs::write(base.join("shared/sub/ok.txt"), b"allowed").unwrap();
        symlink(base.join("secret"), base.join("shared/link")).unwrap();
        symlink(base.join("shared/sub"), base.join("shared/inside-link")).unwrap();
        std::fs::hard_link(base.join("secret"), base.join("shared/hard")).unwrap();
        let root = Root::open(&base.join("shared")).unwrap();
        assert_eq!(root.read("sub/ok.txt").unwrap(), b"allowed");
        for path in [
            "../secret",
            "/etc/passwd",
            "C:/file",
            "a\\b",
            "%2e%2e/secret",
            ".env",
            "link",
            "inside-link/ok.txt",
            "hard",
            "sub//ok.txt",
            "sub/./ok.txt",
        ] {
            assert!(root.read(path).is_err(), "{path}");
        }
        assert_eq!(root.list("").unwrap().0.len(), 1);
        assert_eq!(root.list("").unwrap().0.len(), 1, "refresh the same root");
        let pinned = root.resolve("sub/ok.txt", false).unwrap();
        std::fs::rename(base.join("shared/sub"), base.join("moved-sub")).unwrap();
        std::fs::create_dir_all(base.join("shared/sub")).unwrap();
        std::fs::write(base.join("shared/sub/ok.txt"), b"replaced").unwrap();
        assert!(root.still_at("sub/ok.txt", false, &pinned).is_err());
        std::fs::rename(base.join("shared"), base.join("old")).unwrap();
        std::fs::create_dir(base.join("shared")).unwrap();
        assert!(!root.same(&base.join("shared")));
        std::fs::remove_dir_all(base).unwrap();
    }
}
