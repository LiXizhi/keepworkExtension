use super::*;
use super::{dingtalk::*, feishu::*, lifecycle::*, policy::*};

fn message(id: &str, conversation: &str, text: &str, kind: &str) -> Incoming {
    Incoming {
        id: id.into(),
        conversation: conversation.into(),
        sender: "sender-1".into(),
        text: text.into(),
        time: now_ms(),
        kind: kind.into(),
        thread: None,
        automated: false,
        mentioned_self: false,
        quoted: None,
        recovered: false,
    }
}

struct LifecycleFixture {
    home: PathBuf,
    service: Arc<MessagingService>,
}

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

impl LifecycleFixture {
    fn new() -> Self {
        let home = std::env::temp_dir().join(format!("kp-messaging-{}", uuid::Uuid::new_v4()));
        let root = home.join("brain");
        std::fs::create_dir_all(&root).unwrap();
        let rules = root.join(RULE_DIR);
        std::fs::create_dir_all(&rules).unwrap();
        std::fs::write(rules.join("config.json"), default_config().to_string()).unwrap();
        std::fs::write(rules.join("SKILL.md"), DEFAULT_PROMPT).unwrap();
        let service = MessagingService::open(
            home.join("messaging"),
            PersonaStore::open(home.join("personas")),
            Arc::new(PresenceState::new()),
        );
        let mut run = MessagingService::new_runtime(super::service::Binding {
            id: "binding".into(),
            channel: "dingtalk".into(),
            root: valid_root(&root.to_string_lossy()).unwrap(),
            profile: "corp:user".into(),
            enabled: true,
            ..Default::default()
        });
        run.status = "listening".into();
        run.identity = "corp:user".into();
        run.owns_identity = true;
        {
            let mut inner = service.lock();
            inner.identities.insert(run.identity.clone());
            inner.runs.insert("binding".into(), run);
        }
        Self { home, service }
    }
}

impl Drop for LifecycleFixture {
    fn drop(&mut self) {
        self.service.lock().closed = true;
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn message_action_fixture(
    channel: &str,
    state: &str,
    direction: &str,
) -> (LifecycleFixture, Value) {
    let f = LifecycleFixture::new();
    let mut inner = f.service.lock();
    let run = inner.runs.get_mut("binding").unwrap();
    run.binding.channel = channel.into();
    run.binding.agent_owner = Some("owner".into());
    run.binding.agent_id = Some("default-persona".into());
    let chat = "oc_example";
    let row = json!({"id":"om_target","time":42,"conversation":chat,"text":"same text",
        "state":state,"direction":direction,"kind":"group","sender":"user"});
    let store = inner.inbox.entry("binding".into()).or_default();
    store.messages.push(row.clone());
    let mut other = row;
    other["id"] = json!("om_other");
    store.messages.push(other);
    drop(inner);
    (
        f,
        json!({"action":"recall","confirmed":true,"channel":channel,"binding":"binding",
        "messageId":"om_target","time":42,"conversation":chat,"direction":direction}),
    )
}

fn elapse_wait(service: &MessagingService, binding_id: &str) {
    for queue in service
        .lock()
        .runs
        .get_mut(binding_id)
        .unwrap()
        .queues
        .values_mut()
    {
        for job in queue {
            job.ready_at = 0;
        }
    }
}

#[path = "tests/dingtalk_quotes.rs"]
mod dingtalk_quotes;
#[path = "tests/enterprise.rs"]
mod enterprise_cases;
#[path = "tests/feishu.rs"]
mod feishu;
#[path = "tests/lifecycle.rs"]
mod lifecycle;
#[path = "tests/listener.rs"]
mod listener;
#[path = "tests/message_actions.rs"]
mod message_actions;
#[path = "tests/policy.rs"]
mod policy;
#[path = "tests/read_receipts.rs"]
mod read_receipts;
#[path = "tests/read_sync.rs"]
mod read_sync;
