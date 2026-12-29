fn unclassified_denial(row: &Value) -> bool {
    row["direction"] == "out" && row["kind"] != "direct" && row["state"] == "failed"
        && row["error"] == FEISHU_DENIED && row["feishuExternalDenied"].is_null()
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

