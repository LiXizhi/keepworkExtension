//! Temporary read-only terminal grants. Only the local owner actions reach this
//! table. A grant is never an SSH profile, an export or a relay RPC target.
use super::{client::account, confined::Root, error, now};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, Semaphore};
use uuid::Uuid;

const LIFETIME_MS: i64 = 30 * 60 * 1000;
const MAX_GRANTS: usize = 16;
const MAX_ITEMS: usize = 128;
const MAX_TEXT: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all_fields = "camelCase", deny_unknown_fields)]
enum Request {
    #[serde(rename = "terminal-roots-create")]
    Create {
        owner: String,
        member: String,
        session_id: String,
        roots: Vec<PathBuf>,
        expires_at: i64,
    },
    #[serde(rename = "terminal-roots-read")]
    Read {
        owner: String,
        member: String,
        session_id: String,
        grant_id: String,
        index: usize,
        method: Method,
        path: String,
    },
    #[serde(rename = "terminal-roots-revoke")]
    Revoke {
        owner: String,
        member: String,
        session_id: String,
        grant_id: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Method {
    List,
    Cat,
}

struct Grant {
    id: String,
    owner: String,
    member: String,
    session_id: String,
    expires_at: i64,
    roots: Vec<(PathBuf, Root)>,
    // Dropping the grant cancels its cleanup timer, including on daemon exit.
    _cancel: oneshot::Sender<()>,
}

impl Grant {
    fn read(&self, index: usize, method: Method, path: &str) -> Result<Value, String> {
        let (location, root) = self.roots.get(index).ok_or_else(error)?;
        if self.expires_at <= now() || !root.same(location) {
            return Err(error());
        }
        let value = match method {
            Method::List => {
                let (mut items, limited) = root.list(path)?;
                let limited = limited || items.len() > MAX_ITEMS;
                items.truncate(MAX_ITEMS);
                json!({"items":items,"limited":limited})
            }
            Method::Cat => {
                let bytes = root.read_limited(path, MAX_TEXT)?;
                if bytes.contains(&0) {
                    return Err(error());
                }
                let text = String::from_utf8(bytes).map_err(|_| error())?;
                json!({"text":text})
            }
        };
        if !root.same(location) {
            return Err(error());
        }
        Ok(value)
    }
}

fn open_roots(home: &Path, paths: Vec<PathBuf>) -> Result<Vec<(PathBuf, Root)>, String> {
    let mut roots: Vec<(PathBuf, Root)> = Vec::new();
    for path in paths {
        if path.as_os_str().len() > 4096 || home.starts_with(&path) || path.starts_with(home) {
            return Err(error());
        }
        let root = Root::open(&path)?;
        #[cfg(windows)]
        if root.overlaps(home)? {
            return Err(error());
        }
        #[cfg(unix)]
        {
            // Check aliases for the protected paths on case-insensitive filesystems.
            let canonical = path.canonicalize().map_err(|_| error())?;
            if home.starts_with(&canonical)
                || canonical.starts_with(home)
                || Path::new("/private/etc").starts_with(&canonical)
                || !root.same(&canonical)
            {
                return Err(error());
            }
        }
        if roots
            .iter()
            .any(|(_, other)| other.identity() == root.identity())
        {
            return Err(error());
        }
        roots.push((path, root));
    }
    Ok(roots)
}

async fn blocking<T: Send + 'static>(
    permits: &Arc<Semaphore>,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let permit = Arc::clone(permits)
        .try_acquire_owned()
        .map_err(|_| "transfer-limit")?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(|_| error())?
}

#[derive(Default)]
pub(super) struct Grants {
    entries: Arc<Mutex<Vec<Arc<Grant>>>>,
}

impl Grants {
    pub(super) async fn execute(
        &self,
        home: &Path,
        permits: &Arc<Semaphore>,
        body: Value,
    ) -> Result<Value, String> {
        match serde_json::from_value::<Request>(body).map_err(|_| error())? {
            Request::Create {
                owner,
                member,
                session_id,
                roots,
                expires_at,
            } => {
                let session = Uuid::parse_str(&session_id).map_err(|_| error())?;
                let start = now();
                if !account(&member)
                    || session.is_nil()
                    || session_id.len() != 36
                    || !(1..=8).contains(&roots.len())
                    || expires_at <= start
                    || expires_at > start + LIFETIME_MS
                {
                    return Err(error());
                }
                let home = home.to_owned();
                let roots = blocking(permits, move || open_roots(&home, roots)).await?;
                let mut entries = self.entries.lock().map_err(|_| error())?;
                let current = now();
                entries.retain(|g| g.expires_at > current);
                if entries.len() >= MAX_GRANTS
                    || expires_at <= current
                    || entries
                        .iter()
                        .any(|g| g.owner == owner && g.session_id == session_id)
                {
                    return Err(error());
                }
                let id = Uuid::new_v4().to_string();
                let (cancel, cancelled) = oneshot::channel();
                let grant = Arc::new(Grant {
                    id: id.clone(),
                    owner,
                    member,
                    session_id,
                    expires_at,
                    roots,
                    _cancel: cancel,
                });
                entries.push(grant);
                let active = Arc::downgrade(&self.entries);
                let timer_id = id.clone();
                let lifetime = Duration::from_millis((expires_at - current) as u64);
                // Release pinned descriptors even if the client disappears without revoking.
                tokio::spawn(async move {
                    if tokio::time::timeout(lifetime, cancelled).await.is_err() {
                        if let Some(active) = active.upgrade() {
                            if let Ok(mut entries) = active.lock() {
                                entries.retain(|g| g.id != timer_id);
                            }
                        }
                    }
                });
                Ok(json!({"grantId":id}))
            }
            Request::Read {
                owner,
                member,
                session_id,
                grant_id,
                index,
                method,
                path,
            } => {
                let grant = self.authorized(&owner, &member, &session_id, &grant_id, false)?;
                let reading = Arc::clone(&grant);
                let value = blocking(permits, move || reading.read(index, method, &path)).await?;
                // Revocation must not wait for disk I/O. Discard late responses.
                let current = self.authorized(&owner, &member, &session_id, &grant_id, false)?;
                if !Arc::ptr_eq(&grant, &current) {
                    return Err(error());
                }
                Ok(value)
            }
            Request::Revoke {
                owner,
                member,
                session_id,
                grant_id,
            } => {
                self.authorized(&owner, &member, &session_id, &grant_id, true)?;
                Ok(json!({}))
            }
        }
    }

    fn authorized(
        &self,
        owner: &str,
        member: &str,
        session: &str,
        id: &str,
        revoke: bool,
    ) -> Result<Arc<Grant>, String> {
        let mut entries = self.entries.lock().map_err(|_| error())?;
        let index = entries
            .iter()
            .position(|g| {
                g.id == id
                    && g.owner == owner
                    && g.member == member
                    && g.session_id == session
                    && g.expires_at > now()
            })
            .ok_or_else(error)?;
        Ok(if revoke {
            entries.swap_remove(index)
        } else {
            Arc::clone(&entries[index])
        })
    }
}
