//! Resolve overlapping group deliveries before a job can use a model or send.
//! Private messages and inbox contents always remain scoped to their binding.
use super::inbox::IncomingDecision;
use super::policy::{sha256_hex, Incoming};
use super::service::{Binding, Inner, MessageJob};
use super::*;

const SETTLE_MS: u64 = 1_500;

pub(super) struct GroupDecision {
    conversation: String,
    // A stopped listener must not silently transfer a targeted reply to a
    // lower priority candidate. Keep its vote until this decision expires.
    votes: HashMap<String, bool>,
}

fn same_persona(a: &Binding, b: &Binding) -> bool {
    b.channel == "dingtalk"
        && b.root == a.root
        && b.agent_owner == a.agent_owner
        && b.agent_id == a.agent_id
}

// Same format as the Node runtime. Never correlate by message ID alone.
fn group_key(b: &Binding, m: &Incoming) -> Option<String> {
    if b.channel != "dingtalk" || m.kind == "direct" {
        return None;
    }
    let parts = [
        b.agent_owner.as_deref()?,
        b.agent_id.as_deref()?,
        &b.root,
        &m.conversation,
        &m.id,
        &m.sender,
    ];
    Some(format!(
        "ding-group:{}",
        sha256_hex(&[parts.join("\0").as_bytes()])
    ))
}

fn targeted(m: &Incoming, self_id: &str) -> bool {
    m.kind == "mention"
        || m.mentioned_self
        || (!m.recovered
            && !self_id.is_empty()
            && m.quoted.as_ref().is_some_and(|q| q.sender == self_id))
}

fn mark_ignored(inner: &mut Inner, id: &str, job: &MessageJob, ambiguous: bool) {
    if let Some(receipt) = inner.runs.get_mut(id).and_then(|run| {
        run.receipts
            .iter_mut()
            .rev()
            .find(|r| r["id"] == job.receipt_id)
    }) {
        receipt["state"] = json!("ignored");
        receipt["reason"] = if ambiguous {
            json!("ambiguous-enterprise")
        } else {
            json!("duplicate-enterprise")
        };
    }
    if ambiguous {
        if let Some(row) = inner.inbox.get_mut(id).and_then(|inbox| {
            inbox.messages.iter_mut().rev().find(|row| {
                row["direction"] == "in"
                    && row["conversation"] == job.message.conversation
                    && row["id"] == job.message.id
                    && row["sender"] == job.message.sender
            })
        }) {
            row["needsAttention"] = json!(true);
        }
    }
}

/// Called while holding the same lock as decide_incoming. Only real, eligible
/// queued replies get votes. Existing dedup, rate limits and pause checks apply.
pub(super) fn admit(
    inner: &mut Inner,
    id: &str,
    message: &Incoming,
    decision: IncomingDecision,
) -> (IncomingDecision, Option<String>) {
    use IncomingDecision::*;
    let Some(run) = inner.runs.get(id) else {
        return (decision, None);
    };
    let Some(key) = group_key(&run.binding, message) else {
        return (decision, None);
    };
    let explicit = targeted(message, &run.self_id);
    if !matches!(decision, SaveQueue) {
        // A keyword and a later @ can arrive through two DWS consumers of
        // the same profile. Upgrade the pending vote without a second job.
        if explicit
            && !message.automated
            && message.time >= run.since
            && run.binding.enabled
            && run.status == "listening"
            && matches!(decision, Done)
        {
            if let Some(vote) = inner
                .pending_groups
                .get_mut(&key)
                .and_then(|group| group.votes.get_mut(id))
            {
                *vote = true;
            }
        }
        return (decision, None);
    }
    let pending = inner.pending_groups.contains_key(&key);
    let mut competing = false;
    let mut duplicate = false;
    for other in inner.runs.values() {
        if other.binding.id == id {
            continue;
        }
        competing |= other.binding.enabled && same_persona(&run.binding, &other.binding);
        // The digest already contains the owner and persona as they were
        // at admission, even if that listener was subsequently reassigned.
        duplicate |= !pending && other.seen.contains(&key);
    }
    let run = inner.runs.get_mut(id).unwrap();
    // Recording the claim with the normal seen list also suppresses a
    // delayed delivery after restart, including uncertain send outcomes.
    if run.seen.len() >= 10_000 {
        run.seen.remove(0);
    }
    run.seen.push(key.clone());
    let queue = run.queues.get_mut(&message.conversation).unwrap();
    if duplicate {
        let job = queue.pop_back().unwrap();
        mark_ignored(inner, id, &job, false);
        return (Save, None);
    }
    if !competing && !pending {
        return (SaveQueue, None);
    }
    queue.back_mut().unwrap().pending_group = Some(key.clone());
    inner
        .pending_groups
        .entry(key.clone())
        .or_insert_with(|| GroupDecision {
            conversation: message.conversation.clone(),
            votes: HashMap::new(),
        })
        .votes
        .insert(id.to_owned(), explicit);
    (Save, (!pending).then_some(key))
}

/// Releasing the sole winner and discarding the rest is one locked operation.
/// A tie is handed to the owner, never resolved by iteration order.
pub(super) fn settle(inner: &mut Inner, key: &str) -> Vec<String> {
    let Some(group) = inner.pending_groups.remove(key) else {
        return vec![];
    };
    let best = group.votes.values().any(|&v| v);
    let ambiguous = group.votes.values().filter(|&&v| v == best).count() > 1;
    let mut changed = Vec::new();
    for (id, explicit) in group.votes {
        let Some(queue) = inner
            .runs
            .get_mut(&id)
            .and_then(|run| run.queues.get_mut(&group.conversation))
        else {
            continue;
        };
        let Some(index) = queue
            .iter()
            .position(|job| job.pending_group.as_deref() == Some(key))
        else {
            continue;
        };
        if explicit == best && !ambiguous {
            queue[index].pending_group = None;
        } else {
            let job = queue.remove(index).unwrap();
            mark_ignored(inner, &id, &job, ambiguous);
        }
        changed.push(id);
    }
    changed
}

impl MessagingService {
    pub(super) fn schedule_group_decision(self: &Arc<Self>, key: String) {
        let service = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(SETTLE_MS)).await;
            let changed = {
                let mut inner = service.lock();
                if inner.closed {
                    return;
                }
                settle(&mut inner, &key)
            };
            for id in &changed {
                service.save_all(id);
            }
            for id in changed {
                service.pump_now(&id).await;
            }
        });
    }
}
