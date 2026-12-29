impl MessagingService {
    pub(crate) async fn receive_event(
        self: &Arc<Self>,
        binding_id: &str,
        generation: u64,
        event: Value,
    ) {
        let (binding, self_id, since) = {
            let inner = self.lock();
            let Some(run) = inner.runs.get(binding_id).filter(|run| {
                run.generation == generation
                    && run.binding.enabled
                    && run.binding.channel == "dingtalk"
            }) else {
                return;
            };
            let (_, corp) = run.binding.listener_slot();
            if !belongs_to_organization(&event, corp)
                || !belongs_to_organization(&event["quoted_message"], corp)
            {
                return;
            }
            (run.binding.clone(), run.self_id.clone(), run.since)
        };
        let Some(mut message) = incoming_from_event(&event) else {
            return;
        };
        // A directly bound assistant has no circle role. Only match its
        // exact public name on our own account, not other users' headings.
        if message.kind != "direct" && message.sender == self_id && !message.automated {
            if let (Some(owner), Some(id)) = (&binding.agent_owner, &binding.agent_id) {
                if id != "default-persona" {
                    if let Some(profile) = self.personas.persona_reply_profile(owner, id) {
                        let alias =
                            crate::personas::identity::public_name(&profile.name, &profile.prompt)
                                .unwrap_or("分身");
                        let tag = ding_persona_tag(alias, None);
                        message.automated =
                            message.text.lines().next().is_some_and(|line| line == tag);
                    }
                }
            }
        }
        if message.kind != "direct" && event["quoted_message"].is_object() {
            if self
                .lock()
                .runs
                .get(binding_id)
                .is_none_or(|run| run.self_id == message.sender)
            {
                return;
            }
            let configured = read_rules(&binding.root, binding.rules_dir.as_deref())
                .is_ok_and(|(config, _)| config.groups.contains(&message.conversation));
            if !configured {
                message.quoted = None;
            } else if message.quoted.is_none() {
                message.quoted = super::dingtalk_quote::resolve_partial_quote(
                    &binding.root,
                    &binding.profile,
                    &message,
                    &event["quoted_message"],
                )
                .await;
            }
        }
        // A group event can precede the native @ event. A verified self
        // quote already triggers a job, but the outer @ still selects its role.
        let quotes_self = message.quoted.as_ref().is_some_and(|q| q.sender == self_id);
        if message.kind == "group"
            && message.time >= since
            && !message.automated
            && !self_id.is_empty()
            && message.sender != self_id
            && (event["quoted_message"].is_null() || quotes_self)
            && !event["forward_messages"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        {
            if let Some(token) = group_address(&message.text) {
                let eligible = read_rules(&binding.root, binding.rules_dir.as_deref()).is_ok_and(
                    |(config, _)| {
                        config.groups.contains(&message.conversation)
                            && (quotes_self
                                || trigger(&message, &config, since, &self_id) == "not-triggered")
                    },
                );
                if eligible {
                    message.mentioned_self = matches!(
                        tokio::time::timeout(
                            std::time::Duration::from_secs(8),
                            addressed_to_self(
                                &binding.root,
                                &binding.profile,
                                &message.conversation,
                                &self_id,
                                token
                            ),
                        )
                        .await,
                        Ok(Some(true))
                    );
                }
            }
        }
        self.handle_incoming_generation(binding_id, message, false, Some(generation))
            .await;
    }

    pub(super) fn select_circle_reply(
        &self,
        binding: &Binding,
        message: &Incoming,
    ) -> Option<CircleReply> {
        if binding.channel != "dingtalk"
            || binding.agent_id.as_deref() != Some("default-persona")
            || message.kind == "direct"
            || message.recovered
            || message.automated
            || automated_text(&message.text)
        {
            return None;
        }
        let target =
            json!({"channel":binding.channel,"account":binding.profile,"id":message.conversation});
        self.personas.circle_reply(
            &self.home,
            binding.agent_owner.as_deref()?,
            &binding.root,
            &target,
            &message.text,
            message.kind == "mention" || message.mentioned_self,
        )
    }

    pub(crate) async fn handle_incoming_generation(
        self: &Arc<Self>,
        binding_id: &str,
        message: Incoming,
        recovered: bool,
        generation: Option<u64>,
    ) {
        let mut message = message;
        message.recovered = recovered;
        let Some(binding) = self
            .lock()
            .runs
            .get(binding_id)
            .map(|run| run.binding.clone())
        else {
            return;
        };
        let all_groups = Self::has_available_agent(&binding, &self.personas.lock().rows);
        let route = if all_groups {
            self.select_circle_reply(&binding, &message)
        } else {
            None
        };
        let (decision, pending) = {
            let mut inner = self.lock();
            if generation.is_some_and(|value| {
                inner
                    .runs
                    .get(binding_id)
                    .is_none_or(|run| run.generation != value)
            }) {
                return;
            }
            let decision = decide_routed(
                &mut inner, binding_id, &message, recovered, all_groups, route,
            );
            enterprise::admit(&mut inner, binding_id, &message, decision)
        };
        if let Some(key) = pending {
            self.schedule_group_decision(key);
        }
        match decision {
            IncomingDecision::Done => {}
            IncomingDecision::Save => self.save_all(binding_id),
            IncomingDecision::SaveQueue => {
                self.save_all(binding_id);
                let service = Arc::clone(self);
                let watched = binding_id.to_string();
                tokio::spawn(async move {
                    service.pump_now(&watched).await;
                });
            }
        }
    }

    /// Persists binding state, receipts and inbox, then bumps persona watchers.
    pub fn save_all(&self, binding_id: &str) {
        let owners = {
            let inner = self.lock();
            self.persist_bindings(&inner);
            self.save_inbox(&inner);
            if let Some(run) = inner.runs.get(binding_id) {
                self.persist_run(run);
            }
            binding_owners(&inner, binding_id)
        };
        self.bump_owners(owners);
    }

}
