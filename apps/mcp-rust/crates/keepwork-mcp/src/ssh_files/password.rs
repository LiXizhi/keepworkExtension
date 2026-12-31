//! A credential belongs to one saved target. Keep the old, strict profile
//! schema readable by downlevel daemons. The opaque revision contains a random
//! lookup nonce and a separate edit nonce, never a password or password hash.
//! An older writer rotating the revision naturally disables automatic login.
use super::client::Profile;
use super::vault::{self, Secret};
use super::{error, exports};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const INVALID: &str = "ssh-password-invalid";
pub(super) const MAX_BYTES: usize = 1024;

pub(super) fn valid(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_BYTES && !value.contains(['\r', '\n', '\0'])
}

fn nonce(profile: &Profile) -> Option<(&str, Uuid)> {
    let (format, rest) = profile.revision.split_once('.')?;
    if !matches!(format, "p1" | "p2") {
        return None;
    }
    let (key, revision) = rest.split_once('.')?;
    Uuid::parse_str(revision).ok()?;
    Some((format, Uuid::parse_str(key).ok()?))
}

pub(super) fn saved(profile: &Profile) -> bool {
    nonce(profile).is_some_and(|(format, _)| format == vault::FORMAT)
}

pub(super) fn retired_keychain_password(profile: &Profile) -> bool {
    cfg!(target_os = "macos") && nonce(profile).is_some_and(|(format, _)| format == "p1")
}

fn account(profile: &Profile) -> Option<String> {
    let (format, key) = nonce(profile)?;
    if format != vault::FORMAT {
        return None;
    }
    let mut hash = Sha256::new();
    for field in [&profile.owner, &profile.id, &profile.user, &profile.host] {
        hash.update(field.as_bytes());
        hash.update([0]);
    }
    hash.update(profile.port.to_be_bytes());
    hash.update(key.as_bytes());
    Some(format!("{:x}", hash.finalize()))
}

pub(super) enum Change {
    Keep,
    Forget,
    Set(Secret),
}

impl Change {
    pub fn parse(value: Value) -> Result<Self, String> {
        if !vault::SUPPORTED {
            return Err(vault::UNSUPPORTED.into());
        }
        match value {
            Value::Null => Ok(Self::Forget),
            Value::String(s) if valid(&s) => Ok(Self::Set(Secret::new(s))),
            _ => Err(INVALID.into()),
        }
    }

    pub fn revise(&self, profile: &mut Profile, previous: Option<&Profile>) {
        let key = match self {
            Self::Set(_) => Some((vault::FORMAT, Uuid::new_v4())),
            Self::Keep => previous
                .filter(|old| {
                    old.id == profile.id
                        && old.owner == profile.owner
                        && old.user == profile.user
                        && old.host == profile.host
                        && old.port == profile.port
                })
                .and_then(nonce),
            Self::Forget => None,
        };
        let revision = Uuid::new_v4();
        profile.revision = match key {
            Some((format, key)) => format!("{format}.{key}.{revision}"),
            None => revision.to_string(),
        };
    }

    // Serialize writers in Manager. OS prompts may block, so neither the
    // Tokio worker nor the profile read lock waits inside the native API.
    pub async fn persist(
        self,
        home: PathBuf,
        id: String,
        before: Vec<Profile>,
        after: Vec<Profile>,
    ) -> Result<Vec<Profile>, String> {
        tokio::task::spawn_blocking(move || {
            let old = before.iter().find(|p| p.id == id).and_then(account);
            let new = after.iter().find(|p| p.id == id).and_then(account);
            let write = |profiles: &[Profile]| {
                exports::write(&home, &home.join("profiles.json"), &profiles)
            };
            // Stage replacements under a fresh name. A failed write must not
            // change the credential referenced by the previous configuration.
            if let Self::Set(secret) = self {
                vault::set(&home, new.as_deref().ok_or_else(error)?, &secret)?;
            }
            let restore = || {
                if let Some(key) = new.as_deref().filter(|_| old != new) {
                    let _ = vault::delete(&home, key);
                }
            };
            if let Err(e) = write(&after) {
                restore();
                return Err(e);
            }
            if let Some(key) = old.as_deref().filter(|_| old != new) {
                if let Err(e) = vault::delete(&home, key) {
                    write(&before)?;
                    restore();
                    return Err(e);
                }
            }
            Ok(after)
        })
        .await
        .map_err(|_| error())?
    }
}

// Only the direct transports can construct this one-shot request. The secret
// stays in local storage until OpenSSH actually asks for account authentication.
pub(super) struct Login {
    home: PathBuf,
    key: String,
    prompt: String,
}

impl Login {
    pub fn for_profile(home: &Path, profile: &Profile) -> Result<Self, String> {
        if !vault::SUPPORTED {
            return Err(vault::UNSUPPORTED.into());
        }
        Ok(Self {
            home: home.to_owned(),
            key: account(profile).ok_or(vault::UNAVAILABLE)?,
            prompt: format!(
                "{}@{}'s password:",
                profile.user,
                profile.host.to_ascii_lowercase()
            ),
        })
    }

    pub async fn answer(login: &mut Option<Self>, prompt: &str) -> Option<Secret> {
        if login.as_ref()?.prompt != prompt.trim_end() {
            return None;
        }
        let Self { home, key, .. } = login.take()?;
        tokio::task::spawn_blocking(move || vault::get(&home, &key))
            .await
            .ok()
            .flatten()
            .filter(|s| valid(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh_files::{available, Manager};
    use serde_json::json;

    const SECRET: &str = " test 账号 password ";
    const PROMPT: &str = "reader@example.invalid's password: ";

    fn profile() -> Profile {
        serde_json::from_value(json!({"id":"fixture","name":"Host","owner":"alice",
            "user":"reader","host":"example.invalid","port":22}))
        .unwrap()
    }

    #[test]
    fn validate_secrets_and_scope_keys() {
        for invalid in [
            json!(""),
            json!("a\nb"),
            json!("a\rb"),
            json!("a\0b"),
            json!(false),
            json!("文".repeat(342)),
        ] {
            assert!(matches!(Change::parse(invalid), Err(e) if e == INVALID));
        }
        assert!(Change::parse(json!("a".repeat(1024))).is_ok());
        let mut p = profile();
        Change::Set(Secret::new(SECRET.into())).revise(&mut p, None);
        for (field, value) in [
            ("owner", json!("bob")),
            ("id", json!("other")),
            ("user", json!("other")),
            ("host", json!("changed.invalid")),
            ("port", json!(2222)),
        ] {
            let mut next = json!(p);
            next[field] = value;
            let mut next: Profile = serde_json::from_value(next).unwrap();
            assert_ne!(account(&p), account(&next));
            Change::Keep.revise(&mut next, Some(&p));
            assert!(account(&next).is_none());
        }
    }

    #[tokio::test]
    async fn saved_login_is_one_shot_and_does_not_answer_other_prompts() {
        let home = std::env::temp_dir().join(format!("kp-vault-{}", Uuid::new_v4()));
        let mut p = profile();
        Change::Set(Secret::new(SECRET.into())).revise(&mut p, None);
        let key = account(&p).unwrap();
        vault::set(&home, &key, SECRET).unwrap();
        let mut login = Some(Login::for_profile(&home, &p).unwrap());
        for text in [
            "Password:",
            "Enter passphrase for key 'test':",
            "reader@other.invalid's password:",
            "someone@example.invalid's password:",
            "Are you sure you want to continue connecting (yes/no)?",
        ] {
            assert!(Login::answer(&mut login, text).await.is_none());
        }
        assert!(Login::answer(&mut login, PROMPT)
            .await
            .is_some_and(|s| *s == SECRET));
        assert!(Login::answer(&mut login, PROMPT).await.is_none());
        vault::delete(&home, &key).unwrap();
        let mut login = Some(Login::for_profile(&home, &p).unwrap());
        assert!(Login::answer(&mut login, PROMPT).await.is_none());
        #[cfg(target_os = "macos")]
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn profile_password_lifecycle_and_legacy_writes() {
        if !available() {
            return;
        }
        let home = std::env::temp_dir().join(format!("kp-vault-{}", Uuid::new_v4()));
        let manager = Manager::open(home.clone());
        let list = |owner: &str| json!({"action":"profiles","owner":owner});
        let save = |p: &Profile, secret: Value| json!({"action":"save-with-password","owner":"alice","profile":p,"password":secret});
        let request = save(&profile(), json!(SECRET));
        for field in ["actor", "binding", "relay", "other"] {
            let mut tampered = request.clone();
            tampered[field] = json!("x");
            assert!(manager.execute(tampered).await.is_err());
        }
        assert!(manager
            .execute(json!({"action":"save","owner":"alice","profile":profile(),"password":SECRET}))
            .await
            .is_err());
        assert!(manager
            .execute(json!({"action":"save-with-password","owner":"alice","profile":profile()}))
            .await
            .is_err());
        assert!(!home.exists());
        let result = manager.execute(request).await.unwrap();
        assert!(!result.to_string().contains(SECRET));
        let p: Profile = serde_json::from_value(result["profile"].clone()).unwrap();
        let key = account(&p).unwrap();
        let bytes = std::fs::read_to_string(home.join("profiles.json")).unwrap();
        assert!(!bytes.contains(SECRET) && !bytes.contains("password"));
        let manager = Manager::open(home.clone());
        let listed = manager.execute(list("alice")).await.unwrap();
        assert_eq!(listed["sshPasswordApi"], "system-v1");
        assert_eq!(listed["savedPasswordIds"], json!(["fixture"]));
        assert!(!listed.to_string().contains(SECRET));
        assert_eq!(
            manager.execute(list("bob")).await.unwrap()["savedPasswordIds"],
            json!([])
        );
        let mut attempted = save(&p, Value::Null);
        attempted["owner"] = json!("bob");
        assert!(manager.execute(attempted).await.is_err());
        let read = || manager.profile("alice", "fixture", "alice", false).unwrap();
        let legacy = |p: &Profile| json!({"action":"save","owner":"alice","profile":p});
        let mut renamed = p.clone();
        renamed.name = "New name".into();
        manager.execute(legacy(&renamed)).await.unwrap();
        assert_eq!(account(&read()).unwrap(), key);
        manager
            .execute(json!({"action":"disconnect","owner":"alice","profileId":"fixture"}))
            .await
            .unwrap();
        assert_eq!(account(&read()).unwrap(), key);
        assert_eq!(
            manager.execute(save(&p, Value::Null)).await.unwrap_err(),
            "stale-revision"
        );
        assert!(vault::get(&home, &key).is_some_and(|s| *s == SECRET));
        manager
            .execute(save(&read(), json!("changed")))
            .await
            .unwrap();
        assert!(vault::get(&home, &key).is_none());
        let new_key = account(&read()).unwrap();
        assert!(vault::get(&home, &new_key).is_some_and(|s| *s == "changed"));
        manager.execute(save(&read(), Value::Null)).await.unwrap();
        assert!(account(&read()).is_none() && vault::get(&home, &new_key).is_none());
        manager.execute(save(&read(), json!(SECRET))).await.unwrap();
        let mut moved = read();
        let key = account(&moved).unwrap();
        moved.port += 1;
        manager.execute(legacy(&moved)).await.unwrap();
        assert!(account(&read()).is_none() && vault::get(&home, &key).is_none());
        manager.execute(save(&read(), json!(SECRET))).await.unwrap();
        let key = account(&read()).unwrap();
        manager
            .execute(json!({"action":"remove","owner":"alice","profileId":"fixture"}))
            .await
            .unwrap();
        assert!(vault::get(&home, &key).is_none());
        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn failed_profile_write_preserves_old_credential() {
        let home = std::env::temp_dir().join(format!("kp-vault-failure-{}", Uuid::new_v4()));
        std::fs::create_dir_all(home.join("profiles.json")).unwrap();
        let mut old = profile();
        let set = Change::Set(Secret::new(SECRET.into()));
        set.revise(&mut old, None);
        let original = account(&old).unwrap();
        vault::set(&home, &original, SECRET).unwrap();
        let mut new = old.clone();
        let replace = Change::Set(Secret::new("replacement".into()));
        replace.revise(&mut new, Some(&old));
        let staged = account(&new).unwrap();
        assert!(replace
            .persist(home.clone(), old.id.clone(), vec![old], vec![new])
            .await
            .is_err());
        assert!(vault::get(&home, &original).is_some_and(|s| *s == SECRET));
        assert!(vault::get(&home, &staged).is_none());
        vault::delete(&home, &original).unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn keychain_profile_can_be_reused_after_saving_password_again() {
        let home = std::env::temp_dir().join(format!("kp-vault-legacy-{}", Uuid::new_v4()));
        let mut old = profile();
        old.revision = format!("p1.{}.{}", Uuid::new_v4(), Uuid::new_v4());
        exports::write(&home, &home.join("profiles.json"), &vec![&old]).unwrap();
        let manager = Manager::open(home.clone());
        let list = json!({"action":"profiles","owner":"alice"});
        let result = manager.execute(list.clone()).await.unwrap();
        assert_eq!(result["profiles"][0]["revision"], old.revision);
        assert_eq!(result["savedPasswordIds"], json!([]));
        assert!(retired_keychain_password(&old));
        assert!(Login::for_profile(&home, &old).is_err());
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1);

        let updated = manager
            .execute(json!({"action":"save-with-password","owner":"alice","profile":old,"password":SECRET}))
            .await
            .unwrap();
        let updated: Profile = serde_json::from_value(updated["profile"].clone()).unwrap();
        assert!(updated.revision.starts_with("p2."));
        assert!(!retired_keychain_password(&updated));
        let reopened = Manager::open(home.clone());
        assert_eq!(
            reopened.execute(list).await.unwrap()["savedPasswordIds"],
            json!(["fixture"])
        );
        let mut login = Some(Login::for_profile(&home, &updated).unwrap());
        assert!(Login::answer(&mut login, PROMPT)
            .await
            .is_some_and(|s| *s == SECRET));
        std::fs::remove_dir_all(home).unwrap();
    }
}
