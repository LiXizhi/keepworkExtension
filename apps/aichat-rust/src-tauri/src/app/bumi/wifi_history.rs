//! Persistent local history of Wi-Fi credentials used for Bumi BLE provisioning.
//! Stored atomically inside `AppCore.profile_dir` (`bumi-wifi-credentials.json`).

use crate::app::state::AppCore;
use crate::files::atomic_json_write;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

const FILE_NAME: &str = "bumi-wifi-credentials.json";
const MAX_ENTRIES: usize = 20;
const MAX_SSID_BYTES: usize = 255;
const MAX_PASSWORD_BYTES: usize = 255;
const MAX_ROBOT_NAME_BYTES: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedWifiRobot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    pub(super) ip: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedWifiCredential {
    pub(super) ssid: String,
    #[serde(default)]
    pub(super) password: String,
    #[serde(default = "default_use_encryption")]
    pub(super) use_encryption: bool,
    #[serde(default)]
    pub(super) updated_at: i64,
}

fn default_use_encryption() -> bool {
    true
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredWifiCredentials {
    #[serde(default = "default_version")]
    version: u8,
    #[serde(default)]
    credentials: Vec<SavedWifiCredential>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_robot: Option<SavedWifiRobot>,
}

fn default_version() -> u8 {
    1
}

pub(super) fn store_path(app: &AppHandle) -> PathBuf {
    app.state::<Arc<AppCore>>().profile_dir.join(FILE_NAME)
}

fn normalize(entries: Vec<SavedWifiCredential>) -> Vec<SavedWifiCredential> {
    let mut sorted = entries;
    sorted.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| left.ssid.cmp(&right.ssid))
    });
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for mut item in sorted {
        let trimmed = item.ssid.trim().to_owned();
        if trimmed.is_empty()
            || trimmed.len() > MAX_SSID_BYTES
            || item.password.len() > MAX_PASSWORD_BYTES
        {
            continue;
        }
        if !seen.insert(trimmed.clone()) {
            continue;
        }
        item.ssid = trimmed;
        result.push(item);
        if result.len() >= MAX_ENTRIES {
            break;
        }
    }
    result
}

fn load_stored(path: &Path) -> StoredWifiCredentials {
    let Ok(raw) = fs::read_to_string(path) else {
        return StoredWifiCredentials::default();
    };
    if let Ok(mut stored) = serde_json::from_str::<StoredWifiCredentials>(&raw) {
        stored.credentials = normalize(stored.credentials);
        stored.last_robot = normalize_robot(stored.last_robot);
        return stored;
    }
    if let Ok(list) = serde_json::from_str::<Vec<SavedWifiCredential>>(&raw) {
        return StoredWifiCredentials {
            version: 1,
            credentials: normalize(list),
            last_robot: None,
        };
    }
    StoredWifiCredentials::default()
}

fn normalize_robot(robot: Option<SavedWifiRobot>) -> Option<SavedWifiRobot> {
    let mut robot = robot?;
    robot.ip = robot.ip.trim().to_owned();
    let ip = robot.ip.parse::<std::net::Ipv4Addr>().ok()?;
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
        return None;
    }
    robot.name = robot.name.and_then(|name| {
        let trimmed = name.trim();
        (!trimmed.is_empty() && trimmed.len() <= MAX_ROBOT_NAME_BYTES).then(|| trimmed.to_owned())
    });
    Some(robot)
}

pub(super) fn load(path: &Path) -> Vec<SavedWifiCredential> {
    load_stored(path).credentials
}

pub(super) fn load_last_robot(path: &Path) -> Option<SavedWifiRobot> {
    load_stored(path).last_robot
}

fn persist(path: &Path, credentials: &[SavedWifiCredential]) -> Result<(), String> {
    persist_with_robot(path, credentials, load_last_robot(path))
}

fn persist_with_robot(
    path: &Path,
    credentials: &[SavedWifiCredential],
    last_robot: Option<SavedWifiRobot>,
) -> Result<(), String> {
    atomic_json_write(
        path,
        &StoredWifiCredentials {
            version: 1,
            credentials: credentials.to_vec(),
            last_robot,
        },
    )
}

pub(super) fn record_last_robot(
    path: &Path,
    name: Option<&str>,
    ip: std::net::Ipv4Addr,
) -> Result<(), String> {
    let stored = load_stored(path);
    let robot = normalize_robot(Some(SavedWifiRobot {
        name: name.map(ToOwned::to_owned),
        ip: ip.to_string(),
    }))
    .ok_or("机器人连接目标无效，无法保存。")?;
    persist_with_robot(path, &stored.credentials, Some(robot))
}

pub(super) fn clear_last_robot(path: &Path) -> Result<(), String> {
    let stored = load_stored(path);
    persist_with_robot(path, &stored.credentials, None)
}

pub(super) fn record(
    path: &Path,
    ssid: &str,
    password: &str,
    use_encryption: bool,
) -> Result<Vec<SavedWifiCredential>, String> {
    record_at(
        path,
        ssid,
        password,
        use_encryption,
        chrono::Utc::now().timestamp_millis(),
    )
}

fn record_at(
    path: &Path,
    ssid: &str,
    password: &str,
    use_encryption: bool,
    updated_at: i64,
) -> Result<Vec<SavedWifiCredential>, String> {
    let trimmed = ssid.trim();
    if trimmed.is_empty() {
        return Err("Wi-Fi 名称（SSID）不能为空。".into());
    }
    if trimmed.len() > MAX_SSID_BYTES {
        return Err("Wi-Fi 名称过长，无法保存。".into());
    }
    if password.len() > MAX_PASSWORD_BYTES {
        return Err("Wi-Fi 密码过长，无法保存。".into());
    }
    let mut entries = load(path);
    entries.retain(|item| item.ssid != trimmed);
    entries.insert(
        0,
        SavedWifiCredential {
            ssid: trimmed.to_owned(),
            password: password.to_owned(),
            use_encryption,
            updated_at,
        },
    );
    let normalized = normalize(entries);
    persist(path, &normalized)?;
    Ok(normalized)
}

pub(super) fn delete(path: &Path, ssid: &str) -> Result<Vec<SavedWifiCredential>, String> {
    let trimmed = ssid.trim();
    let mut entries = load(path);
    entries.retain(|item| item.ssid != trimmed);
    persist(path, &entries)?;
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use uuid::Uuid;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let dir = env::temp_dir().join(format!("keepwork-wifi-history-{}", Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn records_deduplicates_orders_and_deletes_wifi_credentials() {
        let dir = TempDir::new();
        let file = dir.0.join(FILE_NAME);
        assert!(load(&file).is_empty());

        let list = record_at(&file, " Office_2.4G ", "pass-1", true, 1000).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].ssid, "Office_2.4G");
        assert_eq!(list[0].password, "pass-1");
        assert!(list[0].use_encryption);

        let list = record_at(&file, "Lab_Open", "", false, 2000).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].ssid, "Lab_Open");
        assert_eq!(list[0].password, "");
        assert!(!list[0].use_encryption);
        assert_eq!(list[1].ssid, "Office_2.4G");

        // Updating an existing SSID refreshes password, encryption flag, and moves it to top.
        let list = record_at(&file, "Office_2.4G", "pass-2", true, 3000).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].ssid, "Office_2.4G");
        assert_eq!(list[0].password, "pass-2");
        assert_eq!(list[1].ssid, "Lab_Open");

        // Reloading from disk preserves exact persisted credentials.
        assert_eq!(load(&file), list);

        let after_delete = delete(&file, "Office_2.4G").unwrap();
        assert_eq!(after_delete.len(), 1);
        assert_eq!(after_delete[0].ssid, "Lab_Open");
        assert_eq!(load(&file), after_delete);
    }

    #[test]
    fn reconnect_target_survives_reload_and_credential_updates_until_explicitly_cleared() {
        let dir = TempDir::new();
        let file = dir.0.join(FILE_NAME);
        let credentials = record_at(&file, "Office_2.4G", "secret", true, 1000).unwrap();
        let ip = std::net::Ipv4Addr::new(192, 168, 1, 50);

        record_last_robot(&file, Some(" NTX-Target "), ip).unwrap();
        assert_eq!(
            load_last_robot(&file),
            Some(SavedWifiRobot {
                name: Some("NTX-Target".into()),
                ip: ip.to_string(),
            })
        );
        record_at(&file, "Lab_Open", "", false, 2000).unwrap();
        assert_eq!(
            load_last_robot(&file).unwrap().name.as_deref(),
            Some("NTX-Target")
        );

        clear_last_robot(&file).unwrap();
        assert_eq!(load_last_robot(&file), None);
        assert_eq!(load(&file).len(), 2);
        assert!(load(&file)
            .iter()
            .any(|item| item.ssid == credentials[0].ssid));

        record_last_robot(&file, None, ip).unwrap();
        assert_eq!(load_last_robot(&file).unwrap().name, None);
        fs::write(&file, r#"{"version":1,"credentials":[]}"#).unwrap();
        assert_eq!(load_last_robot(&file), None);
    }

    #[test]
    fn caps_history_length_and_recovers_from_corrupt_or_invalid_inputs() {
        let dir = TempDir::new();
        let file = dir.0.join(FILE_NAME);

        assert!(record_at(&file, "   ", "secret", true, 1).is_err());

        for i in 0..25 {
            record_at(
                &file,
                &format!("WiFi_{i:02}"),
                &format!("pwd_{i:02}"),
                true,
                1000 + i,
            )
            .unwrap();
        }
        let saved = load(&file);
        assert_eq!(saved.len(), MAX_ENTRIES);
        assert_eq!(saved[0].ssid, "WiFi_24");
        assert_eq!(saved[MAX_ENTRIES - 1].ssid, "WiFi_05");

        fs::write(&file, "{corrupt json").unwrap();
        assert!(load(&file).is_empty());
    }
}
