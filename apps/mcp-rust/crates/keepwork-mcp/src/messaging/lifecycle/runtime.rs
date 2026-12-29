//! Listener startup, stop and generation-scoped recovery.
use super::*;

impl MessagingService {
    pub async fn start(self: &Arc<Self>, id: &str) -> Result<(), MessageError> {
        self.start_generation(id, None, true, None).await
    }

    pub(crate) async fn start_passive(self: &Arc<Self>, id: &str) -> Result<(), MessageError> {
        self.start_generation(id, None, false, None).await
    }

    pub(crate) async fn start_dingtalk_for_persona(
        self: &Arc<Self>,
        owner: &str,
        agent: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let id = input["binding"].as_str().unwrap_or_default();
        let request = DingStart {
            owner,
            agent,
            profile: input["profile"].as_str().unwrap_or_default(),
            previous: input["confirmedPreviousOwner"].as_str(),
        };
        self.start_generation(id, None, true, Some(request)).await?;
        self.view(id)
    }

    pub(in crate::messaging) async fn restart_migrated(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
    ) -> Result<(), MessageError> {
        let binding = self
            .lock()
            .runs
            .get(id)
            .map(|run| run.binding.clone())
            .ok_or_else(|| MessageError::bad("钉钉绑定已失效"))?;
        let actor = DingStart {
            owner: binding.agent_owner.as_deref().unwrap_or_default(),
            agent: binding.agent_id.as_deref().unwrap_or_default(),
            profile: &binding.profile,
            previous: None,
        };
        self.start_generation(id, Some(generation), true, Some(actor))
            .await
    }

    async fn start_generation(
        self: &Arc<Self>,
        id: &str,
        expected: Option<u64>,
        clear_stale_subscriptions: bool,
        responder: Option<DingStart<'_>>,
    ) -> Result<(), MessageError> {
        // A replacement must wait for the previous consumers to be reaped.
        // stop() remains synchronous and can cancel a start waiting for ready.
        let start = self.start_gate.clone().lock_owned().await;
        // Resolve the caller before locking messaging, never from request data.
        let identity = if let Some(ref actor) = responder {
            if self.presence.owner_client(actor.owner).is_none() {
                return Err(MessageError::bad("需要登录 AIChat"));
            }
            let root = self
                .personas
                .agent_root(actor.owner, actor.agent)
                .filter(|root| !root.is_empty())
                .ok_or_else(|| MessageError::bad("请先为第二大脑选择本机目录"))?;
            let prompt = self
                .personas
                .persona_prompt(actor.owner, actor.agent)
                .unwrap_or_default();
            Some((root, prompt))
        } else {
            None
        };
        let (generation, previous) = {
            let mut inner = self.lock();
            if inner.closed {
                return Err(MessageError::bad("Service closed"));
            }
            let (channel, root) = match inner.runs.get(id) {
                Some(run) => {
                    // A queued resume must respect a stop while another account was starting.
                    if (!clear_stale_subscriptions && !run.binding.enabled)
                        || expected.is_some_and(|generation| generation != run.generation)
                    {
                        return Ok(());
                    }
                    if let (Some(actor), Some((root, _))) = (&responder, &identity) {
                        actor.check(run, root)?;
                    }
                    if run.starting || run.status == "listening" {
                        return Ok(());
                    }
                    (run.binding.channel.clone(), run.binding.root.clone())
                }
                None => return Err(MessageError::bad("Messaging configuration not found")),
            };
            let target = &inner.runs[id].binding;
            if let Some(other) = inner
                .runs
                .values()
                .find(|other| {
                    other.binding.id != *id
                        && other.binding.channel == channel
                        && (other.binding.root != root
                            || other.binding.listener_slot() == target.listener_slot())
                        && (other.binding.enabled || other.starting)
                })
                .map(|other| other.binding.root.clone())
            {
                let conflict = channel_conflict(&channel, &other, root.clone());
                if let Some(run) = inner.runs.get_mut(id) {
                    run.starting = false;
                }
                self.persist_bindings(&inner);
                return Err(MessageError::occupied(conflict));
            }
            self.claim_channel(&mut inner, &channel, &root)?;
            let binding = &inner.runs[id].binding;
            let current = binding.rules_dir.as_deref().unwrap_or(RULE_DIR);
            let directory = Self::binding_rules_dir(&inner, &root, id, current.to_string(), None);
            if directory != current {
                let (config, prompt) = read_rules_raw(&root, Some(current))?;
                write_binding_rules(&root, &directory, &config, &prompt, false)?;
                inner.runs.get_mut(id).unwrap().binding.rules_dir = Some(directory);
            }
            let (generation, previous) = if let Some(run) = inner.runs.get_mut(id) {
                if let (Some(actor), Some((_, prompt))) = (responder, identity) {
                    actor.activate(run, prompt);
                }
                run.generation = run.generation.wrapping_add(1);
                run.retrying = false;
                run.next_retry_at = None;
                run.binding.enabled = true;
                run.starting = true;
                run.status = "connecting".into();
                run.error = String::new();
                (run.generation, run.listener_done.take())
            } else {
                unreachable!()
            };
            let slot = inner.runs[id].binding.listener_slot();
            let mut completions: Vec<_> = inner
                .runs
                .values()
                // Only a replacement must wait for old children. A live
                // listener for a different company should never exit here.
                .filter(|run| run.binding.listener_slot() == slot)
                .filter_map(|run| run.listener_done.clone())
                .collect();
            completions.extend(previous);
            self.persist_bindings(&inner);
            (generation, completions)
        };
        // Once connecting is persisted, the helper owns the transition. A page
        // reload or request timeout must not leave starting=true indefinitely.
        // A real Stop still invalidates the generation and signals the children.
        let service = Arc::clone(self);
        let binding = id.to_owned();
        tokio::spawn(async move {
            let _gate = start;
            service
                .finish_start(&binding, generation, clear_stale_subscriptions, previous)
                .await
        })
        .await
        .map_err(|_| MessageError::bad("Listener startup interrupted"))?
    }

    async fn finish_start(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
        clear_stale_subscriptions: bool,
        previous: Vec<tokio::sync::watch::Receiver<bool>>,
    ) -> Result<(), MessageError> {
        for mut done in previous {
            loop {
                let finished = *done.borrow();
                if finished || done.changed().await.is_err() {
                    break;
                }
            }
        }
        self.persist_all_snapshot();
        // Keep the provider startup future out of the HTTP handler's poll frame.
        let result = Box::pin(self.start_run(id, generation, clear_stale_subscriptions)).await;
        let mut inner = self.lock();
        if let Some(run) = inner.runs.get_mut(id) {
            if run.generation != generation {
                run.starting = false;
                return Ok(());
            }
            run.starting = false;
        }
        if let Err(error) = result {
            let closed = inner.closed;
            let occupied = error.code == Some(DINGTALK_LISTENER_OCCUPIED);
            let needs_repair = error.message == FEISHU_MONTH_LIMIT
                || needs_repair_text(&error.message)
                || inner.runs.get(id).is_some_and(|run| {
                    read_rules(&run.binding.root, run.binding.rules_dir.as_deref()).is_err()
                });
            let mut released = None;
            if let Some(run) = inner.runs.get_mut(id) {
                if !run.binding.enabled || closed {
                    return Ok(());
                }
                if run.owns_identity {
                    released = Some(run.identity.clone());
                }
                run.identity = String::new();
                run.owns_identity = false;
                if occupied {
                    // Passive retries cannot clear subscriptions. Leave only this
                    // binding off until the user explicitly starts it again.
                    run.binding.enabled = false;
                    halt_runtime(run);
                } else if needs_repair {
                    run.status = "error".into();
                }
                run.error = error.message.clone();
            }
            if let Some(identity) = released {
                inner.identities.remove(&identity);
            }
            if !occupied && !needs_repair {
                drop(inner);
                self.schedule_reconnect(id);
                return Err(error);
            }
            let owners = self.persist_run_and_notify(&mut inner, id);
            drop(inner);
            self.bump_owners(owners);
            return Err(error);
        }
        let owners = self.persist_run_and_notify(&mut inner, id);
        drop(inner);
        self.bump_owners(owners);
        Ok(())
    }

    pub(crate) fn persist_all_snapshot(&self) {
        let inner = self.lock();
        self.persist_bindings(&inner);
    }

    pub(crate) async fn start_run(
        self: &Arc<Self>,
        id: &str,
        generation: u64,
        clear_stale_subscriptions: bool,
    ) -> Result<(), MessageError> {
        let (binding, rules) = {
            let inner = self.lock();
            Self::assert_exists(&inner, id)?;
            let run = inner.runs.get(id).unwrap();
            if inner.closed || !run.binding.enabled || run.generation != generation {
                return Ok(());
            }
            super::rule_backup::ensure(&self.home, &inner, &run.binding)?;
            let rules = read_rules(&run.binding.root, run.binding.rules_dir.as_deref())?;
            super::rule_backup::remember(&self.home, &run.binding);
            (run.binding.clone(), Some(rules))
        };
        let binding_id = binding.id.clone();
        let all_groups = Self::has_available_agent(&binding, &self.personas.lock().rows);
        if binding.channel == "feishu" {
            let (identity, self_open_id) =
                feishu_identity_checked(&binding.root, &binding.profile).await?;
            {
                let mut inner = self.lock();
                let run = inner.runs.get(&binding_id).unwrap();
                if !run.binding.enabled || inner.closed || run.generation != generation {
                    return Ok(());
                }
                let identity_key = format!("feishu:{identity}");
                if inner.identities.contains(&identity_key) {
                    return Err(MessageError::bad("This account already has a listener"));
                }
                inner.identities.insert(identity_key.clone());
                let run = inner.runs.get_mut(&binding_id).unwrap();
                run.identity = identity_key;
                run.owns_identity = true;
                run.self_id = self_open_id;
                // A restored search cursor can predate this listener. Import that
                // backlog without treating it as a new request for the agent.
                run.since = now_ms();
                run.feishu_live = Default::default();
                if let Some(rules) = &rules {
                    run.subscriptions = subscription_key(&rules.0, all_groups);
                }
                run.status = "connecting".into();
            }
            let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
            let (done_tx, done_rx) = tokio::sync::watch::channel(false);
            {
                let mut inner = self.lock();
                if inner.closed {
                    return Ok(());
                }
                if let Some(run) = inner.runs.get_mut(&binding_id) {
                    if !run.binding.enabled || run.generation != generation {
                        return Ok(());
                    }
                    run.stop = Some(stop_tx);
                    run.listener_done = Some(done_rx);
                }
            }
            let cursor_path = self.home.join(format!("{binding_id}.cursor.json"));
            let mut checkpoint = read_feishu_checkpoint(&cursor_path);
            // Always verify personal reception before starting event hints.
            let first = tokio::select! {
                biased;
                _ = listener_stopped(&mut stop_rx) => None,
                result = feishu_sweep(self, &binding_id, generation, &binding.root, &binding.profile, &mut checkpoint, &cursor_path) => Some(result),
            };
            if !matches!(first, Some(Ok(()))) {
                finish_feishu_poll(self, &binding_id, generation);
                let _ = done_tx.send(true);
                return match first {
                    Some(Err(error)) => Err(MessageError::bad(error)),
                    _ => Ok(()),
                };
            }
            {
                let mut inner = self.lock();
                if inner.closed
                    || inner
                        .runs
                        .get(&binding_id)
                        .is_none_or(|run| !run.binding.enabled || run.generation != generation)
                {
                    let _ = done_tx.send(true);
                    return Ok(());
                }
                if let Some(run) = inner.runs.get_mut(&binding_id) {
                    run.status = "listening".into();
                    run.retrying = false;
                    run.error = String::new();
                }
            }
            let owners = {
                let mut inner = self.lock();
                self.persist_run_and_notify(&mut inner, id)
            };
            self.bump_owners(owners);
            tokio::spawn(feishu_poll_task(
                self.clone(),
                binding_id,
                generation,
                checkpoint,
                cursor_path,
                stop_rx,
                done_tx,
            ));
            return Ok(());
        }

        // DingTalk: verify identity, converge stale remote IM subscription cleanup
        // on explicit connect when no local consumer is running, then spawn the
        // ndjson listener farm (with bounded in-request retries for transient
        // listener startup blips on explicit connect).
        let is_cancelled = || {
            let inner = self.lock();
            inner.closed
                || inner
                    .runs
                    .get(&binding_id)
                    .is_none_or(|run| !run.binding.enabled || run.generation != generation)
        };
        let max_connect_attempts: usize = if clear_stale_subscriptions { 3 } else { 1 };
        let config = rules
            .as_ref()
            .map(|(config, _prompt)| config.clone())
            .unwrap_or_default();
        let program = resolve_dws().map_err(|error| MessageError::bad(error.message.clone()))?;
        let sets = listener_args(&config, all_groups);
        let mut connect_attempt = 0usize;
        let (children, stop_tx, done_tx) = loop {
            if is_cancelled() {
                return Ok(());
            }
            let mut status = dingtalk_status(&binding.root, &binding.profile).await?;
            if !dingtalk_identity_matches(&status, &binding.profile) {
                return Err(MessageError::bad(
                    "DWS identity does not match configured profile",
                ));
            }
            // After reaping our own partially-failed child on a prior attempt,
            // give the local DWS bus one brief settle window to clear that pipe.
            if connect_attempt > 0 && dingtalk_has_local_bus_conflict(&status) {
                tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                if is_cancelled() {
                    return Ok(());
                }
                status = dingtalk_status(&binding.root, &binding.profile).await?;
                if !dingtalk_identity_matches(&status, &binding.profile) {
                    return Err(MessageError::bad(
                        "DWS identity does not match configured profile",
                    ));
                }
            }
            if dingtalk_has_local_bus_conflict(&status) {
                return Err(dingtalk_listener_occupied());
            }
            if clear_stale_subscriptions && dingtalk_has_blocking_subscriptions(&status) {
                const SETTLE_DELAYS_MS: [u64; 3] = [0, 600, 1000];
                for delay_ms in SETTLE_DELAYS_MS {
                    let stale_ids = dingtalk_stale_im_subscription_ids(&status);
                    if stale_ids.is_empty() {
                        break;
                    }
                    for sub_id in &stale_ids {
                        if is_cancelled() {
                            return Ok(());
                        }
                        if let Err(error) =
                            dingtalk_stop_subscription(&binding.root, &binding.profile, sub_id)
                                .await
                        {
                            if needs_repair_text(&error.message)
                                || MessageError::needs_login(&error)
                            {
                                return Err(error);
                            }
                        }
                    }
                    if delay_ms > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    if is_cancelled() {
                        return Ok(());
                    }
                    status = dingtalk_status(&binding.root, &binding.profile).await?;
                    if !dingtalk_identity_matches(&status, &binding.profile) {
                        return Err(MessageError::bad(
                            "DWS identity does not match configured profile",
                        ));
                    }
                    if dingtalk_has_local_bus_conflict(&status)
                        || !dingtalk_has_blocking_subscriptions(&status)
                    {
                        break;
                    }
                }
            }
            if dingtalk_has_local_bus_conflict(&status)
                || dingtalk_has_blocking_subscriptions(&status)
            {
                return Err(dingtalk_listener_occupied());
            }
            // Some DWS versions only expose the organization's user ID.
            // Direct messages also need a verified open ID before the first event.
            let open_id =
                super::refresh::history_self(&binding.root, &binding.profile, &status).await?;
            {
                let mut guard = self.lock();
                let inner: &mut Inner = &mut guard;
                let run = inner.runs.get(&binding_id).unwrap();
                if !run.binding.enabled || inner.closed || run.generation != generation {
                    return Ok(());
                }
                if inner.identities.contains(&binding.profile) {
                    return Err(MessageError::bad("This account already has a listener"));
                }
                self.repair_ding_direct(inner, &binding_id, &open_id);
                let run = inner.runs.get_mut(&binding_id).unwrap();
                inner.identities.insert(binding.profile.clone());
                run.owns_identity = true;
                run.identity = binding.profile.clone();
                run.self_id = open_id;
                run.since = now_ms();
                if let Some(rules) = &rules {
                    run.subscriptions = subscription_key(&rules.0, all_groups);
                }
                run.status = "connecting".into();
            }
            let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
            let (done_tx, done_rx) = tokio::sync::watch::channel(false);
            {
                let mut inner = self.lock();
                if inner.closed {
                    return Ok(());
                }
                let run = inner.runs.get_mut(id).unwrap();
                if run.generation != generation || !run.binding.enabled {
                    return Ok(());
                }
                run.stop = Some(stop_tx.clone());
                run.listener_done = Some(done_rx);
            }
            match start_listener_children(
                &program,
                &sets,
                &binding.profile,
                &binding.root,
                &mut stop_rx,
            )
            .await
            {
                Ok(children) => break (children, stop_tx, done_tx),
                Err(error) => {
                    let _ = done_tx.send(true);
                    let retryable = clear_stale_subscriptions
                        && connect_attempt + 1 < max_connect_attempts
                        && !is_cancelled()
                        && error.message != "Start cancelled"
                        && !needs_repair_text(&error.message)
                        && !MessageError::needs_login(&error);
                    if !retryable {
                        return Err(error);
                    }
                    {
                        let mut guard = self.lock();
                        let inner: &mut Inner = &mut guard;
                        if let Some(run) = inner.runs.get_mut(&binding_id) {
                            if run.generation == generation && run.owns_identity {
                                let owned = std::mem::take(&mut run.identity);
                                run.owns_identity = false;
                                run.stop = None;
                                run.listener_done = None;
                                inner.identities.remove(&owned);
                            }
                        }
                    }
                    connect_attempt += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(
                        800 * connect_attempt as u64,
                    ))
                    .await;
                }
            }
        };
        {
            let outcome = {
                let mut guard = self.lock();
                let inner: &mut Inner = &mut guard;
                match inner.runs.get_mut(&binding_id) {
                    None => Some(()),
                    Some(run) => {
                        if !run.binding.enabled || inner.closed || run.generation != generation {
                            Some(())
                        } else {
                            run.status = "listening".into();
                            run.retrying = false;
                            run.error = String::new();
                            None
                        }
                    }
                }
            };
            if let Some(()) = outcome {
                reap_listener_children(children).await;
                let _ = done_tx.send(true);
                return Ok(());
            }
        }
        let owners = {
            let mut inner = self.lock();
            self.persist_run_and_notify(&mut inner, &binding_id)
        };
        self.bump_owners(owners);
        tokio::spawn(supervise_listeners(
            Arc::clone(self),
            binding_id,
            generation,
            children,
            stop_tx,
            done_tx,
        ));
        Ok(())
    }

    pub fn stop(&self, id: &str) {
        let mut inner = self.lock();
        let Some(run) = inner.runs.get_mut(id) else {
            return;
        };
        run.binding.enabled = false;
        let released = if run.owns_identity {
            Some(run.identity.clone())
        } else {
            None
        };
        run.identity = String::new();
        run.owns_identity = false;
        halt_runtime(run);
        if let Some(identity) = released {
            inner.identities.remove(&identity);
        }
        let owners = self.persist_run_and_notify(&mut inner, id);
        drop(inner);
        self.bump_owners(owners);
    }

    pub async fn disconnected(self: &Arc<Self>, id: &str, error: &str) {
        self.disconnected_generation(id, error, None).await;
    }

    pub(crate) async fn disconnected_generation(
        self: &Arc<Self>,
        id: &str,
        error: &str,
        generation: Option<u64>,
    ) {
        let current_generation = {
            let mut guard = self.lock();
            let inner: &mut Inner = &mut guard;
            if inner.closed {
                return;
            }
            let Some(run) = inner.runs.get_mut(id) else {
                return;
            };
            if !run.binding.enabled || generation.is_some_and(|value| value != run.generation) {
                return;
            }
            if run.owns_identity {
                inner.identities.remove(&run.identity);
            }
            if let Some(stop) = run.stop.take() {
                stop.send_replace(true);
            }
            run.identity = String::new();
            run.owns_identity = false;
            run.error = error.to_string();
            run.generation
        };
        self.schedule_reconnect_generation(id, Some(current_generation));
    }

    /// Shutdown preserves the saved auto-reply preference, while ensuring no
    /// owned DingTalk consumer survives a graceful daemon exit.
    pub async fn close(&self) {
        {
            let mut inner = self.lock();
            inner.closed = true;
            for run in inner.runs.values_mut() {
                halt_runtime(run);
            }
        }
        self.metadata_gate.close();
        let _start = self.start_gate.lock().await;
        let completions: Vec<_> = self
            .lock()
            .runs
            .values()
            .filter_map(|run| run.listener_done.clone())
            .collect();
        for mut done in completions {
            loop {
                let finished = *done.borrow();
                if finished || done.changed().await.is_err() {
                    break;
                }
            }
        }
    }

    pub(crate) fn schedule_reconnect(self: &Arc<Self>, id: &str) {
        self.schedule_reconnect_generation(id, None);
    }

    fn schedule_reconnect_generation(self: &Arc<Self>, id: &str, expected: Option<u64>) {
        let generation = {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            let Some(run) = inner.runs.get_mut(id) else {
                return;
            };
            if !run.binding.enabled
                || run.retrying
                || expected.is_some_and(|generation| generation != run.generation)
            {
                return;
            }
            run.retrying = true;
            run.status = "reconnecting".into();
            run.next_retry_at = Some(now_ms() + RECONNECT_DELAY);
            run.generation
        };
        tokio::spawn(reconnect_task(Arc::clone(self), id.to_string(), generation));
        let mut inner = self.lock();
        let owners = self.persist_run_and_notify(&mut inner, id);
        drop(inner);
        self.bump_owners(owners);
    }
} // end impl MessagingService (Part 7/8)

// ---------------------------------------------------------------------------
// Background tasks: reconnect, Feishu polling, pump
// ---------------------------------------------------------------------------

pub(crate) async fn reconnect_task(service: Arc<MessagingService>, id: String, generation: u64) {
    tokio::time::sleep(std::time::Duration::from_millis(RECONNECT_DELAY as u64)).await;
    {
        let mut inner = service.lock();
        let Some(run) = inner.runs.get_mut(&id) else {
            return;
        };
        if run.generation != generation {
            return;
        }
        run.retrying = false;
        run.next_retry_at = None;
        if !run.binding.enabled {
            return;
        }
    }
    let _ = service
        .start_generation(&id, Some(generation), false, None)
        .await;
}
