fn unclassified_denial(row: &Value) -> bool {
    row["direction"] == "out"
        && row["kind"] != "direct"
        && row["state"] == "failed"
        && row["error"] == FEISHU_DENIED
        && row["feishuExternalDenied"].is_null()
}

fn avatar_key(id: &str, root: &str, profile: &str, peer: &str) -> String {
    sha256_hex(&[format!("{id}\0{root}\0{profile}\0{peer}").as_bytes()])
}

fn group_avatar_key(id: &str, root: &str, profile: &str, group: &str) -> String {
    avatar_key(id, root, profile, &format!("group\0{group}"))
}

enum DingAvatar {
    Direct(String, String),
    Group(String),
}

fn avatar_fresh(entry: &(Option<String>, i64)) -> bool {
    let ttl = if entry
        .0
        .as_deref()
        .is_some_and(|image| image.starts_with("data:image/png;base64,"))
    {
        21_600_000
    } else {
        900_000
    };
    now_ms() - entry.1 < ttl
}

fn avatar_scope_is_current(inner: &Inner, id: &str, root: &str, profile: &str) -> bool {
    !inner.closed
        && inner.runs.get(id).is_some_and(|run| {
            run.binding.channel == "dingtalk"
                && run.binding.root == root
                && run.binding.profile == profile
        })
}

impl MessagingService {
    async fn remember_dingtalk_avatar(
        &self,
        id: &str,
        root: &str,
        profile: &str,
        key: String,
        url: Option<String>,
    ) -> bool {
        let (image, checked_at, evicted, owners) = {
            let mut inner = self.lock();
            if !avatar_scope_is_current(&inner, id, root, profile) {
                return false;
            }
            let cached = inner.dingtalk_avatars.get(&key);
            let cached_url = cached.and_then(|(url, _)| url.as_ref());
            let is_local = |url: &String| url.starts_with("data:image/png;base64,");
            // Failed refreshes retain a previously downloaded image.
            let url = if cached_url.is_some_and(is_local) && !url.as_ref().is_some_and(is_local) {
                cached_url.cloned()
            } else {
                url.or_else(|| cached_url.cloned())
            };
            let changed = url.is_some() && cached_url != url.as_ref();
            let evicted =
                if cached.is_none() && inner.dingtalk_avatars.len() >= super::avatar_cache::LIMIT {
                    inner
                        .dingtalk_avatars
                        .iter()
                        .min_by_key(|(_, (_, time))| *time)
                        .map(|(key, _)| key.clone())
                } else {
                    None
                };
            if let Some(oldest) = &evicted {
                inner.dingtalk_avatars.remove(oldest);
            }
            let checked_at = now_ms();
            inner
                .dingtalk_avatars
                .insert(key.clone(), (url.clone(), checked_at));
            let owners = if changed {
                binding_owners(&inner, id)
            } else {
                Vec::new()
            };
            (url.filter(is_local), checked_at, evicted, owners)
        };
        self.bump_owners(owners);
        let home = self.home.clone();
        // Only image bytes and negative entries persist.
        let _ = tokio::task::spawn_blocking(move || {
            super::avatar_cache::save(
                &home,
                &key,
                image.as_deref(),
                checked_at,
                evicted.as_deref(),
            );
        })
        .await;
        true
    }

    pub(super) fn dingtalk_avatar_scope(&self, id: &str) -> Option<(String, String)> {
        let inner = self.lock();
        let binding = &inner.runs.get(id)?.binding;
        (!inner.closed && binding.channel == "dingtalk")
            .then(|| (binding.root.clone(), binding.profile.clone()))
    }

    pub(super) fn dingtalk_message_avatars(
        self: &Arc<Self>,
        id: &str,
        root: &str,
        profile: &str,
        conversation: &str,
        view: &Value,
    ) -> serde_json::Map<String, Value> {
        use super::dingtalk_group_avatar::{member_avatars, valid_member_id};
        use futures_util::{stream, StreamExt};

        if !valid_member_id(conversation) {
            return serde_json::Map::new();
        }
        let peers: HashSet<_> = view["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["kind"] == "group" && row["conversation"] == conversation)
            .filter_map(|row| row["sender"].as_str().filter(|id| valid_member_id(id)))
            .collect();
        if peers.is_empty() {
            return serde_json::Map::new();
        }
        let (pending, targets, result) = {
            let mut inner = self.lock();
            if !avatar_scope_is_current(&inner, id, root, profile) {
                return serde_json::Map::new();
            }
            let mut avatars = serde_json::Map::new();
            let mut targets = Vec::new();
            for peer in peers {
                let key = avatar_key(
                    id,
                    root,
                    profile,
                    &format!("group-member\0{conversation}\0{peer}"),
                );
                let cached = inner.dingtalk_avatars.get(&key);
                if let Some((Some(url), _)) = cached {
                    avatars.insert(peer.to_owned(), json!(url));
                }
                if cached.is_none_or(|entry| !avatar_fresh(entry)) {
                    targets.push((peer.to_owned(), key));
                }
            }
            let pending = format!(
                "member-avatars\0{}",
                group_avatar_key(id, root, profile, conversation)
            );
            let mut result =
                serde_json::Map::from_iter([("messageAvatars".into(), Value::Object(avatars))]);
            if targets.is_empty() || inner.metadata_reads.len() >= 512 {
                return result;
            }
            result.insert("messageAvatarsPending".into(), json!(true));
            if !inner.metadata_reads.insert(pending.clone()) {
                return result;
            }
            (pending, targets, result)
        };
        let service = Arc::clone(self);
        let (id, root, profile, group) = (
            id.to_owned(),
            root.to_owned(),
            profile.to_owned(),
            conversation.to_owned(),
        );
        tokio::spawn(async move {
            let current = || avatar_scope_is_current(&service.lock(), &id, &root, &profile);
            let urls = if let Ok(_permit) = service.metadata_gate.acquire().await {
                let users: Vec<_> = targets.iter().map(|(peer, _)| peer.as_str()).collect();
                tokio::time::timeout(
                    std::time::Duration::from_secs(15),
                    member_avatars(&root, &profile, &group, &users, current),
                )
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
            } else {
                HashMap::new()
            };
            let mut downloaded = stream::iter(targets.into_iter().map(|(peer, key)| {
                let source = urls.get(&peer).cloned();
                let gate = &service.metadata_gate;
                async move {
                    let url = match source {
                        Some(url) => match gate.acquire().await {
                            Ok(_permit) if current() => super::avatar_image::from_cdn(url.clone())
                                .await
                                .or(Some(url)),
                            _ => None,
                        },
                        None => None,
                    };
                    (key, url)
                }
            }))
            .buffer_unordered(4);
            while let Some((key, url)) = downloaded.next().await {
                if !service
                    .remember_dingtalk_avatar(&id, &root, &profile, key, url)
                    .await
                {
                    break;
                }
            }
            service.lock().metadata_reads.remove(&pending);
        });
        result
    }

    fn warm_dingtalk_avatars(self: &Arc<Self>, id: &str, root: &str, profile: &str, view: &Value) {
        let mut names: HashMap<_, _> = view["conversations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["last"]["kind"] == "direct" && row["name"] != row["id"])
            .filter_map(|row| Some((row["id"].as_str()?, row["name"].as_str()?)))
            .collect();
        let (pending, targets) = {
            let mut inner = self.lock();
            let pending = format!("avatars\0{}", avatar_key(id, root, profile, ""));
            if !avatar_scope_is_current(&inner, id, root, profile)
                || inner.metadata_reads.len() >= 512
                || inner.metadata_reads.contains(&pending)
            {
                return;
            }
            let Some(inbox) = inner.inbox.get(id) else {
                return;
            };
            let mut seen = HashSet::new();
            let mut targets: Vec<_> = inbox
                .messages
                .iter()
                .rev()
                .filter(|row| row["direction"] == "in" && row["kind"] == "direct")
                .filter_map(|row| {
                    let name = names.remove(row["conversation"].as_str()?)?;
                    let peer = row["sender"].as_str()?;
                    let name = ding_display_name(&json!(name), peer)?;
                    let key = avatar_key(id, root, profile, peer);
                    seen.insert(key.clone())
                        .then(|| (key, DingAvatar::Direct(peer.to_owned(), name)))
                })
                .filter(|(key, _)| {
                    inner
                        .dingtalk_avatars
                        .get(key)
                        .is_none_or(|entry| !avatar_fresh(entry))
                })
                .collect();
            targets.extend(
                view["conversations"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|row| row["last"]["kind"] != "direct")
                    .filter_map(|row| row["id"].as_str())
                    .take(100)
                    .map(|group| {
                        (
                            group_avatar_key(id, root, profile, group),
                            DingAvatar::Group(group.to_owned()),
                        )
                    })
                    .filter(|(key, _)| {
                        inner
                            .dingtalk_avatars
                            .get(key)
                            .is_none_or(|entry| !avatar_fresh(entry))
                    }),
            );
            if targets.is_empty() {
                return;
            }
            inner.metadata_reads.insert(pending.clone());
            (pending, targets)
        };
        let service = Arc::clone(self);
        let (id, root, profile) = (id.to_owned(), root.to_owned(), profile.to_owned());
        tokio::spawn(async move {
            for (key, target) in targets {
                let Ok(_permit) = service.metadata_gate.acquire().await else {
                    break;
                };
                if !avatar_scope_is_current(&service.lock(), &id, &root, &profile) {
                    break;
                }
                let url = tokio::time::timeout(std::time::Duration::from_secs(15), async {
                    match target {
                        DingAvatar::Direct(peer, name) => {
                            let source = super::dingtalk_avatar::lookup(
                                &root,
                                &profile,
                                &peer,
                                &name,
                                || avatar_scope_is_current(&service.lock(), &id, &root, &profile),
                            )
                            .await?;
                            if !avatar_scope_is_current(&service.lock(), &id, &root, &profile) {
                                return None;
                            }
                            super::avatar_image::from_cdn(source.clone())
                                .await
                                .or(Some(source))
                        }
                        DingAvatar::Group(group) => {
                            super::dingtalk_group_avatar::lookup(&root, &profile, &group, || {
                                avatar_scope_is_current(&service.lock(), &id, &root, &profile)
                            })
                            .await
                        }
                    }
                })
                .await
                .ok()
                .flatten();
                if !service
                    .remember_dingtalk_avatar(&id, &root, &profile, key, url)
                    .await
                {
                    break;
                }
            }
            service.lock().metadata_reads.remove(&pending);
        });
    }
}

/// Up to four concurrent readers share the queue. Failed lookups keep saved names.
pub(crate) async fn warm_group_names(
    service: Arc<MessagingService>,
    binding_id: String,
    channel: String,
    root: String,
    profile: String,
    targets: Vec<String>,
) {
    let queue = Arc::new(Mutex::new(VecDeque::from(targets)));
    let mut workers = Vec::new();
    for _ in 0..4 {
        let queue = Arc::clone(&queue);
        let service = Arc::clone(&service);
        let (binding_id, channel, root, profile) = (
            binding_id.clone(),
            channel.clone(),
            root.clone(),
            profile.clone(),
        );
        workers.push(tokio::spawn(async move {
            loop {
                if service.lock().closed {
                    return;
                }
                let group = match queue
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .pop_front()
                {
                    Some(group) => group,
                    None => return,
                };
                let key = format!("{binding_id}\0{group}");
                let pending = format!("group\0{key}");
                let Ok(_permit) = service.metadata_gate.acquire().await else {
                    return;
                };
                let valid = {
                    let inner = service.lock();
                    !inner.closed
                        && inner.runs.get(&binding_id).is_some_and(|run| {
                            run.binding.channel == channel
                                && run.binding.profile == profile
                                && run.binding.root == root
                        })
                };
                if !valid {
                    service.lock().metadata_reads.remove(&pending);
                    continue;
                }
                let (read, external) = if channel == "feishu" {
                    feishu_group_metadata(&root, &profile, &group)
                        .await
                        .unwrap_or_default()
                } else {
                    (
                        dingtalk_group_name(&root, &profile, &group).await.ok(),
                        false,
                    )
                };
                let mut inner = service.lock();
                inner.metadata_reads.remove(&pending);
                if inner.closed
                    || !inner.runs.get(&binding_id).is_some_and(|run| {
                        run.binding.channel == channel
                            && run.binding.profile == profile
                            && run.binding.root == root
                    })
                {
                    continue;
                }
                // Enrich receipts from older clients during the existing name lookup.
                // Reading history must never re-pause a conversation the owner resumed.
                if external {
                    if let Some(store) = inner.inbox.get_mut(&binding_id) {
                        for row in &mut store.messages {
                            if row["conversation"] == group && unclassified_denial(row) {
                                row["feishuExternalDenied"] = json!(true);
                            }
                        }
                    }
                }
                let name = read.filter(|name| !name.is_empty()).unwrap_or_else(|| {
                    inner
                        .group_names
                        .get(&key)
                        .map(|(name, _)| name.clone())
                        .unwrap_or_default()
                });
                inner.group_names.insert(key, (name, now_ms()));
                if inner.group_names.len() > 1000 {
                    if let Some(first) = inner.group_names.keys().next().cloned() {
                        inner.group_names.remove(&first);
                    }
                }
            }
        }));
    }
    for worker in workers {
        let _ = worker.await;
    }
}

/// Node-style bounded warm for sender display names: resolved names stay valid
/// for this process, failed lookups cache an empty name and retry after 30
/// seconds so contact permission gaps never hide history.
pub(crate) async fn warm_sender_names(
    service: Arc<MessagingService>,
    channel: String,
    root: String,
    profile: String,
    targets: Vec<(String, Value)>,
) {
    let queue = Arc::new(Mutex::new(VecDeque::from(targets)));
    let mut workers = Vec::new();
    for _ in 0..4 {
        let queue = Arc::clone(&queue);
        let service = Arc::clone(&service);
        let (channel, root, profile) = (channel.clone(), root.clone(), profile.clone());
        workers.push(tokio::spawn(async move {
            loop {
                if service.lock().closed {
                    return;
                }
                let (key, row) = match queue
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .pop_front()
                {
                    Some(item) => item,
                    None => return,
                };
                let pending = format!("sender\0{key}");
                let binding_id = key.split('\0').next().unwrap_or("");
                let Ok(_permit) = service.metadata_gate.acquire().await else {
                    return;
                };
                let valid = {
                    let inner = service.lock();
                    !inner.closed
                        && inner.runs.get(binding_id).is_some_and(|run| {
                            run.binding.channel == channel
                                && run.binding.profile == profile
                                && run.binding.root == root
                        })
                };
                if !valid {
                    service.lock().metadata_reads.remove(&pending);
                    continue;
                }
                let sender = row["sender"].as_str().unwrap_or("").to_string();
                let read = if channel == "feishu" {
                    feishu_sender_name(&root, &profile, &sender).await
                } else {
                    dingtalk_sender_name(&root, &profile, &row).await
                };
                let mut inner = service.lock();
                inner.metadata_reads.remove(&pending);
                if inner.closed
                    || !inner.runs.get(binding_id).is_some_and(|run| {
                        run.binding.channel == channel
                            && run.binding.profile == profile
                            && run.binding.root == root
                    })
                {
                    continue;
                }
                let name = read
                    .ok()
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| {
                        inner
                            .sender_names
                            .get(&key)
                            .map(|(name, _)| name.clone())
                            .unwrap_or_default()
                    });
                let notify = channel == "dingtalk" && row["kind"] == "direct" && !name.is_empty();
                let owners = if notify {
                    binding_owners(&inner, binding_id)
                } else {
                    Vec::new()
                };
                inner.sender_names.insert(key, (name, now_ms()));
                if inner.sender_names.len() > 1000 {
                    if let Some(first) = inner.sender_names.keys().next().cloned() {
                        inner.sender_names.remove(&first);
                    }
                }
                drop(inner);
                service.bump_owners(owners);
            }
        }));
    }
    for worker in workers {
        let _ = worker.await;
    }
}
