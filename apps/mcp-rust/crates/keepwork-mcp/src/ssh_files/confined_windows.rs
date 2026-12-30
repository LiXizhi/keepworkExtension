//! Windows local shares. Traverse one component per NT open, using the
//! already-open parent as the root of the lookup.
use super::path_rules::{parts, private_name};
use super::{error, MAX_FILE};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FileFullDirectoryInformation, NtCreateFile, NtQueryDirectoryFile, FILE_DIRECTORY_FILE,
    FILE_FULL_DIR_INFORMATION, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
    FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{
    OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, STATUS_NO_MORE_FILES, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

const LINK: u32 = FILE_ATTRIBUTE_REPARSE_POINT;
const UNLISTED: u32 = LINK | FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;

pub struct Root {
    file: File,
    path: PathBuf,
    identity: (u64, u64),
    root_listing: Mutex<()>,
}

fn valid_name(name: &str) -> bool {
    !private_name(name)
        && !name.is_empty()
        && !name.contains(['/', '\\', ':', '%', '<', '>', '"', '|', '?', '*'])
        && !name.ends_with([' ', '.'])
}

fn path_of(file: &File) -> Result<PathBuf, String> {
    let mut buffer = vec![0u16; 512];
    loop {
        // The normalized, volume-GUID path resolves DOS aliases and drive letters.
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                VOLUME_NAME_GUID | FILE_NAME_NORMALIZED,
            )
        } as usize;
        match count {
            0 | 32768.. => return Err(error()),
            n if n < buffer.len() => {
                return Ok(PathBuf::from(OsString::from_wide(&buffer[..n])));
            }
            n => buffer.resize(n + 1, 0),
        }
    }
}

fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION, String> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(error());
    }
    Ok(info)
}

fn identity(info: &BY_HANDLE_FILE_INFORMATION) -> (u64, u64) {
    (
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    )
}

fn open_child(
    parent: &File,
    name: &str,
    directory: bool,
    access: u32,
    shared: bool,
) -> Result<File, String> {
    if !valid_name(name) {
        return Err(error());
    }
    let wide: Vec<u16> = name.encode_utf16().collect();
    let length = (wide.len() * size_of::<u16>()) as u16;
    let name_string = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_ptr().cast_mut(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name_string,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: null(),
        SecurityQualityOfService: null(),
    };
    let mut handle = null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    let kind = if directory {
        FILE_DIRECTORY_FILE
    } else {
        FILE_NON_DIRECTORY_FILE
    };
    // FILE_OPEN only. With one relative component, OPEN_REPARSE_POINT lets us
    // reject any reparse tag on the object without following it.
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attributes,
            &mut status,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_OPEN,
            kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if result < 0 {
        return Err(error());
    }
    let file = unsafe { File::from_raw_handle(handle) };
    let info = info(&file)?;
    let denied = if shared { UNLISTED } else { LINK };
    if info.dwFileAttributes & denied != 0 || (!directory && info.nNumberOfLinks != 1) {
        return Err(error());
    }
    // A DOS short name must not bypass the sensitive-name filter.
    if !path_of(&file)?
        .file_name()
        .and_then(|part| part.to_str())
        .is_some_and(|actual| valid_name(actual) && actual.eq_ignore_ascii_case(name))
    {
        return Err(error());
    }
    Ok(file)
}

fn directory_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    options
}

fn normalized_existing(path: &Path) -> Result<PathBuf, String> {
    match directory_options().open(path) {
        Ok(file) => path_of(&file),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let name = path.file_name().ok_or_else(error)?;
            Ok(normalized_existing(path.parent().ok_or_else(error)?)?.join(name))
        }
        Err(_) => Err(error()),
    }
}

impl Root {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut components = path.components();
        let drive = match components.next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => drive as char,
                _ => return Err(error()),
            },
            _ => return Err(error()),
        };
        if components.next() != Some(Component::RootDir) {
            return Err(error());
        }
        let mut file = directory_options()
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(format!(r"\\?\{drive}:\"))
            .map_err(|_| error())?;
        if info(&file)?.dwFileAttributes & LINK != 0 || path_of(&file)?.components().count() != 2 {
            return Err(error());
        }
        // The persisted identity uses the volume serial and 64-bit file ID.
        // NTFS guarantees the required file ID semantics.
        let mut fs_name = [0u16; 16];
        if unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        } == 0
            || String::from_utf16_lossy(&fs_name[..4]) != "NTFS"
            || fs_name[4] != 0
        {
            return Err(error());
        }
        let mut depth = 0;
        let mut components = components.peekable();
        while let Some(component) = components.next() {
            let Component::Normal(name) = component else {
                return Err(error());
            };
            let name = name.to_str().ok_or_else(error)?;
            if depth == 0
                && [
                    "Windows",
                    "Program Files",
                    "Program Files (x86)",
                    "ProgramData",
                    "System Volume Information",
                    "$Recycle.Bin",
                ]
                .iter()
                .any(|blocked| name.eq_ignore_ascii_case(blocked))
            {
                return Err(error());
            }
            let access = if components.peek().is_some() {
                FILE_TRAVERSE
            } else {
                FILE_TRAVERSE | FILE_LIST_DIRECTORY
            };
            file = open_child(&file, name, true, access, false)?;
            depth += 1;
        }
        let path = path_of(&file)?;
        if depth == 0
            || crate::config::home_dir()
                .and_then(|home| normalized_existing(&home).ok())
                .is_some_and(|home| home.starts_with(&path))
        {
            return Err(error());
        }
        let identity = identity(&info(&file)?);
        Ok(Self {
            file,
            path,
            identity,
            root_listing: Mutex::new(()),
        })
    }

    pub fn same(&self, path: &Path) -> bool {
        Self::open(path).is_ok_and(|root| root.identity == self.identity)
    }

    pub(super) fn identity(&self) -> (u64, u64) {
        self.identity
    }

    pub(super) fn overlaps(&self, path: &Path) -> Result<bool, String> {
        let path = normalized_existing(path)?;
        Ok(path.starts_with(&self.path) || self.path.starts_with(path))
    }

    fn resolve(&self, path: &str, directory: bool) -> Result<File, String> {
        let names = parts(path)?;
        if names.is_empty() && !directory {
            return Err(error());
        }
        let mut file = self.file.try_clone().map_err(|_| error())?;
        for (index, name) in names.iter().enumerate() {
            let (is_dir, access) = if index + 1 < names.len() {
                (true, FILE_TRAVERSE)
            } else if directory {
                (true, FILE_LIST_DIRECTORY)
            } else {
                (false, FILE_READ_DATA)
            };
            file = open_child(&file, name, is_dir, access, true)?;
        }
        Ok(file)
    }

    fn still_at(&self, path: &str, directory: bool, expected: (u64, u64)) -> Result<(), String> {
        if identity(&info(&self.resolve(path, directory)?)?) != expected {
            return Err(error());
        }
        Ok(())
    }

    pub fn list(&self, path: &str) -> Result<(Vec<Value>, bool), String> {
        // Duplicating the pinned root handle shares its enumeration cursor.
        let _root_listing = if path.is_empty() {
            Some(self.root_listing.lock().map_err(|_| error())?)
        } else {
            None
        };
        let file = self.resolve(path, true)?;
        let expected = identity(&info(&file)?);
        let mut entries = Vec::new();
        let mut scanned = 0;
        // An aligned buffer holds one FILE_FULL_DIR_INFORMATION and its UTF-16 name.
        let mut buffer = [0u64; 80];
        let header = offset_of!(FILE_FULL_DIR_INFORMATION, FileName);
        loop {
            let mut status = IO_STATUS_BLOCK::default();
            let result = unsafe {
                NtQueryDirectoryFile(
                    file.as_raw_handle(),
                    null_mut(),
                    None,
                    null(),
                    &mut status,
                    buffer.as_mut_ptr().cast(),
                    size_of_val(&buffer) as u32,
                    FileFullDirectoryInformation,
                    true,
                    null(),
                    scanned == 0,
                )
            };
            if result == STATUS_NO_MORE_FILES {
                break;
            }
            if result < 0
                || status.Information < header
                || status.Information > size_of_val(&buffer)
            {
                return Err(error());
            }
            scanned += 1;
            if scanned > 4096 {
                break;
            }
            let entry = unsafe { &*buffer.as_ptr().cast::<FILE_FULL_DIR_INFORMATION>() };
            let len = entry.FileNameLength as usize;
            if len % 2 != 0 || header + len > status.Information {
                return Err(error());
            }
            if entry.FileAttributes & UNLISTED != 0 {
                continue;
            }
            let wide = unsafe {
                std::slice::from_raw_parts(
                    buffer.as_ptr().cast::<u8>().add(header).cast::<u16>(),
                    len / 2,
                )
            };
            let Ok(name) = String::from_utf16(wide) else {
                continue;
            };
            let directory = entry.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
            if open_child(&file, &name, directory, 0, true).is_ok() {
                entries.push(json!({"name":name,"directory":directory}));
            }
        }
        entries.sort_by(|a, b| {
            b["directory"]
                .as_bool()
                .cmp(&a["directory"].as_bool())
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        self.still_at(path, true, expected)?;
        Ok((entries, scanned > 4096))
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        self.read_limited(path, MAX_FILE)
    }

    pub(super) fn read_limited(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        let file = self.resolve(path, false)?;
        let before = info(&file)?;
        let size = |info: &BY_HANDLE_FILE_INFORMATION| {
            (u64::from(info.nFileSizeHigh) << 32) | u64::from(info.nFileSizeLow)
        };
        if size(&before) > limit as u64 {
            return Err("ssh-file-too-large".into());
        }
        let mut bytes = Vec::new();
        (&file)
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| error())?;
        let after = info(&file)?;
        if bytes.len() > limit
            || bytes.len() as u64 != size(&before)
            || size(&before) != size(&after)
            || before.ftLastWriteTime.dwHighDateTime != after.ftLastWriteTime.dwHighDateTime
            || before.ftLastWriteTime.dwLowDateTime != after.ftLastWriteTime.dwLowDateTime
            || after.nNumberOfLinks != 1
            || after.dwFileAttributes & UNLISTED != 0
        {
            return Err(error());
        }
        self.still_at(path, false, identity(&before))?;
        Ok(bytes)
    }
}
