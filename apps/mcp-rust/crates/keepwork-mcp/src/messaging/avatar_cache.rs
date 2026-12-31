//! Private, optional disk cache. Records contain raster bytes and scoped hashes,
//! never contact names, profile IDs, remote URLs or credentials.
use super::{avatar_image, policy::now_ms, refresh::atomic_json};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, io::Read, path::Path};

pub(super) const DIRECTORY: &str = "dingtalk-avatars-v1";
pub(super) const LIMIT: usize = 1000;
const MAX_RECORD: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    version: u8,
    key: String,
    image: Option<String>,
    checked_at: i64,
}

fn valid_key(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn directory(home: &Path, create: bool) -> Option<std::path::PathBuf> {
    let path = home.join(DIRECTORY);
    if create && !path.exists() {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        if let Err(error) = builder.create(&path) {
            if error.kind() != std::io::ErrorKind::AlreadyExists {
                return None;
            }
        }
    }
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return None;
    }
    Some(path)
}

pub(super) fn load(home: &Path) -> HashMap<String, (Option<String>, i64)> {
    let mut records = Vec::new();
    let Some(directory) = directory(home, false) else {
        return HashMap::new();
    };
    let Ok(files) = fs::read_dir(&directory) else {
        return HashMap::new();
    };
    for file in files.take(LIMIT * 2).flatten() {
        let name = file.file_name();
        let Some(key) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".json"))
            .filter(|key| valid_key(key))
        else {
            continue;
        };
        let path = file.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > MAX_RECORD {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() != 1 {
                continue;
            }
        }
        let mut bytes = Vec::new();
        if fs::File::open(&path)
            .and_then(|file| file.take(MAX_RECORD + 1).read_to_end(&mut bytes))
            .is_err()
            || bytes.len() as u64 > MAX_RECORD
        {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Record>(&bytes) else {
            continue;
        };
        if record.version != 1
            || record.key != key
            || record.checked_at <= 0
            || record.checked_at > now_ms() + 300_000
            || record
                .image
                .as_ref()
                .is_some_and(|image| !avatar_image::valid_inline(image))
        {
            continue;
        }
        records.push(record);
    }
    records.sort_by_key(|record| std::cmp::Reverse(record.checked_at));
    for old in records.iter().skip(LIMIT) {
        let _ = fs::remove_file(directory.join(format!("{}.json", old.key)));
    }
    records
        .into_iter()
        .take(LIMIT)
        .map(|record| (record.key, (record.image, record.checked_at)))
        .collect()
}

pub(super) fn save(
    home: &Path,
    key: &str,
    image: Option<&str>,
    checked_at: i64,
    evicted: Option<&str>,
) {
    if !valid_key(key) || image.is_some_and(|image| !avatar_image::valid_inline(image)) {
        return;
    }
    let Some(directory) = directory(home, true) else {
        return;
    };
    let record = Record {
        version: 1,
        key: key.into(),
        image: image.map(str::to_owned),
        checked_at,
    };
    if atomic_json(
        &directory.join(format!("{key}.json")),
        &serde_json::to_value(record).unwrap(),
    )
    .is_ok()
    {
        if let Some(old) = evicted.filter(|old| valid_key(old) && *old != key) {
            let _ = fs::remove_file(directory.join(format!("{old}.json")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("kw-avatar-cache-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        root
    }

    fn portrait() -> String {
        avatar_image::encode(image::DynamicImage::new_rgb8(80, 80)).unwrap()
    }

    #[test]
    fn persisted_bytes_survive_reopening_and_failed_refreshes_preserve_the_previous_file() {
        let root = root();
        let key = "a".repeat(64);
        let png = portrait();
        save(&root, &key, Some(&png), now_ms(), None);
        drop(load(&root));
        assert_eq!(load(&root)[&key].0.as_deref(), Some(png.as_str()));
        save(
            &root,
            &key,
            Some("https://untrusted.example/avatar.png"),
            now_ms(),
            None,
        );
        assert_eq!(load(&root)[&key].0.as_deref(), Some(png.as_str()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(root.join(DIRECTORY))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(root.join(DIRECTORY).join(format!("{key}.json")))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn skips_corrupt_mismatched_oversized_and_future_records_and_preserves_negative_entries() {
        let root = root();
        let key = "a".repeat(64);
        save(&root, &key, None, now_ms(), None);
        assert!(load(&root)[&key].0.is_none());
        let path = root.join(DIRECTORY).join(format!("{key}.json"));
        for record in [
            b"broken".to_vec(),
            vec![b' '; MAX_RECORD as usize + 1],
            serde_json::to_vec(&Record {
                version: 1,
                key: "b".repeat(64),
                image: Some(portrait()),
                checked_at: now_ms(),
            })
            .unwrap(),
            serde_json::to_vec(&Record {
                version: 1,
                key: key.clone(),
                image: Some(portrait()),
                checked_at: now_ms() + 3_600_000,
            })
            .unwrap(),
        ] {
            fs::write(&path, record).unwrap();
            assert!(load(&root).is_empty());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unavailable_storage_does_not_fail_and_eviction_only_removes_a_scoped_cache_file() {
        let root = root();
        let old = "a".repeat(64);
        let new = "b".repeat(64);
        save(&root, &old, Some(&portrait()), now_ms(), None);
        save(&root, &new, Some(&portrait()), now_ms(), Some(&old));
        assert_eq!(load(&root).keys().cloned().collect::<Vec<_>>(), [new]);
        assert!(load(&root.join("missing")).is_empty());
        save(&root.join("missing"), &old, None, now_ms(), None);
        save(&root, "../escape", None, now_ms(), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_cache_directory_or_record_symlinks() {
        use std::os::unix::fs::symlink;
        let root = root();
        let outside = root.join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, root.join(DIRECTORY)).unwrap();
        save(&root, &"a".repeat(64), Some(&portrait()), now_ms(), None);
        assert!(load(&root).is_empty());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_file(root.join(DIRECTORY)).unwrap();
        save(&root, &"a".repeat(64), Some(&portrait()), now_ms(), None);
        let path = root
            .join(DIRECTORY)
            .join(format!("{}.json", "a".repeat(64)));
        fs::rename(&path, outside.join("record")).unwrap();
        symlink(outside.join("record"), path).unwrap();
        assert!(load(&root).is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
