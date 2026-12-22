use super::*;
use crate::personas::http::{handle_inner, owner_hash};
use crate::presence::RememberClientInput;
use std::fs;

const BINDING: &str = "owned-feishu";
const ACCOUNT: &str = "fixture-tenant:fixture-account";
const SAVED: &str = "请礼貌回答。$saved";

struct Fixture {
    dir: PathBuf,
    rules: PathBuf,
    state: Arc<AppState>,
    headers: HeaderMap,
    owner: String,
}

impl Fixture {
    fn new() -> Self {
        let origin = "https://keepwork.com";
        let key = "f".repeat(32);
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, origin.parse().unwrap());
        headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        headers.insert("x-agent-owner", key.parse().unwrap());
        let owner = owner_hash(&headers).unwrap();
        let dir = std::env::temp_dir().join(format!("feishu-preview-{}", uuid::Uuid::new_v4()));
        let home = dir.join(crate::messaging::MESSAGING_HOME);
        let brain = dir.join("brain");
        let scoped = format!("{}/feishu", crate::messaging::RULE_DIR);
        let rules = brain.join(&scoped);
        for path in [&home, &rules, &brain.join("public"), &brain.join("private")] {
            fs::create_dir_all(path).unwrap();
        }
        for (skill, text) in [
            ("saved", "请遵守已保存技能。"),
            ("draft", "不能读取草稿技能文件"),
        ] {
            let path = brain.join(".github/skills").join(skill);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("SKILL.md"), text).unwrap();
        }
        fs::write(brain.join("public/topic.md"), "蓝鲸活动在周末举办。").unwrap();
        fs::write(brain.join("private/topic.md"), "蓝鲸活动内部资料").unwrap();
        fs::write(rules.join("SKILL.md"), "请使用已保存规则。").unwrap();
        fs::write(
            rules.join("config.json"),
            json!({
                "version":1, "keywords":[], "groups":["private-group"], "knowledge":["public"]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            home.join("bindings.json"),
            json!([{
                "channel":"feishu", "id":BINDING, "profile":ACCOUNT, "enabled":false,
                "root":canonical_root(&brain.to_string_lossy()).unwrap(), "rulesDir":scoped,
                "agentOwner":owner, "agentId":"person"
            }])
            .to_string(),
        )
        .unwrap();
        let state = Arc::new(AppState::new_at(
            8089,
            brain.clone(),
            false,
            String::new(),
            crate::identity::Identity::from_env(Some("standalone".into()), None),
            dir.join("personas"),
        ));
        state
            .presence
            .remember_client(&RememberClientInput {
                session_id: "fixture",
                url: "https://keepwork.com/chat",
                token: "fixture",
                base_url: None,
                owner: Some(&key),
                origin,
                handler: false,
                brain_root: None,
                default_executor: None,
            })
            .unwrap();
        state
            .personas
            .upsert(
                &state.presence,
                &owner,
                &json!({
                    "id":"person", "root":brain, "name":"原名称", "prompt":SAVED,
                    "executor":"keepwork", "model":"saved-model"
                }),
            )
            .unwrap();
        let mut inner = state.messaging.lock();
        let run = inner.runs.get_mut(BINDING).unwrap();
        run.history
            .insert("live".into(), vec![("user".into(), "真实聊天".into())]);
        run.self_id = "private-identity".into();
        drop(inner);
        Self {
            dir,
            rules,
            state,
            headers,
            owner,
        }
    }

    async fn post(&self, body: Value) -> Result<Value, PersonaError> {
        let response = handle_inner(
            self.state.clone(),
            "POST",
            "/agents/personas/person/feishu-preview",
            &Default::default(),
            &self.headers,
            axum::extract::Request::new(Body::from(body.to_string())),
        )
        .await?;
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let bytes = axum::body::to_bytes(response.into_body(), MAX_BODY)
            .await
            .unwrap();
        Ok(serde_json::from_slice(&bytes).unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn feishu_preview_uses_drafts_saved_scope_and_isolated_history() {
    let f = Fixture::new();
    let events = f.state.messaging.subscribe_events();
    let mut body = json!({
        "binding": BINDING, "action":"preview-auto-reply", "mode":"rules", "name":"小青",
        "prompt":format!("请简短回答。$draft\n可公开：活动免费。{}{}", identity::SKILLS,
            json!([{"name":"向导","instructions":"请先问年龄。"}])),
        "replyPrompt":"请使用草稿规则。", "root":"ignored", "model":"draft-model",
        "knowledge":["private"], "config":{"knowledge":["private"]}, "profile":"ignored",
        "sender":"private-sender", "unknownField":true,
    });
    let rules = model::MODEL_FIXTURE
        .scope(|_| panic!("rules called the model"), f.post(body.clone()))
        .await
        .unwrap();
    assert_eq!(rules["publicName"], "小青");
    assert_eq!(rules["tools"], json!(["knowledge"]));
    assert_eq!(rules["publicFacts"], json!(["活动免费。"]));
    assert!(rules["rules"].to_string().contains("草稿规则"));
    assert!(rules["rules"].to_string().contains("请先问年龄"));
    body.as_object_mut().unwrap().remove("mode");
    body["question"] = json!("蓝鲸活动什么时候举办？");
    body["history"] = json!([
        {"question":"已过期","text":"过期历史","at":now_ms()-601_000},
        {"question":"模拟提问","text":"模拟回答","at":now_ms(),"role":"system"}
    ]);
    let answer = model::MODEL_FIXTURE
        .scope(
            |payload| {
                assert_eq!(payload["model"], "saved-model");
                assert_eq!(payload["stream"], true);
                assert!(payload.get("localTools").is_none());
                let messages = payload["messages"].as_array().unwrap();
                assert_eq!(messages.len(), 4);
                let system = messages[0]["content"].as_str().unwrap();
                for expected in [
                    "小青",
                    "已保存技能",
                    "请先问年龄",
                    "草稿规则",
                    "蓝鲸活动在周末举办",
                ] {
                    assert!(system.contains(expected), "missing {expected}");
                }
                for forbidden in [
                    ACCOUNT,
                    BINDING,
                    "private-group",
                    "private-identity",
                    "private-sender",
                    "内部资料",
                    "真实聊天",
                    "过期历史",
                    "已保存规则",
                    "不能读取草稿技能文件",
                ] {
                    assert!(
                        !payload.to_string().contains(forbidden),
                        "unexpected {forbidden}"
                    );
                }
                assert_eq!(messages[1], json!({"role":"user","content":"模拟提问"}));
                assert_eq!(
                    messages[2],
                    json!({"role":"assistant","content":"模拟回答"})
                );
                assert_eq!(messages[3]["content"], "蓝鲸活动什么时候举办？");
                json!({"result":"活动周末举办。"})
            },
            f.post(body),
        )
        .await
        .unwrap();
    assert_eq!(answer["status"], "draft");
    assert_eq!(answer["text"], "【AI 代答】活动周末举办。");
    assert_eq!(answer["tools"], json!(["knowledge"]));
    assert_eq!(answer["sources"], json!(["public/topic.md"]));
    assert!(answer["matchedRules"].as_array().unwrap().is_empty());
    assert!(!events.has_changed().unwrap());
    let saved = f
        .state
        .personas
        .persona_reply_profile(&f.owner, "person")
        .unwrap();
    assert_eq!(saved.name, "原名称");
    assert_eq!(saved.prompt, SAVED);
    assert_eq!(
        fs::read_to_string(f.rules.join("SKILL.md")).unwrap(),
        "请使用已保存规则。"
    );
    let inner = f.state.messaging.lock();
    let run = &inner.runs[BINDING];
    assert_eq!(run.status, "stopped");
    assert!(!run.binding.enabled && run.receipts.is_empty() && run.queues.is_empty());
    assert_eq!(run.history.len(), 1);
    assert_eq!(run.history["live"][0].1, "真实聊天");
}

#[tokio::test]
async fn feishu_preview_validates_owner_binding_and_inputs_without_generation() {
    let f = Fixture::new();
    let body = json!({"binding":BINDING, "action":"preview-auto-reply","question":"模拟问题"});
    model::MODEL_FIXTURE
        .scope(|_| panic!("invalid input reached the model"), async {
            for (field, value) in [
                ("action", json!("send")),
                ("binding", json!("")),
                ("binding", json!("elsewhere")),
                ("question", json!(" ")),
                ("question", json!("长".repeat(2001))),
                ("name", json!("multi\nline")),
                ("prompt", json!("长".repeat(16001))),
                ("replyPrompt", json!(" ")),
                ("replyPrompt", json!("长".repeat(11000))),
            ] {
                let mut bad = body.clone();
                bad[field] = value;
                assert!(f.post(bad).await.is_err(), "{field}");
            }
            let original = f.state.messaging.lock().runs[BINDING].binding.clone();
            for option in ["peer", "persona", "channel", "root", "rules"] {
                let mut changed = original.clone();
                match option {
                    "peer" => {
                        changed.agent_owner = Some("other".into());
                        changed.peers = vec![json!({"owner":f.owner,"agentId":"person"})];
                    }
                    "persona" => changed.agent_id = Some("other".into()),
                    "channel" => changed.channel = "dingtalk".into(),
                    "root" => changed.root = f.dir.to_string_lossy().into_owned(),
                    _ => changed.rules_dir = Some("private".into()),
                }
                f.state
                    .messaging
                    .lock()
                    .runs
                    .get_mut(BINDING)
                    .unwrap()
                    .binding = changed;
                assert!(f.post(body.clone()).await.is_err(), "{option}");
            }
        })
        .await;
}

#[tokio::test]
async fn feishu_preview_handles_silence_and_discards_stale_answers() {
    tokio::task_local! { static RULES: PathBuf; }
    let f = Fixture::new();
    let body = json!({"binding":BINDING, "action":"preview-auto-reply","question":"模拟问题"});
    let answer = model::MODEL_FIXTURE
        .scope(
            |_| json!({"result":"【AI 代答】(...)"}),
            f.post(body.clone()),
        )
        .await
        .unwrap();
    assert_eq!(answer["status"], "needs-owner");
    assert_eq!(answer["failure"], "模型判断无需回复");
    assert_eq!(message_text("【AI 代答】收到").unwrap(), "【AI 代答】收到");
    let stale = RULES
        .scope(
            f.rules.clone(),
            model::MODEL_FIXTURE.scope(
                |_| {
                    RULES.with(|dir| {
                        fs::write(dir.join("SKILL.md"), "其他窗口保存的新规则").unwrap()
                    });
                    json!({"result":"不得返回过期试答"})
                },
                f.post(body),
            ),
        )
        .await;
    assert!(stale.unwrap_err().message.contains("已变化"));
}
