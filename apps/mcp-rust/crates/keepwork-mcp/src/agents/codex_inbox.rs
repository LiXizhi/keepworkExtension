//! Ordered single-consumer transport for the Codex stdio process.
//! Reading stdout must never wait for persistence: RPC responses use the same pipe.
use super::harness::HarnessEvent;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::{watch, Notify};

const DELTA_COUNT: usize = 1024;
const DELTA_BYTES: usize = 4 << 20;
const CONTROL_COUNT: usize = 256;
const CONTROL_BYTES: usize = 16 << 20;
const TOTAL_BYTES: usize = 64 << 20;
// Separate bounded headroom for compact lifecycle records and gap metadata.
const CRITICAL_BYTES: usize = 6 << 20;
const COMPACT_BYTES: usize = 1536;
const BATCH_COUNT: usize = 64;
const BATCH_BYTES: usize = 64 << 10;
const BATCH_DELAY: Duration = Duration::from_millis(20);
static BUFFERED: AtomicUsize = AtomicUsize::new(0);

fn claim(bytes: usize, cap: usize) -> bool {
    let mut current = BUFFERED.load(Ordering::Relaxed);
    while current + bytes <= cap {
        match BUFFERED.compare_exchange_weak(
            current,
            current + bytes,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return true,
            Err(n) => current = n,
        }
    }
    false
}

pub(super) fn is_batch_delta(method: &str) -> bool {
    matches!(
        method,
        "item/agentMessage/delta"
            | "item/plan/delta"
            | "item/commandExecution/outputDelta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta"
    )
}

#[derive(Default)]
struct Counters {
    received: u64,
    filtered: u64,
    coalesced: u64,
    peak_bytes: usize,
    lag_ms: u128,
    commits: u64,
    persist_ms: u128,
    degraded: u64,
    recoveries: u64,
    interruptions: u64,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Kind {
    Delta,
    Control,
    Gap,
    Critical,
    Exit,
}

struct Entry {
    seq: u64,
    time: Instant,
    kind: Kind,
    bytes: usize,
    count: usize,
    event: HarnessEvent,
    sealed: bool,
}

impl Entry {
    fn same_turn(&self, event: &HarnessEvent) -> bool {
        match (&self.event, event) {
            (
                HarnessEvent::Notification { params: a, .. },
                HarnessEvent::Notification { params: b, .. },
            ) => {
                a["threadId"].is_string()
                    && a["threadId"] == b["threadId"]
                    && a["sessionId"] == b["sessionId"]
                    && a["turnId"] == b["turnId"]
            }
            _ => false,
        }
    }

    fn can_append(&self, event: &HarnessEvent, bytes: usize) -> bool {
        if self.sealed
            || self.kind != Kind::Delta
            || self.count >= BATCH_COUNT
            || self.bytes + bytes > BATCH_BYTES
            || !self.same_turn(event)
        {
            return false;
        }
        let (
            HarnessEvent::Notification { method, params },
            HarnessEvent::Notification {
                method: m,
                params: p,
            },
        ) = (&self.event, event)
        else {
            return false;
        };
        if method != m
            || params["itemId"] != p["itemId"]
            || params["summaryIndex"] != p["summaryIndex"]
            || params["contentIndex"] != p["contentIndex"]
        {
            return false;
        }
        params["delta"].is_string() && p["delta"].is_string()
    }
}

struct Queue {
    entries: VecDeque<Entry>,
    seq: u64,
    closed: bool,
    delta_bytes: usize,
    delta_count: usize,
    control_bytes: usize,
    control_count: usize,
    critical_bytes: usize,
    stats: Counters,
    report: Instant,
    pressure: usize,
}

impl Drop for Queue {
    fn drop(&mut self) {
        BUFFERED.fetch_sub(
            self.delta_bytes + self.control_bytes + self.critical_bytes,
            Ordering::Relaxed,
        );
    }
}

impl Queue {
    fn emit(&mut self, reason: &str) {
        self.report = Instant::now();
        let s = &self.stats;
        eprintln!("[codex-events] reason={reason} events_received={} events_coalesced={} events_filtered={} queue_depth={} queue_peak_bytes={} event_lag_ms={} persistence_count={} persistence_latency_ms={} degraded_count={} reconciliation_count={} unexpected_interruptions={}", s.received,s.coalesced,s.filtered,self.entries.len(),s.peak_bytes,s.lag_ms,s.commits,s.persist_ms,s.degraded,s.recoveries,s.interruptions);
    }

    fn observe(&mut self) {
        let bytes = self.delta_bytes + self.control_bytes + self.critical_bytes;
        self.stats.peak_bytes = self.stats.peak_bytes.max(bytes);
        let pct = (100 * self.delta_count / DELTA_COUNT).max(100 * self.delta_bytes / DELTA_BYTES);
        let pressure = match pct {
            0..=40 => 0,
            85.. => 2,
            60..=84 => self.pressure.max(1),
            _ => self.pressure,
        };
        if self.pressure != pressure {
            self.pressure = pressure;
            self.emit(["recovered", "busy", "delayed"][pressure]);
        } else if self.report.elapsed() >= Duration::from_secs(30) {
            self.emit("summary");
        }
    }

    fn push(&mut self, kind: Kind, bytes: usize, event: HarnessEvent) {
        self.seq += 1;
        self.entries.push_back(Entry {
            seq: self.seq,
            time: Instant::now(),
            kind,
            bytes,
            count: 1,
            event,
            sealed: false,
        });
        if kind == Kind::Delta {
            self.delta_count += 1;
        }
    }

    fn add_delta(&mut self, event: HarnessEvent, bytes: usize) {
        let append = self
            .entries
            .back()
            .is_some_and(|tail| tail.can_append(&event, bytes));
        if (!append && self.pressure == 2) || !self.reserve(true, bytes) {
            if let HarnessEvent::Notification { params, .. } = &event {
                self.gap(params, false);
            }
            return;
        }
        if append {
            let tail = self.entries.back_mut().unwrap();
            if let (
                HarnessEvent::Notification { params, .. },
                HarnessEvent::Notification { params: next, .. },
            ) = (&mut tail.event, &event)
            {
                if let Value::String(text) = &mut params["delta"] {
                    text.push_str(next["delta"].as_str().unwrap());
                    self.seq += 1;
                    tail.seq = self.seq;
                    tail.count += 1;
                    tail.bytes += bytes;
                    self.stats.coalesced += 1;
                    return;
                }
            }
            unreachable!("can_append checks both string deltas");
        }
        self.push(Kind::Delta, bytes, event);
    }

    fn critical(&mut self, kind: Kind, method: &str, params: Value) -> bool {
        let cap = if kind == Kind::Gap {
            TOTAL_BYTES - CRITICAL_BYTES / 2
        } else {
            TOTAL_BYTES
        };
        if self.entries.iter().filter(|e| e.kind == kind).count() >= super::MAX_SESSIONS
            || !claim(COMPACT_BYTES, cap)
        {
            return false;
        }
        self.critical_bytes += COMPACT_BYTES;
        self.push(
            kind,
            COMPACT_BYTES,
            HarnessEvent::Notification {
                method: method.to_owned(),
                params,
            },
        );
        true
    }

    fn overflow(&mut self, method: &str, p: &Value) {
        // Never retain a second copy of full turn items under pressure.
        let limit = |v: &Value| v.as_str().filter(|s| s.len() <= 256).map(str::to_owned);
        let thread = limit(&p["threadId"]);
        let compact = match method {
            "turn/started" | "turn/completed" => {
                let turn = &p["turn"];
                let mut minimal = json!({"id":limit(&turn["id"])});
                if let Some(status) = limit(&turn["status"]) {
                    minimal["status"] = json!(status);
                }
                if let Some(error) = turn["error"]["message"].as_str() {
                    minimal["error"] =
                        json!({"message":error.chars().take(128).collect::<String>()});
                }
                json!({"threadId":thread,"turn":minimal})
            }
            "serverRequest/resolved"
                if p["requestId"].is_number() || limit(&p["requestId"]).is_some() =>
            {
                json!({"threadId":thread,"requestId":p["requestId"]})
            }
            _ => {
                self.gap(p, true);
                return;
            }
        };
        if !self.critical(Kind::Critical, method, compact) {
            self.gap(p, true);
        }
    }

    // A flood of distinct item IDs must not grow the queue. One compact
    // marker per affected thread is enough to request a full read-only repair.
    fn gap(&mut self, p: &Value, control: bool) {
        let Some(thread) = p["threadId"].as_str().filter(|v| v.len() <= 256) else {
            return;
        };
        let turn = p["turnId"]
            .as_str()
            .or_else(|| p["turn"]["id"].as_str())
            .filter(|v| v.len() <= 256);
        let item = p["itemId"]
            .as_str()
            .or_else(|| p["item"]["id"].as_str())
            .filter(|v| v.len() <= 256);
        // Never move a gap across a barrier, tool completion or turn boundary.
        for entry in self.entries.iter_mut().rev() {
            if entry.sealed || entry.kind != Kind::Gap {
                break;
            }
            if let HarnessEvent::Notification { params, .. } = &mut entry.event {
                if params["threadId"] == thread
                    && params["turnId"].as_str() == turn
                    && params["control"] == control
                {
                    if params["itemId"].as_str() == item || params["overflow"] == true {
                        return;
                    }
                    let Some(id) = item else {
                        params["overflow"] = json!(true);
                        return;
                    };
                    let others = params["otherItemIds"].as_array_mut().unwrap();
                    if others.iter().any(|i| i == id) {
                        return;
                    }
                    // Keep every distinct missing ID up to the repair limit.
                    // Charge the extra string and array slot to this same entry.
                    let bytes = id.len() + 64;
                    if others.len() + 1 >= super::reconcile::HISTORY_LIMIT
                        || !claim(bytes, TOTAL_BYTES - CRITICAL_BYTES / 2)
                    {
                        params["overflow"] = json!(true);
                    } else {
                        others.push(json!(id));
                        entry.bytes += bytes;
                        self.critical_bytes += bytes;
                    }
                    return;
                }
            }
        }
        let gap = json!({"threadId":thread,"turnId":turn,"itemId":item,"otherItemIds":[],"control":control});
        if self.critical(Kind::Gap, "keepwork/progressGap", gap) {
            self.stats.degraded += 1;
            if self.stats.degraded == 1 {
                self.emit("gap");
            }
        }
    }

    fn reserve(&mut self, delta: bool, bytes: usize) -> bool {
        if delta {
            if self.delta_count >= DELTA_COUNT || self.delta_bytes + bytes > DELTA_BYTES {
                return false;
            }
        } else if self.control_count >= CONTROL_COUNT || self.control_bytes + bytes > CONTROL_BYTES
        {
            return false;
        }
        let cap = TOTAL_BYTES - CRITICAL_BYTES - if delta { CONTROL_BYTES } else { 0 };
        if !claim(bytes, cap) {
            return false;
        }
        if delta {
            self.delta_bytes += bytes;
        } else {
            self.control_bytes += bytes;
            self.control_count += 1;
        }
        true
    }

    fn pop(&mut self) -> Entry {
        let entry = self.entries.pop_front().unwrap();
        match entry.kind {
            Kind::Delta => {
                self.delta_bytes -= entry.bytes;
                self.delta_count -= 1;
            }
            Kind::Control => {
                self.control_bytes -= entry.bytes;
                self.control_count -= 1;
            }
            Kind::Gap | Kind::Critical => self.critical_bytes -= entry.bytes,
            Kind::Exit => (),
        }
        BUFFERED.fetch_sub(entry.bytes, Ordering::Relaxed);
        self.stats.lag_ms = entry.time.elapsed().as_millis();
        entry
    }
}

pub(super) struct CodexEventInbox {
    queue: Mutex<Queue>,
    ready: Notify,
    applied: watch::Sender<u64>,
}

impl CodexEventInbox {
    pub fn new() -> Self {
        Self {
            queue: Mutex::new(Queue {
                entries: VecDeque::new(),
                seq: 0,
                closed: false,
                delta_bytes: 0,
                delta_count: 0,
                control_bytes: 0,
                control_count: 0,
                critical_bytes: 0,
                stats: Counters::default(),
                report: Instant::now(),
                pressure: 0,
            }),
            ready: Notify::new(),
            applied: watch::channel(0).0,
        }
    }

    /// Returns false only for requests the caller must explicitly reject.
    pub fn send(&self, event: HarnessEvent, bytes: usize) -> bool {
        let mut q = self.queue.lock().unwrap();
        if q.closed {
            return false;
        }
        q.stats.received += 1;
        let mut accepted = true;
        match &event {
            HarnessEvent::Exit { message } => {
                q.closed = true;
                if !message.starts_with("Native CLI closed") {
                    q.stats.interruptions += 1;
                }
                q.push(Kind::Exit, 0, event);
                q.emit("exit");
            }
            HarnessEvent::Request { .. } => {
                if q.reserve(false, bytes) {
                    q.push(Kind::Control, bytes, event);
                } else {
                    accepted = false;
                }
            }
            HarnessEvent::Notification { method, params } => {
                let delta = is_batch_delta(method);
                if !delta
                    && !matches!(
                        method.as_str(),
                        "turn/started"
                            | "turn/completed"
                            | "item/started"
                            | "item/completed"
                            | "error"
                            | "serverRequest/resolved"
                            | "item/reasoning/summaryPartAdded"
                    )
                {
                    q.stats.filtered += 1;
                    return true;
                }
                if delta {
                    q.add_delta(event, bytes);
                } else if q.reserve(false, bytes) {
                    q.push(Kind::Control, bytes, event);
                } else {
                    q.overflow(method, params);
                }
            }
            HarnessEvent::Barrier { .. } => {
                unreachable!("Codex uses an acknowledged sequence watermark")
            }
        }
        q.observe();
        drop(q);
        self.ready.notify_one();
        accepted
    }

    pub fn seal(&self) -> u64 {
        let mut q = self.queue.lock().unwrap();
        if let Some(last) = q.entries.back_mut() {
            last.sealed = true;
        }
        self.ready.notify_one();
        q.seq
    }
    pub fn acknowledge(&self, seq: u64) {
        self.applied.send_if_modified(|n| {
            if *n < seq {
                *n = seq;
                true
            } else {
                false
            }
        });
    }
    pub async fn wait(&self, seq: u64) -> Result<(), String> {
        let mut applied = self.applied.subscribe();
        let result =
            tokio::time::timeout(Duration::from_secs(5), applied.wait_for(|n| *n >= seq)).await;
        match result {
            Ok(Ok(_)) => Ok(()),
            _ => Err(
                "Native CLI event reconciliation timed out; inspect session state before retrying"
                    .into(),
            ),
        }
    }
    pub fn commit(&self, duration: Duration) {
        let mut q = self.queue.lock().unwrap();
        q.stats.commits += 1;
        q.stats.persist_ms = duration.as_millis();
    }
    pub fn recovery(&self) {
        self.queue.lock().unwrap().stats.recoveries += 1;
    }
    pub async fn recv(&self, batch: bool) -> Option<(u64, Vec<HarnessEvent>)> {
        loop {
            let ready = self.ready.notified();
            let delay = {
                let mut q = self.queue.lock().unwrap();
                if let Some(first) = q.entries.front() {
                    let mut n = 1;
                    let mut count = first.count;
                    let mut size = first.bytes;
                    // A queued approval or lifecycle event should not wait for one
                    // fsync per 64 raw fragments. Drain already coalesced entries
                    // together, still within the byte cap and every ordering fence.
                    let control_waiting = q.control_count > 0 || q.critical_bytes > 0 || q.closed;
                    let mut sealed = first.sealed || !batch || first.kind != Kind::Delta;
                    if !sealed {
                        for e in q.entries.iter().skip(1) {
                            if e.kind != Kind::Delta
                                || !first.same_turn(&e.event)
                                || n >= BATCH_COUNT
                                || (!control_waiting && count + e.count > BATCH_COUNT)
                                || size + e.bytes > BATCH_BYTES
                            {
                                sealed = true;
                                break;
                            }
                            n += 1;
                            count += e.count;
                            size += e.bytes;
                            if e.sealed {
                                sealed = true;
                                break;
                            }
                        }
                    }
                    let elapsed = first.time.elapsed();
                    if sealed
                        || count >= BATCH_COUNT
                        || size >= BATCH_BYTES
                        || elapsed >= BATCH_DELAY
                    {
                        let mut seq = 0;
                        let mut events = Vec::with_capacity(n);
                        for _ in 0..n {
                            let e = q.pop();
                            seq = e.seq;
                            events.push(e.event);
                        }
                        q.observe();
                        return Some((seq, events));
                    }
                    Some(BATCH_DELAY - elapsed)
                } else if q.closed {
                    return None;
                } else {
                    None
                }
            };
            if let Some(wait) = delay {
                let _ = tokio::time::timeout(wait, ready).await;
            } else {
                ready.await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(method: &str, params: Value) -> HarnessEvent {
        HarnessEvent::Notification {
            method: method.to_owned(),
            params,
        }
    }

    fn fragment(thread: &str, turn: &str, item: &str, index: usize) -> HarnessEvent {
        notification(
            "item/reasoning/summaryTextDelta",
            json!({
                "threadId":thread, "turnId":turn, "itemId":item, "summaryIndex":index,"delta":"测🙂"
            }),
        )
    }

    #[tokio::test]
    async fn batch_matches_turn_and_only_merges_adjacent_identical_parts() {
        let inbox = CodexEventInbox::new();
        for event in [
            fragment("t", "u", "a", 0),
            fragment("t", "u", "a", 0),
            fragment("t", "u", "a", 1),
            fragment("t", "u", "b", 1),
            fragment("t", "next", "b", 1),
            fragment("other", "next", "b", 1),
        ] {
            inbox.send(event, 120);
        }
        inbox.seal();
        let (n, first) = inbox.recv(true).await.unwrap();
        assert_eq!(n, 4);
        assert_eq!(first.len(), 3);
        let HarnessEvent::Notification { params, .. } = &first[0] else {
            panic!("delta expected")
        };
        assert_eq!(params["delta"], "测🙂测🙂");
        assert_eq!(inbox.recv(true).await.unwrap().0, 5);
        assert_eq!(inbox.recv(true).await.unwrap().0, 6);
    }

    #[tokio::test]
    async fn queued_approval_drains_coalesced_entries_within_byte_and_watermark_limits() {
        let inbox = CodexEventInbox::new();
        for _ in 0..128 {
            inbox.send(fragment("t", "u", "a", 0), 256);
        }
        let boundary = inbox.seal();
        for _ in 0..320 {
            inbox.send(fragment("t", "u", "a", 0), 256);
        }
        let request = HarnessEvent::Request {
            id: json!(42),
            method: "item/permissions/requestApproval".into(),
            params: json!({"threadId":"t"}),
        };
        assert!(inbox.send(request, 256));
        let (first, entries) = inbox.recv(true).await.unwrap();
        assert_eq!(first, boundary);
        assert_eq!(entries.len(), 2);
        assert_eq!(inbox.recv(true).await.unwrap().0, boundary + 256);
        assert_eq!(inbox.recv(true).await.unwrap().0, boundary + 320);
        let (last, events) = inbox.recv(true).await.unwrap();
        assert_eq!(last, boundary + 321);
        assert!(matches!(events.as_slice(), [HarnessEvent::Request { .. }]));
    }

    #[tokio::test]
    async fn completed_precedes_exit_and_pressure_does_not_evict_approval() {
        let inbox = CodexEventInbox::new();
        for idx in 0..10_000 {
            inbox.send(fragment("t", "u", "a", idx % 2), 120);
        }
        let request = HarnessEvent::Request {
            id: json!(41),
            method: "item/permissions/requestApproval".into(),
            params: json!({"threadId":"t"}),
        };
        assert!(inbox.send(request, 200));
        inbox.send(
            notification(
                "turn/completed",
                json!({"threadId":"t","turn":{"id":"u","status":"completed"}}),
            ),
            200,
        );
        inbox.send(
            HarnessEvent::Exit {
                message: "test".into(),
            },
            0,
        );
        let mut control = vec![];
        while let Some((seq, batch)) = inbox.recv(true).await {
            assert!(batch.len() <= BATCH_COUNT);
            for event in batch {
                match event {
                    HarnessEvent::Request { id, .. } => {
                        assert_eq!(id, 41);
                        control.push("approval".to_string());
                    }
                    HarnessEvent::Notification { method, .. } if !is_batch_delta(&method) => {
                        control.push(method)
                    }
                    HarnessEvent::Exit { .. } => control.push("exit".to_string()),
                    _ => (),
                }
            }
            inbox.acknowledge(seq);
        }
        assert_eq!(
            control,
            ["keepwork/progressGap", "approval", "turn/completed", "exit"]
        );
        let q = inbox.queue.lock().unwrap();
        assert_eq!(q.delta_bytes + q.control_bytes, 0);
        assert_eq!(q.pressure, 0);
        assert!(q.stats.peak_bytes < DELTA_COUNT * 120);
    }

    #[tokio::test]
    async fn saturated_control_retains_terminal_and_rejects_new_request() {
        let inbox = CodexEventInbox::new();
        for _ in 0..CONTROL_COUNT {
            inbox.send(notification("item/started", json!({"threadId":"t"})), 100);
        }
        let request = HarnessEvent::Request {
            id: json!(2),
            method: "item/permissions/requestApproval".into(),
            params: json!({"threadId":"t"}),
        };
        assert!(!inbox.send(request, 200));
        inbox.send(notification("turn/completed",json!({"threadId":"t","turn":{"id":"u","status":"failed","error":{"message":"test"}}})),200);
        for _ in 0..CONTROL_COUNT {
            inbox.recv(true).await.unwrap();
        }
        let last = inbox.recv(true).await.unwrap().1;
        assert!(
            matches!(&last[0], HarnessEvent::Notification{method,params} if method=="turn/completed" && params["turn"]["status"]=="failed")
        );
    }

    #[tokio::test]
    async fn merged_gaps_preserve_ids_and_kinds_but_bound_metadata() {
        let inbox = CodexEventInbox::new();
        for item in ["a", "b", "a", "b"] {
            inbox.send(fragment("t", "u", item, 0), DELTA_BYTES + 1);
        }
        inbox.send(
            notification(
                "item/started",
                json!({"threadId":"t","turnId":"u","item":{"id":"a"}}),
            ),
            CONTROL_BYTES + 1,
        );
        let (_, batch) = inbox.recv(true).await.unwrap();
        assert!(matches!(&batch[0],HarnessEvent::Notification{params,..}
            if params["itemId"]=="a" && params["otherItemIds"]==json!(["b"]) && params["control"]==false));
        let (_, batch) = inbox.recv(true).await.unwrap();
        assert!(matches!(&batch[0],HarnessEvent::Notification{params,..}
            if params["itemId"]=="a" && params["control"]==true));
        for i in 0..300 {
            inbox.send(fragment("t", "u", &i.to_string(), 0), DELTA_BYTES + 1);
        }
        let (_, batch) = inbox.recv(true).await.unwrap();
        assert!(matches!(&batch[0],HarnessEvent::Notification{params,..}
            if params["overflow"]==true && params["otherItemIds"].as_array().unwrap().len()==255));
        assert_eq!(inbox.queue.lock().unwrap().critical_bytes, 0);
    }

    #[tokio::test]
    async fn sealed_watermark_does_not_absorb_newer_events() {
        let inbox = CodexEventInbox::new();
        inbox.send(
            notification("thread/tokenUsage/updated", json!({"threadId":"t"})),
            50,
        );
        inbox.send(fragment("t", "u", "item", 0), 100);
        let seq = inbox.seal();
        inbox.send(fragment("t", "u", "item", 0), 100);
        let later = inbox.seal();
        assert_eq!(seq, 1);
        assert_eq!(later, 2);
        let (seen, _) = inbox.recv(true).await.unwrap();
        assert_eq!(seen, seq);
        inbox.acknowledge(seen);
        inbox.wait(seq).await.unwrap();
        assert_eq!(inbox.recv(true).await.unwrap().0, later);
    }
}
