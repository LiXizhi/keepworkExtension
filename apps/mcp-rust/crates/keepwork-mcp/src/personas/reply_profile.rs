//! Read the same role + named skill envelope that AIChat saves. A skill is
//! an instruction, never a new execution privilege.
use super::identity::SKILLS;
use super::*;

#[derive(Default)]
pub(super) struct Profile {
    pub(super) rules: Vec<String>,
    pub(super) facts: Vec<String>,
    pub(super) warnings: Vec<&'static str>,
    pub(super) offline: bool,
    pub(super) default_city: Option<String>,
}

pub(super) fn contains_any(line: &str, words: &[&str]) -> bool {
    words.iter().any(|s| line.contains(s))
}

pub(super) fn sensitive(line: &str) -> bool {
    let lower = line.to_lowercase();
    contains_any(
        &lower,
        &[
            "身份证号",
            "银行卡号",
            "验证码",
            "账号密码",
            "家庭住址",
            "私人电话",
            "手机号码",
            "私人联系方式",
            "密钥",
            "access_token",
            "api_key",
            "api key",
            "password",
            "bearer ",
            "private key",
        ],
    ) || line
        .split(|c: char| !c.is_ascii_digit())
        .any(|d| d.len() >= 7)
        || lower.contains('@')
}

fn fact(line: &str) -> Option<&str> {
    let (label, v) = line.split_once(['：', ':'])?;
    matches!(
        label.trim().to_ascii_lowercase().as_str(),
        "公开信息"
            | "可以对外说"
            | "公开资料"
            | "可公开"
            | "可公开信息"
            | "public"
            | "public information"
    )
    .then(|| v.trim())
    .filter(|s| !s.is_empty())
}

fn directive(line: &str) -> bool {
    let lower = line.to_lowercase();
    contains_any(
        &lower,
        &[
            "你是",
            "你叫",
            "身份",
            "职责",
            "语气",
            "风格",
            "简洁",
            "简短",
            "礼貌",
            "热情",
            "正式",
            "口吻",
            "回答",
            "回复",
            "请",
            "先问",
            "询问",
            "遇到",
            "当",
            "如果",
            "优先",
            "禁止",
            "不要",
            "不得",
            "不可",
            "不能",
            "必须",
            "只用",
            "使用",
            "查询",
            "需要",
            "追问",
            "联系主人",
            "默认城市",
            "默认地点",
            "提醒",
            "建议",
            "推荐",
            "收集",
            "确认",
            "安抚",
            "引导",
            "处理",
            "称呼",
            "翻译",
            "扮演",
            "按照",
            "遵守",
            "习惯",
            "每次",
            "提供",
            "避免",
            "保持",
            "尽量",
            "多用",
            "少用",
            "叫我",
            "扮作",
            "自称",
            "耐心",
            "幽默",
            "英文",
            "中文",
            "敬语",
            "表情",
            "结尾",
            "开头",
            "顾问",
            "客服",
            "助教",
            "助理",
            "角色",
            "一律",
            "咨询",
            "先用",
            "为主",
            "擅长",
            "负责",
            "you are",
            "always",
            "never",
            "when ",
            "if ",
            "tone",
            "reply",
            "answer",
            "ask ",
            "respond",
            "default city",
            "do not",
            "use ",
            "please ",
        ],
    )
}

impl Profile {
    pub(super) fn parse(prompt: &str) -> Self {
        let mut p = Self::default();
        let (role, skills) = if let Some((role, raw)) = prompt.rsplit_once(SKILLS) {
            match serde_json::from_str::<Vec<Value>>(raw) {
                Ok(skills)
                    if skills.len() <= 24
                        && skills
                            .iter()
                            .all(|s| s["name"].is_string() && s["instructions"].is_string()) =>
                {
                    (role, skills)
                }
                _ => {
                    p.warnings.push("画像包含未识别的技能格式");
                    (role, vec![])
                }
            }
        } else {
            (prompt, vec![])
        };
        p.read(role, None);
        for skill in &skills {
            p.read(
                skill["instructions"].as_str().unwrap(),
                skill["name"].as_str(),
            );
        }
        p.warnings.sort_unstable();
        p.warnings.dedup();
        p
    }
    // Existing channel and brain instructions can narrow behavior but are not
    // an additional source of public facts or persona aliases.
    pub(super) fn add_guidance(&mut self, body: &str) {
        let facts = self.facts.len();
        self.read(body, None);
        self.facts.truncate(facts);
        self.warnings.sort_unstable();
        self.warnings.dedup();
    }
    fn read(&mut self, body: &str, name: Option<&str>) {
        for line in body
            .lines()
            .map(|s| s.trim().trim_start_matches(['-', '*', '•', ' ']))
            .filter(|s| !s.is_empty())
        {
            if let Some(value) = fact(line) {
                if !sensitive(value) && !super::http::owner_decision(value) {
                    self.facts.push(value.to_owned());
                } else {
                    self.warnings.push("画像中的操作要求不能扩大只读权限");
                }
                continue;
            }
            for part in line
                .split_inclusive(['。', '！', '；', ';'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let lower = part.to_lowercase();
                if contains_any(
                    &lower,
                    &[
                        "run_terminal",
                        "grep_files",
                        "读取文件",
                        "执行命令",
                        "修改文件",
                        "发送文件",
                        "主动发送",
                        "执行脚本",
                        "shell command",
                    ],
                ) {
                    self.warnings.push("画像中的操作要求不能扩大只读权限");
                    continue;
                }
                if contains_any(
                    &lower,
                    &[
                        "禁止联网",
                        "不要联网",
                        "不允许联网",
                        "不得联网",
                        "不能联网",
                        "不联网",
                        "只查知识库",
                        "仅使用知识库",
                        "do not search the web",
                        "never go online",
                        "offline only",
                    ],
                ) {
                    self.offline = true;
                }
                if let Some((key, v)) = part.split_once(['：', ':']) {
                    if matches!(
                        key.trim().to_lowercase().as_str(),
                        "默认城市" | "默认地点" | "default city"
                    ) {
                        let city = v.trim().trim_end_matches(['。', '；', ';', '.']);
                        if (2..=6).contains(&city.chars().count())
                            && city.chars().all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
                        {
                            self.default_city = Some(city.into());
                        }
                    }
                }
                // Do not reclassify an unlabeled business fact as a public source.
                let constraint = [
                    "禁止",
                    "不得",
                    "不要",
                    "不能",
                    "不允许",
                    "切勿",
                    "Never ",
                    "Do not ",
                ]
                .iter()
                .any(|s| part.starts_with(*s));
                if sensitive(part)
                    && !(constraint
                        && !part.chars().any(|c| c.is_ascii_digit())
                        && !part.contains(['@', ':', '：']))
                    || !directive(part) && name.is_none()
                    || (contains_any(
                        part,
                        &[
                            "营业时间",
                            "售价",
                            "定价",
                            "办公地址",
                            "库存为",
                            "价格为",
                            "联系方式是",
                            "电话是",
                            "折扣是",
                        ],
                    ) && part.chars().any(|c| c.is_ascii_digit()))
                {
                    self.warnings.push("未标明可公开的资料不会作为业务事实");
                    continue;
                }
                let text = match name {
                    Some(n) if !sensitive(n) => format!("【{n}】{part}"),
                    _ => part.to_string(),
                };
                if !self.rules.contains(&text) {
                    self.rules.push(text);
                }
            }
        }
    }
    // Rank across the entire role, including the end of a long skill. Keep
    // global constraints irrespective of topic. The model reports applied IDs.
    pub(super) fn select(&self, question: &str) -> Vec<String> {
        let chars: Vec<_> = question.chars().take(160).collect();
        let words: HashSet<String> = chars.windows(2).map(|pair| pair.iter().collect()).collect();
        let mut conditions = vec![];
        let mut global = vec![];
        for rule in &self.rules {
            let conditional = contains_any(
                rule,
                &[
                    "如果", "遇到", "当", "问到", "咨询", "询问", "时，", "when ", "When ", "If ",
                    "if ",
                ],
            );
            if !conditional
                || contains_any(
                    rule,
                    &[
                        "禁止",
                        "永远",
                        "不得",
                        "不能",
                        "不要",
                        "必须",
                        "不允许",
                        "never",
                        "always",
                    ],
                )
            {
                global.push(rule.clone());
                continue;
            }
            let score = words
                .iter()
                .filter(|word| rule.contains(word.as_str()))
                .count();
            conditions.push((score, rule));
        }
        conditions.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        global.extend(
            conditions
                .into_iter()
                .enumerate()
                .filter(|(i, (score, _))| *i < 24 || *score > 0)
                .map(|(_, (_, r))| r.clone()),
        );
        global
    }
}
