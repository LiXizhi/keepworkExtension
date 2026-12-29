fn unclassified_denial(row: &Value) -> bool {
    row["direction"] == "out" && row["kind"] != "direct" && row["state"] == "failed"
        && row["error"] == FEISHU_DENIED && row["feishuExternalDenied"].is_null()
}

fn avatar_key(id: &str, root: &str, profile: &str, peer: &str) -> String {
    format!("{id}\0{root}\0{profile}\0{peer}")
}

impl MessagingService {
    fn warm_dingtalk_avatars(self: &Arc<Self>, id: &str, root: &str, profile: &str, view: &Value) {
        let mut names: HashMap<_, _> = view["conversations"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["last"]["kind"] == "direct" && row["name"] != row["id"])
            .filter_map(|row| Some((row["id"].as_str()?, row["name"].as_str()?)))
            .collect();
        if names.is_empty() {
            return;
        }
        let still_bound = |inner: &Inner, id: &str, root: &str, profile: &str| {
            !inner.closed
                && inner.runs.get(id).is_some_and(|run| {
                    run.binding.channel == "dingtalk"
                        && run.binding.root == root
                        && run.binding.profile == profile
                })
        };
        let (pending, targets) = {
            let mut inner = self.lock();
            let pending = format!("avatars\0{}", avatar_key(id, root, profile, ""));
            if !still_bound(&inner, id, root, profile)
                || inner.metadata_reads.len() >= 512
                || inner.metadata_reads.contains(&pending)
            {
                return;
            }
            let Some(inbox) = inner.inbox.get(id) else {
                return;
            };
            let mut seen = HashSet::new();
            let targets: Vec<_> = inbox
                .messages
                .iter()
                .rev()
                .filter(|row| row["direction"] == "in" && row["kind"] == "direct")
                .filter_map(|row| {
                    let name = names.remove(row["conversation"].as_str()?)?;
                    let peer = row["sender"].as_str()?;
                    let name = ding_display_name(&json!(name), peer)?;
                    let key = avatar_key(id, root, profile, peer);
                    seen
                        .insert(key.clone())
                        .then(|| (key, peer.to_owned(), name))
                })
                .filter(|(key, _, _)| {
                    inner.dingtalk_avatars.get(key).is_none_or(|(url, time)| {
                        now_ms() - *time >= if url.is_some() { 21_600_000 } else { 900_000 }
                    })
                })
                .collect();
            if targets.is_empty() {
                return;
            }
            inner.metadata_reads.insert(pending.clone());
            (pending, targets)
        };
        let service = Arc::clone(self);
        let (id, root, profile) = (id.to_owned(), root.to_owned(), profile.to_owned());
        tokio::spawn(async move {
            for (key, peer, name) in targets {
                let Ok(_permit) = service.metadata_gate.acquire().await else {
                    break;
                };
                if !still_bound(&service.lock(), &id, &root, &profile) {
                    break;
                }
                let url = tokio::time::timeout(
                    std::time::Duration::from_secs(15),
                    super::dingtalk_avatar::lookup(&root, &profile, &peer, &name),
                )
                .await
                .ok()
                .flatten();
                let mut inner = service.lock();
                if !still_bound(&inner, &id, &root, &profile) {
                    break;
                }
                let cached = inner.dingtalk_avatars.get(&key);
                let changed =
                    url.is_some() && cached.and_then(|(url, _)| url.as_ref()) != url.as_ref();
                let url = url.or_else(|| cached.and_then(|(url, _)| url.clone()));
                if cached.is_none() && inner.dingtalk_avatars.len() >= 1000 {
                    if let Some(oldest) = inner
                        .dingtalk_avatars
                        .iter()
                        .min_by_key(|(_, (_, time))| *time)
                        .map(|(key, _)| key.clone())
                    {
                        inner.dingtalk_avatars.remove(&oldest);
                    }
                }
                inner.dingtalk_avatars.insert(key, (url, now_ms()));
                let owners = if changed {
                    binding_owners(&inner, &id)
                } else {
                    Vec::new()
                };
                drop(inner);
                service.bump_owners(owners);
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
                    feishu_group_metadata(&root, &profile, &group).await.unwrap_or_default()
                } else {
                    (dingtalk_group_name(&root, &profile, &group).await.ok(), false)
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
                let name = read
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| {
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

