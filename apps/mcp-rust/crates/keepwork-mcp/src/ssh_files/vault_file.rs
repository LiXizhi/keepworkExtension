//! macOS credential files use a random local key and authenticated encryption.
//! Access to both the key and a credential file is sufficient to read it.
use super::{Secret, UNAVAILABLE};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const KEY_BYTES: usize = 32;
const STORE: &str = ".passwords";
const KEY_FILE: &str = "vault.key";

pub(in crate::ssh_files) fn store_path(home: &Path) -> PathBuf {
    home.join(STORE)
}

fn check_directory(path: &Path, restricted: u32) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & restricted != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn directory(home: &Path, create: bool) -> io::Result<PathBuf> {
    if create {
        DirBuilder::new().recursive(true).mode(0o700).create(home)?;
    }
    check_directory(home, 0o022)?;
    let dir = store_path(home);
    if create {
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    check_directory(&dir, 0o077)?;
    Ok(dir)
}

fn read_private(path: &Path, max: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    let mut content = Zeroizing::new(Vec::with_capacity(max + 1));
    file.take(max as u64 + 1).read_to_end(&mut content)?;
    if content.len() > max {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(content)
}

// Publish only complete files. If two callers initialize the store together,
// the first key wins and both callers use it.
fn create_private(dir: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = dir.join(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let result = file
        .write_all(bytes)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::hard_link(&temporary, path));
    let _ = fs::remove_file(temporary);
    result
}

fn cipher(dir: &Path, create: bool) -> io::Result<LessSafeKey> {
    let path = dir.join(KEY_FILE);
    let raw = match read_private(&path, KEY_BYTES) {
        Err(e) if create && e.kind() == ErrorKind::NotFound => {
            let mut fresh = Zeroizing::new([0; KEY_BYTES]);
            SystemRandom::new()
                .fill(&mut *fresh)
                .map_err(|_| io::Error::other("random key unavailable"))?;
            match create_private(dir, &path, &*fresh) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            read_private(&path, KEY_BYTES)?
        }
        result => result?,
    };
    UnboundKey::new(&AES_256_GCM, &raw)
        .map(LessSafeKey::new)
        .map_err(|_| ErrorKind::InvalidData.into())
}

pub(crate) fn set(home: &Path, account: &str, password: &str) -> Result<(), String> {
    let unavailable = |_| UNAVAILABLE.to_string();
    let dir = directory(home, true).map_err(unavailable)?;
    let key = cipher(&dir, true).map_err(unavailable)?;
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| UNAVAILABLE)?;
    let mut value = Zeroizing::new(Vec::with_capacity(
        password.len() + AES_256_GCM.tag_len() + NONCE_LEN,
    ));
    value.extend_from_slice(password.as_bytes());
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(account),
        &mut *value,
    )
    .map_err(|_| UNAVAILABLE)?;
    value.extend_from_slice(&nonce);
    create_private(&dir, &dir.join(account), &value).map_err(unavailable)
}

pub(crate) fn get(home: &Path, account: &str) -> Option<Secret> {
    let dir = directory(home, false).ok()?;
    let max = super::super::password::MAX_BYTES + AES_256_GCM.tag_len() + NONCE_LEN;
    let mut value = read_private(&dir.join(account), max).ok()?;
    let end = value.len().checked_sub(NONCE_LEN)?;
    let (encrypted, nonce) = value.split_at_mut(end);
    let plain = cipher(&dir, false)
        .ok()?
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).ok()?,
            Aad::from(account),
            encrypted,
        )
        .ok()?;
    Some(Secret::new(std::str::from_utf8(plain).ok()?.to_owned()))
}

pub(crate) fn delete(home: &Path, account: &str) -> Result<(), String> {
    match directory(home, false).and_then(|dir| fs::remove_file(dir.join(account))) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(UNAVAILABLE.into()),
    }
}

#[cfg(test)]
#[test]
fn encrypted_records_are_private_and_bound_to_their_account() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let home = std::env::temp_dir().join(format!("kp-vault-file-{}", uuid::Uuid::new_v4()));
    let secret = " 密码 with trailing space ";
    set(&home, "fixture-one", secret).unwrap();
    assert!(get(&home, "fixture-one").is_some_and(|s| *s == secret));
    let dir = home.join(STORE);
    assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o700);
    let first = dir.join("fixture-one");
    for path in [dir.join(KEY_FILE), first.clone()] {
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(!fs::read(path)
            .unwrap()
            .windows(secret.len())
            .any(|value| value == secret.as_bytes()));
    }
    let second = dir.join("fixture-two");
    fs::copy(&first, &second).unwrap();
    assert!(get(&home, "fixture-two").is_none());
    fs::remove_file(&second).unwrap();
    symlink(&first, &second).unwrap();
    assert!(get(&home, "fixture-two").is_none());
    fs::set_permissions(&first, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(get(&home, "fixture-one").is_none());
    fs::set_permissions(&first, fs::Permissions::from_mode(0o600)).unwrap();
    let mut modified = fs::read(&first).unwrap();
    modified[0] ^= 1;
    fs::write(&first, modified).unwrap();
    assert!(get(&home, "fixture-one").is_none());
    delete(&home, "fixture-one").unwrap();
    delete(&home, "fixture-one").unwrap();
    fs::remove_dir_all(home).unwrap();
}
