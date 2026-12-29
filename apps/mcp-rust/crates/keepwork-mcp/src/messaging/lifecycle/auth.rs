//! Binding configuration, account connection and authorization.
use super::*;

impl MessagingService {
    /// Node `configure`: validate and persist one binding's rules, stopping a
    /// matching run first. Returns the binding id plus the persona owner hashes
    /// to wake when an existing run was stopped. Unlike Node `start`/`profiles`
    /// this never claims the channel path — it only rejects a foreign occupant.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn configure(
        &self,
        inner: &mut Inner,
        channel: &str,
        root_value: &str,
        profile: &str,
        config: Value,
        prompt: &str,
    ) -> Result<(String, Vec<String>), MessageError> {
        if inner.closed {
            return Err(MessageError::bad("Service closed"));
        }
        let root = valid_root(root_value)?;
        // Node checks the occupied path before the channel whitelist.
        if let Some(occupied) = inner.channel_paths.get(channel) {
            if occupied != &root {
                return Err(MessageError::occupied(channel_conflict(
                    channel,
                    occupied,
                    root.clone(),
                )));
            }
        }
        if channel != "dingtalk" && channel != "feishu" {
            return Err(MessageError::bad("Unknown channel"));
        }
        if !regex_is_match(r"^[^\s,:]+:[^\s,:]+$", profile) {
            return Err(MessageError::bad("Select a stable corpId:userId profile"));
        }
        let config = normalize_config(&config)?;
        if prompt.trim().is_empty() || prompt.chars().count() > 32_768 {
            return Err(MessageError::bad("Reply prompt required"));
        }
        for dir in config["knowledge"].as_array().cloned().unwrap_or_default() {
            if let Some(dir) = dir.as_str() {
                knowledge_directory_checked(&root, dir)?;
            }
        }
        let mut id = sha256_hex(&[
            root.as_bytes(),
            b"\0",
            if channel == "feishu" { b"feishu:" } else { b"" },
            profile.as_bytes(),
        ])[..32]
            .to_string();
        // A relocated binding keeps its ID, including inbox, receipts, cursors
        // and scheduled references. Its old path can later be used independently.
        if channel == "dingtalk" {
            if let Some(run) = inner.runs.values().find(|run| {
                run.binding.channel == channel
                    && run.binding.root == root
                    && run.binding.profile == profile
            }) {
                id.clone_from(&run.binding.id);
            } else if inner.runs.contains_key(&id) {
                id = uuid::Uuid::new_v4().simple().to_string();
            }
        }
        // Node stops an existing run before rewriting its rules and commits
        // that stop immediately.
        let woke = match inner.runs.get_mut(&id) {
            Some(existing) => {
                existing.binding.enabled = false;
                let released = if existing.owns_identity {
                    Some(existing.identity.clone())
                } else {
                    None
                };
                existing.identity = String::new();
                existing.owns_identity = false;
                halt_runtime(existing);
                if let Some(identity) = released {
                    inner.identities.remove(&identity);
                }
                self.persist_run_and_notify(inner, &id);
                binding_owners(inner, &id)
            }
            None => Vec::new(),
        };
        let directory = if channel == "feishu" {
            format!("{RULE_DIR}/feishu")
        } else {
            RULE_DIR.to_string()
        };
        let preferred = inner
            .runs
            .get(&id)
            .and_then(|run| run.binding.rules_dir.clone())
            .unwrap_or(directory);
        let new_channel = (!inner.runs.contains_key(&id)).then_some(channel);
        let rules_dir = Self::binding_rules_dir(inner, &root, &id, preferred, new_channel);
        write_binding_rules(&root, &rules_dir, &config, prompt, false)?;
        if !inner.runs.contains_key(&id) {
            let binding = Binding {
                channel: channel.to_string(),
                id: id.clone(),
                root: root.to_string(),
                profile: profile.to_string(),
                feishu_bot_reply_groups: Vec::new(),
                feishu_bot_mentions: Default::default(),
                enabled: false,
                agent_owner: None,
                agent_id: None,
                peers: Vec::new(),
                rules_dir: None,
                agent_prompt: None,
            };
            inner.runs.insert(id.clone(), Self::new_runtime(binding));
        }
        if let Some(run) = inner.runs.get_mut(&id) {
            run.binding.rules_dir = (rules_dir != RULE_DIR).then_some(rules_dir);
            super::rule_backup::remember(&self.home, &run.binding);
            run.history.clear();
            run.ding_history = Default::default();
        }
        self.persist_run_and_notify(inner, &id);
        Ok((id, woke))
    }

    pub(crate) async fn reuse_channel(
        self: &Arc<Self>,
        channel: &str,
        owner: &str,
        agent_id: &str,
        root: &str,
        prompt: &str,
    ) -> Result<Option<Value>, MessageError> {
        let shared = {
            let inner = self.lock();
            let mut matches = inner
                .runs
                .values()
                .filter(|run| {
                    run.binding.channel == channel
                        && run.binding.root == root
                        // A saved but not yet linked enterprise is also a
                        // candidate. Bind the sole choice or require selection.
                        && (channel == "dingtalk" || run.binding.agent_id.is_some())
                })
                .map(|run| run.binding.id.clone());
            let first = matches.next();
            if channel == "dingtalk" && matches.next().is_some() {
                return Err(MessageError::bad(
                    "Multiple DingTalk bindings; select the account in settings",
                ));
            }
            first
        };
        let Some(shared) = shared else {
            return Ok(None);
        };
        self.bind_agent(owner, agent_id, &shared, true)?;
        self.set_agent_prompt(owner, agent_id, prompt);
        if let Err(error) = self.start(&shared).await {
            let inner = self.lock();
            let reconnecting = inner
                .runs
                .get(&shared)
                .map(|run| run.status == "reconnecting")
                .unwrap_or(false);
            drop(inner);
            if !reconnecting {
                return Err(error);
            }
        }
        self.view(&shared).map(Some)
    }

    pub async fn connect_agent(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        root: &str,
        prompt: &str,
    ) -> Result<Value, MessageError> {
        let root = valid_root(root)?;
        {
            let mut inner = self.lock();
            self.claim_channel(&mut inner, "dingtalk", &root)?;
        }
        if let Some(shared) = self
            .reuse_channel("dingtalk", owner, agent_id, &root, prompt)
            .await?
        {
            return Ok(shared);
        }
        let binding_id = {
            let persona_root = self.persona_root_of(owner, agent_id);
            let inner = self.lock();
            let existing = inner
                .runs
                .values()
                .filter(|run| {
                    Self::has_agent_with(&run.binding, persona_root.as_deref(), owner, agent_id)
                        && run.binding.root == root
                        && run.binding.channel == "dingtalk"
                })
                .map(|run| run.binding.id.clone())
                .collect::<Vec<_>>();
            drop(inner);
            if existing.len() > 1 {
                return Err(MessageError::bad(
                    "Multiple DingTalk bindings; select the account in settings",
                ));
            }
            existing.into_iter().next()
        };
        let binding_id = match binding_id {
            Some(existing) => existing,
            None => {
                let profiles = dingtalk_profiles(&root).await?;
                let selected = select_profile(&profiles).ok_or_else(|| {
                    MessageError::bad("Select a current DingTalk CLI account before connecting")
                })?;
                let occupied = {
                    let inner = self.lock();
                    inner.runs.values().any(|run| {
                        run.binding.root == root
                            && run.binding.channel == "dingtalk"
                            && run.binding.profile == selected
                            && run.binding.agent_id.is_some()
                            && (run.binding.agent_owner.as_deref() != Some(owner)
                                || run.binding.agent_id.as_deref() != Some(agent_id))
                    })
                };
                if occupied {
                    if let Some(shared) = self
                        .reuse_channel("dingtalk", owner, agent_id, &root, prompt)
                        .await?
                    {
                        return Ok(shared);
                    }
                }
                let mut inner = self.lock();
                let existing_same = inner
                    .runs
                    .values()
                    .find(|run| {
                        run.binding.root == root
                            && run.binding.profile == selected
                            && run.binding.channel == "dingtalk"
                    })
                    .map(|run| run.binding.id.clone());
                let _ = self.claim_channel(&mut inner, "dingtalk", &root)?;
                let binding_id = if let Some(existing_same) = existing_same {
                    existing_same
                } else {
                    self.configure_binding(&mut inner, "dingtalk", &root, &selected)?
                };
                drop(inner);
                let _ = self.bind_agent(owner, agent_id, &binding_id, true)?;
                binding_id
            }
        };
        self.set_agent_prompt(owner, agent_id, prompt);
        if let Err(error) = self.start(&binding_id).await {
            let inner = self.lock();
            let reconnecting = inner
                .runs
                .get(&binding_id)
                .map(|run| run.status == "reconnecting")
                .unwrap_or(false);
            drop(inner);
            if !reconnecting {
                return Err(error);
            }
        }
        self.view(&binding_id)
    }

    pub async fn connect_feishu_agent(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        root: &str,
        prompt: &str,
    ) -> Result<Value, MessageError> {
        let root = valid_root(root)?;
        {
            let mut inner = self.lock();
            self.claim_channel(&mut inner, "feishu", &root)?;
        }
        if let Some(shared) = self
            .reuse_channel("feishu", owner, agent_id, &root, prompt)
            .await?
        {
            return Ok(shared);
        }
        let binding_id = {
            let existing = {
                let inner = self.lock();
                inner
                    .runs
                    .values()
                    .find(|run| {
                        run.binding.channel == "feishu"
                            && run.binding.agent_owner.as_deref() == Some(owner)
                            && run.binding.agent_id.as_deref() == Some(agent_id)
                            && run.binding.root == root
                    })
                    .map(|run| run.binding.id.clone())
            };
            let binding_id = match existing {
                Some(existing) => existing,
                None => {
                    let (id, _self) = feishu_identity(&root, None).await.map_err(|error| {
                        let mut failure = MessageError::bad(error.message);
                        if failure.message == FEISHU_NOT_CONFIGURED {
                            failure.code = Some("FEISHU_NOT_CONFIGURED");
                        }
                        failure
                    })?;
                    let mut inner = self.lock();
                    let same = inner
                        .runs
                        .values()
                        .find(|run| {
                            run.binding.channel == "feishu"
                                && run.binding.root == root
                                && run.binding.profile == id
                        })
                        .map(|run| run.binding.id.clone());
                    let _ = self.claim_channel(&mut inner, "feishu", &root)?;
                    if let Some(same) = same {
                        same
                    } else {
                        self.configure_binding(&mut inner, "feishu", &root, &id)?
                    }
                }
            };
            let _ = self.bind_agent(owner, agent_id, &binding_id, true)?;
            binding_id
        };
        self.set_agent_prompt(owner, agent_id, prompt);
        if let Err(error) = self.start(&binding_id).await {
            let inner = self.lock();
            let reconnecting = inner
                .runs
                .get(&binding_id)
                .map(|run| run.status == "reconnecting")
                .unwrap_or(false);
            drop(inner);
            if !reconnecting {
                return Err(error);
            }
        }
        self.view(&binding_id)
    }

    /// Additional enterprises are authorized independently of connect_agent:
    /// connecting would reuse a running listener or start the default identity.
    pub(crate) async fn authorize_dingtalk(
        &self,
        owner: &str,
        agent_id: &str,
        input: &Value,
    ) -> Result<Value, MessageError> {
        let _gate = self
            .login_gate
            .try_lock()
            .map_err(|_| MessageError::bad("已有钉钉授权正在进行，请完成后刷新账号列表"))?;
        let target = match input.get("profile") {
            None => None,
            Some(Value::String(id)) if regex_is_match(r"^[^\s,:]+:[^\s,:]+$", id) => {
                Some(id.as_str())
            }
            _ => return Err(MessageError::bad("请选择有效的钉钉账号")),
        };
        let current_root = || {
            let raw = self
                .personas
                .agent_root(owner, agent_id)
                .unwrap_or_default();
            valid_root(&raw)
        };
        let root = current_root()?;
        let verify = || {
            if current_root()? != root {
                return Err(MessageError::bad("第二大脑已切换，请重新打开钉钉设置"));
            }
            let mut inner = self.lock();
            if inner.closed {
                return Err(MessageError::bad("Service closed"));
            }
            if let Some(profile) = target {
                let linked = inner.runs.values().any(|run| {
                    let binding = &run.binding;
                    binding.root == root
                        && binding.channel == "dingtalk"
                        && binding.profile == profile
                        && ((binding.agent_owner.as_deref() == Some(owner)
                            && binding.agent_id.as_deref() == Some(agent_id))
                            || Self::peer_present(binding, owner, agent_id))
                });
                if !linked {
                    return Err(MessageError::bad("钉钉账号不属于此分身"));
                }
            }
            self.claim_channel(&mut inner, "dingtalk", &root)?;
            Ok(())
        };
        verify()?;
        let before = dingtalk_profiles(&root).await?;
        verify()?;
        login_dws(&root, target).await?;
        let mut after = dingtalk_profiles(&root).await?;
        verify()?;
        let old_ids: HashSet<_> = before["profiles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["id"].as_str())
            .collect();
        let profiles = after["profiles"]
            .as_array()
            .ok_or_else(|| MessageError::bad("无法确认钉钉授权结果，请刷新账号列表"))?;
        if target.is_some_and(|id| !profiles.iter().any(|row| row["id"] == id)) {
            return Err(MessageError::bad("授权结果与所选钉钉账号不一致"));
        }
        let added: Vec<_> = profiles
            .iter()
            .filter_map(|row| row["id"].as_str())
            .filter(|id| !old_ids.contains(id))
            .collect();
        after["added"] = json!(added);
        Ok(after)
    }

    pub async fn login_agent(
        self: &Arc<Self>,
        owner: &str,
        agent_id: &str,
        root: &str,
        prompt: &str,
    ) -> Result<Value, MessageError> {
        let root = valid_root(root)?;
        {
            let mut inner = self.lock();
            self.claim_channel(&mut inner, "dingtalk", &root)?;
        }
        let _gate = self.login_gate.lock().await;
        let profile = {
            let persona_root = self.persona_root_of(owner, agent_id);
            let inner = self.lock();
            let existing = inner
                .runs
                .values()
                .filter(|run| {
                    Self::has_agent_with(&run.binding, persona_root.as_deref(), owner, agent_id)
                        && run.binding.root == root
                        && run.binding.channel == "dingtalk"
                })
                .map(|run| run.binding.profile.clone())
                .collect::<Vec<_>>();
            drop(inner);
            if existing.len() > 1 {
                return Err(MessageError::bad(
                    "Multiple DingTalk bindings; select the account in settings",
                ));
            }
            existing.into_iter().next()
        };
        login_dws(&root, profile.as_deref()).await?;
        self.connect_agent(owner, agent_id, &root, prompt).await
    }

    // -----------------------------------------------------------------------
    // Lifecycle: start / stop / reconnect / listeners
}
