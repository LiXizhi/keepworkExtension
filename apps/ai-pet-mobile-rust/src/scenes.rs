//! Android pet requests resolve only to an entry pinned by the app's manifest.
use serde_json::{json, Value};
use std::{ffi::{c_char, CStr, CString}, sync::OnceLock};

fn catalog() -> &'static Value {
    static CATALOG: OnceLock<Value> = OnceLock::new();
    CATALOG.get_or_init(|| serde_json::from_str(include_str!("../../aichat-rust/assets/work-catalog.json")).expect("work catalog"))
}
fn pins() -> &'static Value {
    static PINS: OnceLock<Value> = OnceLock::new();
    PINS.get_or_init(|| serde_json::from_str(include_str!("../../../scripts/pet-scene-cloud.json")).expect("scene pins"))
}
fn normalized(s: &str) -> String { s.to_lowercase().replace(['-', '_'], " ") }
fn cue_matches(task: &str, cue: &str) -> bool {
    if cue.is_empty() { return false }
    task.match_indices(cue).any(|(at, _)| {
        let word = |c: Option<char>| c.is_some_and(|v| v.is_ascii_alphanumeric());
        !(word(cue.chars().next()) && word(task[..at].chars().next_back())
          || word(cue.chars().next_back()) && word(task[at+cue.len()..].chars().next()))
    })
}
const ALIASES: &[(&str,&str)] = &[
    ("调试|修复报错|找 bug|修 bug|排查|debug|bug|crash","debugging"),
    ("代码审查|审查代码|code review|pr review|lint","review"),
    ("提交代码|合并分支|拉取代码|版本控制|git|commit|rebase|merge|branch","version-control"),
    ("单测|测试|test|pytest|vitest|jest","testing"),
    ("性能分析|压测|基准测试|benchmark|profile|flamegraph","profiling"),
    ("重构|refactor","refactoring"),
    ("写代码|编码|编程|敲键盘|写脚本|python|rust|typescript|kotlin|java","coding"),
    ("数据库|建表|查表|sql|sqlite|postgres|mysql|prisma","database-query"),
    ("接口文档|api文档|openapi|swagger","api-documentation"),
    ("原型|页面交互|界面原型|前端页面|wireframe|prototype","interface-prototype"),
    ("多语言|国际化|本地化|i18n|l10n|locale","localization"),
    ("总结|摘要|提炼|概括|summarize|summary|tldr","summarizing"),
    ("日程|排日程|会议安排|约会|schedule|calendar|agenda","scheduling"),
    ("邮件|写信|发邮件|回复邮件|email|mail","email"),
    ("文案|广告词|宣传语|copywriting","copywriting"),
    ("思维导图|脑图|mindmap|mind map","mind-mapping"),
    ("核查|事实核查|求证|fact check","fact-checking"),
    ("分镜|故事板|storyboard","storyboard"),
    ("剧本|脚本台词|scriptwriting","scriptwriting"),
    ("信息图|可视化图|infographic","infographic"),
    ("看板|任务板|kanban|sprint","kanban"),
    ("修图|抠图|图片处理|webp|retouch","retouching"),
    ("混音|音频|配乐|降噪|audio|mix","audio-mixing"),
    ("画画|画一幅|画一张|绘画|插画|画图|draw|paint","painting"),
    ("谱曲|作曲|写歌|compose","composing"),
    ("查资料|阅读|读文献|研究|检索|read|search|research","research"),
    ("木工|木作|woodwork","woodworking"),
    ("翻译|translate","translation"),
    ("写文章|写作|撰写|文档|write|readme","writing"),
    ("表格|excel|csv|xlsx","spreadsheet"),
    ("幻灯片|ppt|pptx|slides","slides"),
    ("架构|系统设计|architecture","architecture"),
    ("部署|打包|构建|发布|deploy|build|release|docker","deployment"),
    ("数学|方程|公式|math","math"),
    ("剪辑|视频|ffmpeg|video","video"),
    ("设计|配色|样式|css|design","design"),
    ("润色|校对|改写|edit|polish","editing"),
    ("计划|排期|规划|plan|roadmap","planning"),
    ("分析|统计|数据|analysis|analytics","analysis"),
];

const HOT_BASE: &[&str] = &["coding", "debugging", "research", "writing", "testing", "review"];

fn resolve(q: &Value) -> Option<Value> {
    let role = q["role"].as_str()?;
    let c = catalog();
    let specific = c["roles"].get(role)?["actions"].as_array()?;
    let actions = || specific.iter().chain(c["common"].as_array().unwrap()).chain(c["base"].as_array().unwrap());
    if q["list"] == true {
        return Some(Value::Array(actions().map(|a| json!({"id":a["id"],"label":a["label"]})).collect()));
    }
    if q["hot"] == true {
        let mut out = Vec::new();
        for id in HOT_BASE.iter().copied().chain(specific.iter().take(2).filter_map(|a| a["id"].as_str())) {
            if let Some(action) = actions().find(|a| a["id"] == id) {
                if let Some(hash) = pins().get(format!("{role}/{id}")).and_then(|v| v["sha256"].as_str()) {
                    out.push(json!({"id": id, "label": action["label"], "sha256": hash}));
                }
            }
        }
        return Some(Value::Array(out));
    }
    let id = if let Some(id) = q["action"].as_str() { id } else {
        let task = normalized(q["task"].as_str()?);
        let mut best = None;
        let mut length = 0;
        for a in actions() {
            for cue in [a["id"].as_str(), a["label"].as_str()].into_iter().flatten().chain(
                a["cues"].as_array().into_iter().flatten().filter_map(Value::as_str)
            ) {
                let cue = normalized(cue);
                if cue.chars().count() > length && cue_matches(&task,&cue) {
                    best = a["id"].as_str(); length = cue.chars().count();
                }
            }
        }
        best.or_else(|| ALIASES.iter().find(|(terms,_)|terms.split('|').any(|t|cue_matches(&task,t))).map(|(_,id)|*id))?
    };
    let action = actions().find(|a|a["id"] == id)?;
    let hash = pins().get(format!("{role}/{id}"))?["sha256"].as_str()?;
    Some(json!({"id":id,"label":action["label"],"sha256":hash}))
}

/// # Safety
/// The input must be a NUL-terminated JSON string. Free the result with kw_extension_free.
#[no_mangle]
pub unsafe extern "C" fn kw_pet_scene(request:*const c_char) -> *mut c_char {
    if request.is_null() { return std::ptr::null_mut() }
    let data = CStr::from_ptr(request).to_bytes();
    if data.len()>32768 { return std::ptr::null_mut() }
    serde_json::from_slice(data).ok().and_then(|q| resolve(&q)).and_then(|v| CString::new(v.to_string()).ok())
        .map_or(std::ptr::null_mut(),CString::into_raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_scene_is_addressable_and_pinned() {
        for role in catalog()["roles"].as_object().unwrap().keys() {
            let list = resolve(&json!({"role":role,"list":true})).unwrap();
            assert_eq!(list.as_array().unwrap().len(),100);
            for a in list.as_array().unwrap() {
                let v=resolve(&json!({"role":role,"action":a["id"]})).unwrap();
                assert_eq!(v["sha256"].as_str().unwrap().len(),64);
            }
        }
        assert_eq!(resolve(&json!({"role":"kimi","task":"请帮我为档案编号入藏"})).unwrap()["id"],"archive-accession");
        assert_eq!(resolve(&json!({"role":"gpt","task":"请帮我谱曲"})).unwrap()["id"],"composing");
        assert_eq!(resolve(&json!({"role":"gpt","task":"帮我查一下数据库 sql"})).unwrap()["id"],"database-query");
        assert_eq!(resolve(&json!({"role":"gpt","task":"git commit 提交代码"})).unwrap()["id"],"version-control");
        assert_eq!(resolve(&json!({"role":"claude","task":"整理会议摘要"})).unwrap()["id"],"summarizing");
        let hot = resolve(&json!({"role":"gpt","hot":true})).unwrap();
        assert_eq!(hot.as_array().unwrap().len(), 8);
        assert!(resolve(&json!({"role":"gpt","action":"archive-accession"})).is_none());
        assert!(resolve(&json!({"role":"gpt","task":"pinewoodworkbench"})).is_none());
    }
}
