//! Exercise the actual JSON-RPC pipe, consumer, durable registry and snapshot.
//! No daemon, login, model, network or production workspace is used.
use super::*;
use std::time::Instant;

const PEER: &str = r#"
const send = m => process.stdout.write(JSON.stringify(m)+'\n');
let calls=0, approvalError=null;
require('node:readline').createInterface({input:process.stdin}).on('line', line=>{
 const {id,method,params:p,error}=JSON.parse(line);
 if(method==='initialize') return send({id,result:{userAgent:'fixture'}});
 if(method==='ping') return send({id,result:{calls,approvalError}});
 if(id==='late-approval') { approvalError=error?.code; return; }
 if(method==='turn/start') {
   send({id:'late-approval',method:'item/commandExecution/requestApproval',
     params:{threadId:'alpha',turnId:'turn-a',command:'echo old',requiresUserDecision:true}});
   send({method:'turn/completed',params:{threadId:'alpha',turn:{id:'turn-a',status:'completed'}}});
   const turn={id:'next-turn'};
   send({method:'turn/started',params:{threadId:'alpha',turn}});
   return send({id,result:{turn}});
 }
 if(method!=='burst') return;
 calls++;
 const emit=(m,x={})=>send({method:m,params:{threadId:'alpha',turnId:'turn-a',...x}});
 for(let i=0;i<p.count;i++){
   emit('item/agentMessage/delta',{itemId:'reply',delta:'🙂字'});
   if(i===17) emit('thread/tokenUsage/updated',{});
 }
 if(p.sibling) {
   send({method:'item/agentMessage/delta',params:{threadId:'beta',turnId:'turn-b',itemId:'reply',delta:'other'}});
   send({method:'turn/completed',params:{threadId:'beta',turn:{id:'turn-b',status:'completed'}}});
 }
 if(p.finish) {
   emit('item/completed',{item:{type:'agentMessage',id:'reply',text:''}});
   emit('turn/completed',{turn:{id:'turn-a',status:'completed'}});
 }
 send({id,result:{calls}});
});
"#;

struct Run {
    manager: Arc<AgentManager>,
    child: Arc<Harness>,
    _file: harness::FixtureFile,
    root: PathBuf,
    owner: String,
}
impl Drop for Run {
    fn drop(&mut self) {
        self.child.close();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Run {
    async fn new() -> Self {
        let root = std::env::temp_dir().join(format!("keepwork-progress-{}", id()));
        std::fs::create_dir_all(&root).unwrap();
        let owner = "a".repeat(64);
        let registry = root.join("sessions.json");
        let records:Vec<_>=[("alpha","turn-a"),("beta","turn-b")].into_iter().map(|(sid,turn)|json!({
            "id":sid, "owner":owner,"threadId":sid, "turnId":turn,"backend":"codex","roots":[root],
            "conversationId":sid,"status":"completed","cursor":0,"items":[],"pending":[],"submissions":{}
        })).collect();
        std::fs::write(&registry, serde_json::to_vec(&records).unwrap()).unwrap();
        let manager = AgentManager::open(registry, 0);
        let (child, _file) = harness::fixture(PEER, Protocol::Codex).await;
        for session in manager.sessions.lock().unwrap().values_mut() {
            session.data["status"] = json!("running");
            session.harness = Some(child.clone());
        }
        manager.consume_events(&child);
        Self {
            manager,
            child,
            _file,
            root,
            owner,
        }
    }
    async fn burst(&self, count: usize, finish: bool, sibling: bool) {
        let (response, drain) = self
            .child
            .call_and_flush(
                "burst",
                json!({"count":count,"finish":finish,"sibling":sibling}),
                Duration::from_secs(10),
            )
            .await;
        assert!(response.unwrap()["calls"].is_number());
        drain.unwrap();
    }
    fn check(&self) {
        assert!(self.child.alive());
        let loaded = AgentManager::open(self.manager.file.clone(), 0);
        for sid in ["alpha", "beta"] {
            let actual = self.manager.view(sid, &self.owner).unwrap();
            assert_eq!(actual["status"], "completed");
            assert_eq!(actual, loaded.view(sid, &self.owner).unwrap());
        }
    }
}

#[tokio::test]
async fn burst_commits_bounded_batches_preserving_reconnect_and_sibling() {
    let run = Run::new().await;
    run.burst(4096, true, true).await;
    run.check();
    let writes = run.manager.persist_calls.load(Ordering::Relaxed);
    println!("codex progress: chunks=4096 total_registry_writes={writes}");
    assert!(
        writes < 410,
        "expected at least 90% fewer writes, got {writes}"
    );
    assert_eq!(
        run.manager.view("alpha", &run.owner).unwrap()["items"][0]["text"],
        "🙂字".repeat(4096)
    );
    assert_eq!(
        run.manager.view("beta", &run.owner).unwrap()["items"][0]["text"],
        "other"
    );
    assert_eq!(
        run.child
            .call("ping", json!({}), Duration::from_secs(2))
            .await
            .unwrap()["calls"],
        1
    );
    run.child.shutdown().await;
}

#[tokio::test]
async fn stale_late_output_and_start_cannot_replace_terminal_snapshot() {
    let run = Run::new().await;
    run.burst(129, true, true).await;
    let before = run.manager.view("alpha", &run.owner).unwrap();
    for (method, params) in [
        (
            "turn/started",
            json!({"threadId":"alpha","turn":{"id":"turn-a"}}),
        ),
        (
            "item/agentMessage/delta",
            json!({"threadId":"alpha","turnId":"stale","itemId":"reply","delta":"bad"}),
        ),
        (
            "turn/completed",
            json!({"threadId":"alpha","turn":{"id":"stale","status":"failed"}}),
        ),
    ] {
        assert!(run
            .manager
            .commit_notifications(
                &run.child,
                vec![HarnessEvent::Notification {
                    method: method.into(),
                    params
                }]
            )
            .is_none());
    }
    assert_eq!(before, run.manager.view("alpha", &run.owner).unwrap());
    run.child.shutdown().await;
}

#[tokio::test]
async fn old_approval_and_completion_cannot_claim_a_new_start_on_the_same_harness() {
    let run = Run::new().await;
    run.manager
        .edit("alpha", |s| {
            s.data["lastRequestId"] = json!("first");
            s.data["submissions"]["first"] = json!({"state":"accepted","turnId":"turn-a"});
            Ok(())
        })
        .unwrap();
    run.burst(1, true, true).await;
    run.check();

    let starting = run
        .manager
        .edit("alpha", |s| {
            reconcile::clear_progress(&mut s.data);
            s.data["roots"] = json!(checked_roots(&s.data)?);
            s.data["status"] = json!("starting");
            s.data["turnId"] = json!("local-placeholder");
            s.data["submissions"]["next"] = json!({"state":"starting"});
            s.data["lastRequestId"] = json!("next");
            Ok(())
        })
        .unwrap();
    // The fixture delivers both old events before the new start and RPC receipt.
    run.manager
        .dispatch_native_turn("alpha", "next", &run.child, json!({"threadId":"alpha"}))
        .await
        .unwrap();
    let current = run.manager.view("alpha", &run.owner).unwrap();
    assert_eq!(current["status"], "running");
    assert_eq!(current["turnId"], "next-turn");
    assert_eq!(current["pending"], json!([]));
    assert_eq!(
        current["lastSubmission"],
        json!({"requestId":"next","state":"accepted","turnId":"next-turn"})
    );
    assert_eq!(current["cursor"], starting["cursor"].as_u64().unwrap() + 2);
    let peer = run
        .child
        .call("ping", json!({}), Duration::from_secs(2))
        .await
        .unwrap();
    assert_eq!(peer["approvalError"], -32602);
    run.child.shutdown().await;
}

#[tokio::test]
#[ignore = "ten-minute real-pipe and persistence soak"]
async fn codex_progress_soak() {
    let run = Run::new().await;
    let start = Instant::now();
    let mut samples = vec![];
    while start.elapsed() < Duration::from_secs(600) {
        let tick = Instant::now();
        run.burst(64, false, false).await;
        samples.push(tick.elapsed().as_millis());
        assert!(run.child.alive());
        if samples.len() % 300 == 0 {
            println!(
                "seconds={} batches={}",
                start.elapsed().as_secs(),
                samples.len()
            );
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    run.burst(64, true, true).await;
    run.check();
    samples.sort_unstable();
    println!(
        "elapsed={} batches={} writes={} p50_ms={} p95_ms={} peak_ms={}",
        start.elapsed().as_secs(),
        samples.len(),
        run.manager.persist_calls.load(Ordering::Relaxed),
        samples[samples.len() / 2],
        samples[samples.len() * 95 / 100],
        samples.last().unwrap()
    );
    run.child.shutdown().await;
}

#[tokio::test]
async fn slow_registry_does_not_block_rpc_or_discard_queued_terminal_events() {
    for delay in [50, 200] {
        let run = Run::new().await;
        let manager = run.manager.clone();
        let (held, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel();
        // Emulate a slow synchronous commit at the same lock used by write_registry.
        let stalled = tokio::task::spawn_blocking(move || {
            let _lock = manager.sessions.lock().unwrap();
            held.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            std::thread::sleep(Duration::from_millis(delay));
        });
        ready.await.unwrap();
        let accepted = run
            .child
            .call(
                "burst",
                json!({"count":10000,"finish":true,"sibling":true}),
                Duration::from_secs(8),
            )
            .await
            .unwrap();
        assert_eq!(accepted["calls"], 1);
        release.send(()).unwrap();
        stalled.await.unwrap();
        // The RPC has already succeeded. A five-second snapshot deadline may
        // expire under heavy disk contention. Pending events must still drain
        // without resubmission, even if an earlier waiter has gone away.
        tokio::time::timeout(Duration::from_secs(30), async {
            while let Err(err) = run.child.flush_events().await {
                assert!(err.contains("reconciliation timed out"), "{err}");
                assert!(run.child.alive());
            }
        })
        .await
        .expect("the original burst did not drain");
        let peer = run
            .child
            .call("ping", json!({}), Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!(peer["calls"], 1);
        run.check();
        assert_eq!(
            run.manager.view("alpha", &run.owner).unwrap()["items"][0]["text"],
            "🙂字".repeat(10000)
        );
        run.child.shutdown().await;
    }
}
