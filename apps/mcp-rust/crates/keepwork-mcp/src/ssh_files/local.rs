//! A local share is an immutable grant. Its generated ID is also its revision.
//! Keep it out of profiles.json so old daemons can still read all SSH profiles.
use super::client::{account, read_private};
use super::confined::Root;
use super::{error, exports, now, server};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const FILE: &str = "local-shares.json";
const LIMIT: usize = 32;
const WEEK: i64 = 7 * 24 * 60 * 60 * 1000;
const UNAVAILABLE: &str = "local-share-unavailable";
pub(super) type Snapshot = Arc<[u8]>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Share {
    pub id: String,
    owner: String,
    name: String,
    root: PathBuf,
    identity: (u64, u64),
    share_users: Vec<String>,
    expires_at: i64,
    relay_consent: bool,
}

impl Share {
    fn valid(&self) -> bool {
        self.id
            .strip_prefix("local:")
            .is_some_and(|id| Uuid::parse_str(id).is_ok())
            && account(&self.owner)
            && !self.name.trim().is_empty()
            && self.name.len() <= 120
            && !self.name.chars().any(char::is_control)
            && self.root.is_absolute()
            && self.root.as_os_str().len() <= 4096
            && self.relay_consent
            && self.expires_at <= now() + WEEK
            && !self.share_users.is_empty()
            && self.share_users.len() <= 32
            && self
                .share_users
                .iter()
                .all(|s| account(s) && !s.contains([',', '，', ':', '@']))
    }

    fn allowed(&self, owner: &str, actor: &str, relay: bool) -> bool {
        self.owner == owner
            && self.expires_at > now()
            && if relay {
                self.relay_consent && self.share_users.iter().any(|user| user == actor)
            } else {
                actor == owner
            }
    }

    fn view(&self) -> Value {
        json!({"id": self.id, "name": self.name, "root": self.root,
            "shareUsers": self.share_users, "expiresAt": self.expires_at})
    }

    pub fn root_id(&self) -> &str {
        self.id.trim_start_matches("local:")
    }

    // File I/O is outside the grants lock. The broker checks this grant again
    // after the blocking operation and before returning any bytes to the peer.
    pub fn read(
        &self,
        method: &str,
        params: &Value,
        snapshot: Option<&[u8]>,
    ) -> Result<(Value, Option<Snapshot>), String> {
        server::validate_params(method, params)?;
        let root = Root::open(&self.root).map_err(|_| UNAVAILABLE)?;
        if root.identity() != self.identity {
            return Err(UNAVAILABLE.into());
        }
        let mut opened = None;
        let value = match method {
            "roots" => json!({"roots":[{"id":self.root_id(),"name":self.name}]}),
            "list" => server::list(&root, params)?,
            "open" => {
                let bytes = root.read(params["path"].as_str().ok_or_else(error)?)?;
                let size = bytes.len();
                opened = Some(Arc::from(bytes));
                json!({"size":size})
            }
            "read" => server::chunk(snapshot.ok_or_else(error)?, params)?,
            "close" => json!({}),
            _ => return Err("unsupported-operation".into()),
        };
        if !root.same(&self.root) {
            return Err(UNAVAILABLE.into());
        }
        Ok((value, opened))
    }
}

pub(super) struct Shares {
    entries: Mutex<Result<Vec<Share>, String>>,
}

impl Shares {
    pub fn open(home: &Path) -> Self {
        let entries = read_private(&home.join(FILE)).and_then(|bytes| {
            let shares: Vec<Share> = serde_json::from_slice(&bytes).map_err(|_| error())?;
            let mut ids = std::collections::BTreeSet::new();
            if shares.len() > LIMIT || shares.iter().any(|s| !s.valid() || !ids.insert(&s.id)) {
                return Err(error());
            }
            Ok(shares)
        });
        Self {
            entries: Mutex::new(entries),
        }
    }

    pub fn describe(&self, owner: &str, result: &mut Value) {
        let Ok(entries) = self.entries.lock() else {
            return;
        };
        let Ok(shares) = entries.as_ref() else {
            result["localShareError"] = json!(UNAVAILABLE);
            return;
        };
        result["localShareApi"] = json!("members-v1");
        result["localShares"] = json!(shares
            .iter()
            .filter(|s| s.owner == owner && s.expires_at > now())
            .map(Share::view)
            .collect::<Vec<_>>());
    }

    pub fn catalog(&self, owner: &str, actor: &str, relay: bool, profiles: &mut Vec<Value>) {
        let Ok(entries) = self.entries.lock() else {
            return;
        };
        if let Ok(shares) = entries.as_ref() {
            profiles.extend(
                shares
                    .iter()
                    .filter(|s| s.allowed(owner, actor, relay))
                    .map(|s| json!({"id":s.id,"name":s.name})),
            );
        }
    }

    pub fn get(&self, owner: &str, id: &str, actor: &str, relay: bool) -> Result<Share, String> {
        self.entries
            .lock()
            .map_err(|_| error())?
            .as_ref()
            .map_err(Clone::clone)?
            .iter()
            .find(|s| s.id == id && s.allowed(owner, actor, relay))
            .cloned()
            .ok_or_else(|| UNAVAILABLE.to_string())
    }

    pub fn create(&self, home: &Path, owner: &str, body: &Value) -> Result<Value, String> {
        if body["relayConsent"] != true {
            return Err("ssh-relay-consent-required".into());
        }
        let root = PathBuf::from(body["root"].as_str().ok_or(UNAVAILABLE)?);
        if home.starts_with(&root) || root.starts_with(home) {
            return Err(UNAVAILABLE.into());
        }
        let directory = Root::open(&root).map_err(|_| UNAVAILABLE)?;
        #[cfg(windows)]
        if directory.overlaps(home).map_err(|_| UNAVAILABLE)? {
            return Err(UNAVAILABLE.into());
        }
        let mut share_users: Vec<String> =
            serde_json::from_value(body["shareUsers"].clone()).map_err(|_| UNAVAILABLE)?;
        if share_users.len() > 32 {
            return Err(UNAVAILABLE.into());
        }
        share_users.sort();
        share_users.dedup();
        let share = Share {
            id: format!("local:{}", Uuid::new_v4()),
            owner: owner.into(),
            name: body["name"].as_str().ok_or(UNAVAILABLE)?.trim().into(),
            root,
            identity: directory.identity(),
            share_users,
            expires_at: body["expiresAt"].as_i64().ok_or(UNAVAILABLE)?,
            relay_consent: true,
        };
        if !share.valid() || share.expires_at <= now() {
            return Err(UNAVAILABLE.into());
        }
        let mut entries = self.entries.lock().map_err(|_| error())?;
        let mut next = entries.as_ref().map_err(Clone::clone)?.clone();
        next.retain(|s| s.expires_at > now());
        if next.iter().any(|s| {
            s.owner == owner
                && s.identity == share.identity
                && s.share_users
                    .iter()
                    .any(|name| share.share_users.contains(name))
        }) {
            return Err("local-share-exists".into());
        }
        if next.len() >= LIMIT {
            return Err("local-share-limit".into());
        }
        let result = share.view();
        next.push(share);
        exports::write(home, &home.join(FILE), &next)?;
        *entries = Ok(next);
        Ok(result)
    }

    pub fn revoke(&self, home: &Path, owner: &str, id: &str) -> Result<(), String> {
        let mut entries = self.entries.lock().map_err(|_| error())?;
        let mut next = entries.as_ref().map_err(Clone::clone)?.clone();
        let index = next
            .iter()
            .position(|s| s.id == id && s.owner == owner)
            .ok_or("stale-revision")?;
        next.remove(index);
        exports::write(home, &home.join(FILE), &next)?;
        *entries = Ok(next);
        Ok(())
    }
}
