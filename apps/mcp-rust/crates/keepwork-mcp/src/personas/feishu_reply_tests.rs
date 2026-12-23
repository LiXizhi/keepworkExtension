use super::*;
use crate::personas::http::{handle_inner, owner_hash};
use crate::presence::RememberClientInput;
use std::fs;

#[test]
fn feishu_calendar_uses_the_turn_clock_and_requested_zone() {
    let now = DateTime::parse_from_rfc3339("2026-12-22T13:15:00-04:00").unwrap();
    for question in [
        "@小明 今天星期几",
        "@小明 今天星期几  几月几号",
        "今天几月几日星期几",
        "请问，今天是星期几？今天几号呢？",
        "今天几月几号、周几？",
        "今天是几月几号\u{3000}和星期几",
        "几号\n星期几？",
        "@_user_1\u{a0}今天是周几？",
        "请问，今天是几月几号？",
        "星期几",
    ] {
        assert_eq!(
            clock_answer(question, now).as_deref(),
            Some("今天是2026年12月22日，星期二。")
        );
    }
    for (question, expected) in [
        ("昨天是星期几", "昨天是2026年12月21日，星期一。"),
        ("明天几号", "明天是2026年12月23日，星期三。"),
        (
            "北京时间今天星期几",
            "北京时间今天是2026年12月23日，星期三。",
        ),
        ("现在几点了？", "现在是13:15。"),
        (
            "今天是星期几，几月几号，现在几点？",
            "今天是2026年12月22日，星期二。现在是13:15。",
        ),
        ("明天几月几日，星期几", "明天是2026年12月23日，星期三。"),
        (
            "北京时间今天星期几  几月几号",
            "北京时间今天是2026年12月23日，星期三。",
        ),
    ] {
        assert_eq!(clock_answer(question, now).as_deref(), Some(expected));
    }
    let year_end = DateTime::parse_from_rfc3339("2026-12-31T23:59:59+08:00").unwrap();
    assert_eq!(
        clock_answer("今天几号，明天周几", year_end).as_deref(),
        Some("今天是2026年12月31日，星期四。明天是2027年1月1日，星期五。")
    );
    for question in [
        "2026-12-09 是星期几？",
        "今天星期几，明天上班吗？",
        "今天星期几  几月几号，下午几点开会？",
        "今天和明天的安排",
        "今天星期几？2026年12月9日又是星期几？",
        "明天几点了？",
        "今天几号和",
        "他说“今天星期几”是什么意思？",
        "今天几点开会？",
        "纽约今天星期几？",
    ] {
        assert_eq!(clock_answer(question, now), None, "{question}");
    }
}

#[test]
fn feishu_only_the_sender_adds_a_signature() {
    for response in [
        "收到！【AI 代答】我在群里了。",
        "【AI代答】收到！【小明 · AI 代答】我在群里了。",
        " 【小明 · AI】 收到！我在群里了。 【AI 代答】 ",
    ] {
        let body = reply_body_only(response);
        assert_eq!(body, "收到！我在群里了。");
        assert_eq!(
            message_text(&body).unwrap(),
            "【AI 代答】收到！我在群里了。"
        );
    }
    assert_eq!(
        reply_body_only("【通知】AI 代答怎么开？"),
        "【通知】AI 代答怎么开？"
    );
    assert!(message_text(&reply_body_only("【AI 代答】 (...)")).is_none());
    assert!(message_text(&reply_body_only("【AI 代答】")).is_none());
}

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
async fn feishu_reply_clock_resists_stale_history_and_preserves_silence() {
    let f = Fixture::new();
    let body = json!({
        "binding":BINDING, "action":"preview-auto-reply","question":"@小明 今天星期几  几月几号",
        "history":[{"question":"今天几号？","text":"今天是2026-12-09，星期三。","at":now_ms()}],
    });
    let before = chrono::Local::now().fixed_offset();
    let answer = model::MODEL_FIXTURE
        .scope(
            |payload| {
                let messages = payload["messages"].as_array().unwrap();
                let system = messages[0]["content"].as_str().unwrap();
                assert!(system.contains("本轮助手本机时间"));
                assert!(system.contains("（UTC"));
                assert!(messages[2]["content"]
                    .as_str()
                    .unwrap()
                    .contains("2026-12-09"));
                json!({"result":"【AI 代答】按聊天时间 **2026-12-09** 回你：今天是**星期三**。"})
            },
            f.post(body.clone()),
        )
        .await
        .unwrap();
    let after = chrono::Local::now().fixed_offset();
    assert_eq!(answer["status"], "draft");
    assert!([before, after].iter().any(|t| {
        answer["text"] == format!("【AI 代答】{}", clock_answer("今天星期几", *t).unwrap())
    }));
    let silent_replies: [fn(&Value) -> Value; 2] = [
        |_| json!({"result":"【AI 代答】(...)"}),
        |_| json!({"result":"【小明 · AI 代答】"}),
    ];
    for silent in silent_replies {
        let decision = model::MODEL_FIXTURE
            .scope(silent, f.post(body.clone()))
            .await
            .unwrap();
        assert_eq!(decision["status"], "needs-owner");
        assert_eq!(decision["failure"], "模型判断无需回复");
    }
}

#[tokio::test]
#[ignore = "requires a local Paracraft brain, no network or model"]
async fn feishu_live_model_from_real_wiki() {
    let root = std::env::var("KEEPWORK_TEST_PARACRAFT_BRAIN").unwrap();
    let cfg = crate::messaging::policy::channel_defaults("feishu");
    let config = crate::messaging::policy::config_value(&cfg).unwrap();
    for question in ["@小明 活动模型是什么", "什么是活动模型？"] {
        let evidence = FeishuEvidence::retrieve(&root, &config, question).await;
        let text = exact_definition(&evidence.0.knowledge, question).unwrap();
        assert!(text.contains("bone hierarchy"));
        assert!(text.ends_with("_wiki/notes/paracraft-features.md"));
    }
    for question in ["@小明 3d世界种机关的作用是什么", "3D世界中的机关有什么用？"]
    {
        let evidence = FeishuEvidence::retrieve(&root, &config, question).await;
        let example = purpose_example(&evidence.0, question).unwrap();
        assert!(example.contains("拖动机关打开门"));
        assert!(example.ends_with("_wiki/notes/open-apps-iot-vr-papers.md"));
    }
}

#[tokio::test]
async fn feishu_preview_uses_matching_exercise_when_model_reuses_an_old_citation() {
    let f = Fixture::new();
    let brain = f.dir.join("brain");
    fs::create_dir_all(brain.join("_wiki")).unwrap();
    fs::write(
        brain.join("_wiki/game.md"),
        "| 项目2：迷宫 | 1 布置场景 / 2 拉动拉杆升起吊桥 |",
    )
    .unwrap();
    fs::write(
        f.rules.join("config.json"),
        crate::messaging::policy::channel_defaults("feishu").to_string(),
    )
    .unwrap();
    let body = json!({"binding":BINDING,"question":"@小明 拉杆有什么用？"});
    let answer = model::MODEL_FIXTURE
        .scope(
            |_| json!({"result":"来源：_wiki/previous.md"}),
            f.post(body.clone()),
        )
        .await
        .unwrap();
    let text = answer["text"].as_str().unwrap();
    assert!(
        text.contains("拉动拉杆升起吊桥") && text.ends_with("_wiki/game.md"),
        "{text}"
    );
    let silent = model::MODEL_FIXTURE
        .scope(|_| json!({"result":"(...)"}), f.post(body))
        .await
        .unwrap();
    assert_eq!(silent["status"], "needs-owner");
}

#[tokio::test]
async fn feishu_exclusion_blocks_nested_sources_and_draft_overrides() {
    let f = Fixture::new();
    let brain = f.dir.join("brain");
    fs::create_dir_all(brain.join("_wiki/hidden")).unwrap();
    fs::write(brain.join("_wiki/hidden/topic.md"), "蓝鲸活动在内部举行。").unwrap();
    let mut config = crate::messaging::policy::channel_defaults("feishu");
    config["feishuExcludedDirectories"] = json!(["private", "_wiki\\hidden"]);
    fs::write(f.rules.join("config.json"), config.to_string()).unwrap();
    let answer = model::MODEL_FIXTURE.scope(|payload| {
        assert!(!payload.to_string().contains("内部"));
        assert!(payload.to_string().contains("周末举办"));
        json!({"result":"周末举办。"})
    }, f.post(json!({"binding":BINDING,"question":"蓝鲸活动什么时候举办？","config":{"feishuExcludedDirectories":[]}}))).await.unwrap();
    assert_eq!(answer["sources"], json!(["public/topic.md"]));
}

#[test]
fn feishu_citations_are_resolved_only_from_this_turn() {
    let sources = vec!["_wiki/notes/lesson.md".to_owned()];
    assert_eq!(
        checked_citation("可用来开门。\n来源：1", &sources).unwrap(),
        "可用来开门。\n来源：_wiki/notes/lesson.md"
    );
    for text in [
        "来源：0",
        "来源：[2]",
        "来源：_wiki/notes/other.md",
        "见 `_wiki/前一题.md`",
    ] {
        assert!(checked_citation(text, &sources).is_none());
    }
    assert_eq!(checked_citation("好的。", &[]).as_deref(), Some("好的。"));
}

#[test]
fn feishu_purpose_query_keeps_the_subject_and_leaves_other_questions_intact() {
    for (q, topic) in [
        ("@小明 3d世界种机关的作用是什么", "机关"),
        ("在3D世界中的机关有什么用？", "机关"),
        ("请问，电影方块的作用是什么？", "电影方块"),
        ("它有什么用", "它有什么用"),
        ("机关的作用是什么，能演示吗", "机关的作用是什么，能演示吗"),
        ("今天星期几", "今天星期几"),
    ] {
        assert_eq!(knowledge_query(q), topic);
    }
}

#[test]
fn feishu_only_quotes_a_matching_glossary_entry() {
    let sources = "来源：_wiki/page.md\n| Live Model (活动模型) | Advanced rigged character |";
    for q in [
        "活动模型的报价是什么",
        "活动模型是什么，多少钱",
        "活动模型怎么用",
        "活动是什么",
    ] {
        assert_eq!(exact_definition(sources, q), None);
    }
    assert_eq!(
        exact_definition(
            "来源：_wiki/page.md\n| 课堂案例 | 魔方、活动模型和编程 |",
            "什么是活动模型"
        ),
        None
    );
}

#[tokio::test]
async fn feishu_preview_distinguishes_disabled_lookup_from_no_hits() {
    let f = Fixture::new();
    let brain = f.dir.join("brain");
    fs::write(brain.join("public/topic.md"), "蓝鲸在周末举办讲座。").unwrap();
    fs::create_dir_all(brain.join("_wiki")).unwrap();
    fs::write(
        brain.join("_wiki/hidden.md"),
        "活动模型是未授权的内部词条。",
    )
    .unwrap();
    for paths in [json!([]), json!(["public"])] {
        let mut config = crate::messaging::policy::default_config();
        config["knowledge"] = paths.clone();
        fs::write(f.rules.join("config.json"), config.to_string()).unwrap();
        let answer = model::MODEL_FIXTURE
            .scope(
                |payload| {
                    assert!(!payload.to_string().contains("内部词条"));
                    json!({"result":"公司大脑的 wiki 里目前没有专门条目。"})
                },
                f.post(
                    json!({"binding":BINDING,"question":"活动模型是什么","knowledge":["_wiki"]}),
                ),
            )
            .await
            .unwrap();
        let text = answer["text"].as_str().unwrap();
        assert!(!text.contains("没有专门条目"), "{text}");
        assert_eq!(answer["sources"], json!([]));
        if paths == json!([]) {
            assert!(text.contains("未启用"), "{text}");
            assert_eq!(answer["tools"], json!([]));
        } else {
            assert!(text.contains("未找到"), "{text}");
            assert_eq!(answer["tools"], json!(["knowledge"]));
        }
    }
}

#[tokio::test]
async fn feishu_preview_answers_only_from_an_authorized_exact_definition() {
    let f = Fixture::new();
    let brain = f.dir.join("brain");
    fs::create_dir_all(brain.join("_wiki/notes")).unwrap();
    fs::write(brain.join("_wiki/notes/features.md"),
        "## 词表\n\n| Live Model (活动模型) | Advanced rigged character with full bone hierarchy for use as actor |").unwrap();
    fs::write(
        f.rules.join("config.json"),
        json!({"version":1,"keywords":[],"groups":[],"knowledge":["_wiki"]}).to_string(),
    )
    .unwrap();
    let body = json!({"binding":BINDING,"question":"@小明 活动模型是什么？"});
    let result = model::MODEL_FIXTURE.scope(|payload| {
        let system = payload["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("bone hierarchy"));
        json!({"result":"【AI 代答】公司大脑的 wiki 里目前没有专门条目，我不能在未获准资料的情况下编造定义。"})
    }, f.post(body.clone())).await.unwrap();
    let text = result["text"].as_str().unwrap();
    assert!(
        text.contains("bone hierarchy") && text.contains("_wiki/notes/features.md"),
        "{text}"
    );
    assert_eq!(result["sources"], json!(["_wiki/notes/features.md"]));
    let silent = model::MODEL_FIXTURE
        .scope(|_| json!({"result":"(...)"}), f.post(body.clone()))
        .await
        .unwrap();
    assert_eq!(silent["status"], "needs-owner");
    let good = model::MODEL_FIXTURE
        .scope(
            |_| json!({"result":"活动模型是带有完整骨骼层级的角色。来源：_wiki/notes/features.md"}),
            f.post(body),
        )
        .await
        .unwrap();
    assert_eq!(
        good["text"],
        "【AI 代答】活动模型是带有完整骨骼层级的角色。来源：_wiki/notes/features.md"
    );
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
                    "本轮助手本机时间",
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
