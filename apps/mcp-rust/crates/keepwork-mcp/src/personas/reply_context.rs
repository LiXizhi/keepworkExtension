//! Ephemeral, per-binding context. Only verified sends enter this buffer.
use super::wechat_weather::{self, Forecast, Recent};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub(super) const MAX_TURNS: usize = 6;
const TTL: Duration = Duration::from_secs(600);

struct Sent {
    recipient: String,
    sender: Option<String>,
    when: Instant,
    turn: Value,
    weather: Option<Recent>,
}

#[derive(Default)]
pub(crate) struct History(VecDeque<Sent>);

impl History {
    pub(crate) fn record(
        &mut self,
        recipient: &str,
        sender: Option<String>,
        question: &str,
        answer: &str,
        forecast: Option<Forecast>,
    ) {
        self.0.retain(|s| s.when.elapsed() < TTL);
        if self.0.len() >= 192 {
            self.0.pop_front();
        }
        let same = |s: &&Sent| s.recipient == recipient && s.sender == sender;
        if self.0.iter().filter(same).count() >= MAX_TURNS {
            if let Some(index) = self.0.iter().position(|s| same(&s)) {
                self.0.remove(index);
            }
        }
        let weather = forecast.map(|f| Recent::sent(sender.clone(), answer.into(), f));
        self.0.push_back(Sent {
            recipient: recipient.into(),
            sender,
            when: Instant::now(),
            turn: turn(question, answer),
            weather,
        });
    }

    pub(crate) fn context(
        &self,
        recipient: &str,
        sender: Option<&str>,
        quote: Option<&Value>,
        nickname: Option<&str>,
    ) -> (Vec<Value>, Option<Forecast>) {
        let rows: Vec<_> = self
            .0
            .iter()
            .filter(|s| {
                s.when.elapsed() < TTL && s.recipient == recipient && s.sender.as_deref() == sender
            })
            .collect();
        // An unrelated native reference must never inherit the last topic.
        let end = if let Some(q) = quote {
            if nickname.is_none() || q["author"].as_str() != nickname {
                return (vec![], None);
            }
            let Some(i) = rows.iter().rposition(|s| s.turn["text"] == q["text"]) else {
                return (vec![], None);
            };
            i + 1
        } else {
            rows.len()
        };
        let rows = &rows[..end];
        let weather = rows
            .last()
            .and_then(|s| s.weather.as_ref()?.matches(sender, quote, nickname));
        (rows.iter().map(|s| s.turn.clone()).collect(), weather)
    }
}

fn turn(q: &str, a: &str) -> Value {
    json!({"question":q.chars().take(512).collect::<String>(),"text":a.chars().take(1024).collect::<String>()})
}

pub(super) fn preview(history: &Value, now: i64) -> (Vec<Value>, Option<Forecast>) {
    let mut rows: Vec<_> = history
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter_map(|item| {
            let at = item["at"].as_i64()?;
            if !(0..600_000).contains(&now.saturating_sub(at)) {
                return None;
            }
            Some(turn(item["question"].as_str()?, item["text"].as_str()?))
        })
        .take(MAX_TURNS)
        .collect();
    rows.reverse();
    let mut previous = None;
    for row in &rows {
        previous = wechat_weather::parse(row["question"].as_str().unwrap_or_default(), previous);
    }
    (rows, previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wechat_history_per_sender_verified_turns_only() {
        let mut h = History::default();
        for i in 0..8 {
            h.record("g", Some("a".into()), "问题", &format!("a{i}"), None);
        }
        h.record("g", Some("b".into()), "其他人", "b", None);
        h.record("other", Some("a".into()), "另一群", "c", None);
        let rows = h.context("g", Some("a"), None, None).0;
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0]["text"], "a2");
        assert_eq!(rows[5]["text"], "a7");
        let q = json!({"author":"我","text":"a4"});
        assert_eq!(h.context("g", Some("a"), Some(&q), Some("我")).0.len(), 3);
        assert!(h.context("g", Some("b"), Some(&q), Some("我")).0.is_empty());
        h.0.front_mut().unwrap().when -= TTL;
        assert_eq!(h.context("g", Some("a"), None, None).0.len(), 5);
        assert!(preview(
            &json!([{"at":0,"question":"明天东莞天气","text":"预报"}]),
            600001
        )
        .0
        .is_empty());
    }
}
