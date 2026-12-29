impl MessagingService {
    pub(crate) fn feishu_preview_config(
        &self,
        owner: &str,
        agent_id: &str,
        binding_id: &str,
    ) -> Result<FeishuPreviewConfig, PersonaError> {
        self.with_feishu_binding(owner, agent_id, binding_id, |inner, binding, _| {
            let dir = super::feishu_settings::checked_feishu_rules_dir(inner, binding)?;
            let (config, prompt) = read_rules(&binding.root, Some(dir))?;
            Ok(FeishuPreviewConfig {
                root: binding.root.clone(),
                config,
                prompt,
                profile: binding.profile.clone(),
                rules_dir: dir.to_owned(),
            })
        })
        .map_err(MessageError::into_persona_error)
    }

    // This read-only endpoint cannot follow a matching root into another
    // persona's organization. It never starts a listener or reads the inbox.
    pub(crate) fn dingtalk_preview_config(
        &self,
        owner: &str,
        agent_id: &str,
        binding_id: &str,
        root: &str,
    ) -> Result<(MessageConfig, String), PersonaError> {
        let rules_dir = {
            let inner = self.lock();
            let binding = &inner
                .runs
                .get(binding_id)
                .filter(|run| {
                    run.binding.channel == "dingtalk"
                        && run.binding.root == root
                        && run.binding.agent_owner.as_deref() == Some(owner)
                        && run.binding.agent_id.as_deref() == Some(agent_id)
                })
                .ok_or_else(|| PersonaError::bad("钉钉账号不属于此分身"))?
                .binding;
            binding.rules_dir.clone()
        };
        read_rules(root, rules_dir.as_deref()).map_err(|error| error.into_persona_error())
    }

    pub(crate) fn dingtalk_preview_rules(
        &self,
        owner: &str,
        agent_id: &str,
        binding_id: &str,
        root: &str,
        saved_prompt: &str,
    ) -> Result<(DingScope, auto_reply::DingGuidance, Option<String>), PersonaError> {
        if binding_id.is_empty() {
            return Ok(Default::default());
        }
        let (rules, prompt) = self.dingtalk_preview_config(owner, agent_id, binding_id, root)?;
        // Only the persisted persona may refer to brain files. A temporary
        // prompt can change advice, never which files are read.
        let brain = agent_brain_instructions(root, saved_prompt).map_err(PersonaError::bad)?;
        let model = rules.dingtalk_model().map(str::to_owned);
        Ok((
            rules.dingtalk_scope(false),
            ding_guidance(&brain, &prompt),
            model,
        ))
    }

    pub fn messaging_options(&self, owner: &str, agent_id: &str) -> Value {
        json!({
            "version": 1,
            "nicknameVersion": 1,
            "nicknameRoutingVersion": 1,
            "roleWriteVersion": 1,
            "feishuSettingsVersion": 1,
            "feishuResponderVersion": 1,
            "feishuGroupDeliveryVersion": 1,
            "feishuBotMentionVersion": 1,
            "feishuPreviewVersion": 1,
            "feishuPublicBrainVersion": 1,
            "dingtalkAutoReplyPreviewVersion": 1,
            "dingtalkPreviewWikiVersion": 1,
            "dingtalkBrainSearchVersion": 1,
            "dingtalkResponderVersion": 1,
            "dingtalkMultiAccountVersion": 1,
            "dingtalkBrainMigrationVersion": 1,
            "dingtalkBrainConflict": self.dingtalk_brain_conflict(owner, agent_id,
                &self.personas.agent_root(owner, agent_id).unwrap_or_default()),
            "dingtalkNewAccountDefaults": { "config": default_config(), "prompt": DING_DEFAULT_PROMPT },
            "channels": agent_bindings_views(self, owner, agent_id),
        })
    }

    pub async fn agent_groups(
        &self,
        owner: &str,
        agent_id: &str,
        binding: &str,
        query: &str,
    ) -> Result<Value, MessageError> {
        self.assert_agent_binding(owner, agent_id, binding)?;
        let (channel, root, profile) = {
            let inner = self.lock();
            let run = inner
                .runs
                .get(binding)
                .ok_or_else(|| MessageError::bad("Messaging configuration not found"))?;
            (
                run.binding.channel.clone(),
                run.binding.root.clone(),
                run.binding.profile.clone(),
            )
        };
        let mut groups = if channel == "feishu" {
            feishu_groups(&root, &profile, query, &self.metadata_gate).await?
        } else {
            dingtalk_groups(&root, &profile, query).await?
        };
        if let Some(rows) = groups["groups"].as_array_mut() {
            rows.truncate(50);
            let mut inner = self.lock();
            for row in rows {
                if let Some(key) = row["id"].as_str() {
                    let name = row["name"].as_str().unwrap_or(key).to_string();
                    // An unresolved Feishu row still carries name=id for older
                    // clients. Do not overwrite a real cached name with it.
                    if !name.is_empty() && (channel != "feishu" || name != key) {
                        inner
                            .group_names
                            .insert(format!("{binding}\0{key}"), (name, now_ms()));
                        if inner.group_names.len() > 1000 {
                            let first = inner.group_names.keys().next().cloned();
                            if let Some(first) = first {
                                inner.group_names.remove(&first);
                            }
                        }
                    }
                }
            }
        }
        Ok(groups)
    }
}

pub(crate) fn role_user() -> String {
    "user".to_string()
}

pub(super) fn binding_responder(binding: &Value, owner: &str, agent_id: &str) -> &'static str {
    if binding["agentId"].is_null() && binding["agentOwner"].is_null() {
        "unbound"
    } else if binding["agentId"] != agent_id {
        "other"
    } else if binding["agentOwner"] == owner {
        "current"
    } else if binding["peers"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|peer| peer["owner"] == owner && peer["agentId"] == agent_id)
    }) {
        "peer"
    } else {
        "other"
    }
}

pub(crate) fn agent_bindings_views(
    service: &MessagingService,
    owner: &str,
    agent_id: &str,
) -> Vec<Value> {
    service
        .agent_bindings(owner, agent_id)
        .iter()
        .map(|binding| {
            let responder = binding_responder(binding, owner, agent_id);
            json!({
                "responder": responder,
                "binding": binding["id"],
                "channel": binding["channel"],
                "account": binding["profile"],
                "status": binding["status"],
                "error": binding["error"],
                "nicknameErrors": binding["nicknameErrors"],
                "listening": binding["listening"],
            })
        })
        .collect()
}

