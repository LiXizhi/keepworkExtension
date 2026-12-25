//! Select one explicitly enabled persona for a live DingTalk circle turn.
//! Keep the channel owner and knowledge permissions on the original binding.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CircleReply {
    pub(crate) agent_id: String,
    pub(crate) role: String,
    pub(crate) context: String,
    pub(crate) named: bool,
}

fn normalized(text: &str) -> String {
    text.nfkc()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn addressed(text: &str, name: &str) -> bool {
    let name = normalized(name);
    if name.is_empty() {
        return false;
    }
    let mut input = text
        .trim_start()
        .trim_start_matches(['@', '＠'])
        .nfkc()
        .flat_map(char::to_lowercase);
    for c in name.chars() {
        if input.find(|v| !v.is_whitespace()) != Some(c) {
            return false;
        }
    }
    input
        .next()
        .is_none_or(|c| c.is_whitespace() || ",:、.!?。;请帮你在".contains(c))
}

// Match the body only, never the @ display name, quote, or circle title.
fn relevant(role: &str, question: &str) -> bool {
    let role = normalized(role);
    if role.is_empty() {
        return false;
    }
    if question.contains(&role) {
        return true;
    }
    matches!(
        role.as_str(),
        "测试工程师" | "软件测试工程师" | "测试人员" | "qa" | "qa工程师" | "testengineer"
    ) && [
        "测试",
        "用例",
        "回归验证",
        "复现",
        "缺陷",
        "验收标准",
        "冒烟",
        "bug",
        "testcase",
        "regressiontest",
        "testplan",
    ]
    .iter()
    .any(|term| question.contains(term))
}

impl PersonaStore {
    pub(crate) fn circle_reply(
        &self,
        home: &Path,
        owner: &str,
        root: &str,
        target: &Value,
        text: &str,
        mentioned: bool,
    ) -> Option<CircleReply> {
        let key = identity_key(target);
        let body = if mentioned {
            text.trim_start()
                .strip_prefix(['@', '＠'])
                .and_then(|s| s.split_once(char::is_whitespace))
                .map_or(text, |(_, rest)| {
                    rest.trim_start_matches(|c: char| c.is_whitespace() || "，,:：".contains(c))
                })
        } else {
            text
        };
        // Never hold a persona or messaging lock while reading brain files.
        let agents: Vec<_> = self
            .lock()
            .rows
            .values()
            .filter(|p| {
                p["owner"] == owner
                    && p["root"] == root
                    && p["id"] != "default-persona"
                    && !s(&p["prompt"]).trim().is_empty()
                    && p["messaging"]["enabled"] == true
                    && p["messaging"]["groups"]
                        .as_array()
                        .is_some_and(|groups| groups.iter().any(|group| identity_key(group) == key))
            })
            .map(|p| {
                (
                    s(&p["id"]).to_owned(),
                    addressed(body, s(&p["name"])) || addressed(text, s(&p["name"])),
                )
            })
            .collect();
        let named = agents.iter().any(|(_, called)| *called);
        if agents.is_empty() || (!named && !mentioned) {
            return None;
        }
        let scope = Scope {
            owner: owner.into(),
            root: root.into(),
            organization: "default".into(),
        };
        let circles = Circles::new(home.join("circles"));
        let mut choices = Vec::new();
        let question = normalized(body);
        for (organization, org) in scope.organizations().ok()? {
            let Some(circle) = org["circles"]
                .as_array()?
                .iter()
                .find(|c| c["archived"] != true && identity_key(&c["binding"]) == key)
            else {
                continue;
            };
            let state = circles
                .load(&Scope {
                    organization,
                    ..scope.clone()
                })
                .ok()?;
            let operators = &state["groups"][&key]["operators"];
            for (agent_id, called) in &agents {
                if named != *called
                    || operators.as_array().is_some_and(|ops| {
                        ops.iter()
                            .any(|op| op["personaId"] == *agent_id && op["present"] == false)
                    })
                {
                    continue;
                }
                let Some(member) = org["members"]
                    .as_array()?
                    .iter()
                    .find(|m| m["kind"] == "persona" && m["personaId"] == *agent_id)
                else {
                    continue;
                };
                let mut roles = Vec::new();
                let mut primary = false;
                for role in circle["roles"].as_array()? {
                    let name = s(&role["name"]);
                    if role["holders"].as_array()?.contains(&member["id"])
                        && (named || relevant(name, &question))
                    {
                        primary |= role["primaryHolder"] == member["id"];
                        roles.push(name);
                    }
                }
                if roles.is_empty() {
                    continue;
                }
                let context = circle_agent_context(&org, agent_id, target);
                if context.is_empty() {
                    continue;
                }
                choices.push((
                    primary,
                    CircleReply {
                        agent_id: agent_id.clone(),
                        role: roles.join("、"),
                        context: context.chars().take(4000).collect(),
                        named,
                    },
                ));
            }
        }
        // An explicit name must be unique. A shared role can use its single DRI.
        if !named && choices.iter().any(|(primary, _)| *primary) {
            choices.retain(|(primary, _)| *primary);
        }
        if choices.len() != 1 {
            return None;
        }
        choices.pop().map(|(_, reply)| reply)
    }
}
