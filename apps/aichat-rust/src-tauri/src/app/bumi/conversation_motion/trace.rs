//! Local development only. Motion events and written axes, no captions, IDs or audio.
use super::*;
use super::super::TransportKind;
use std::sync::{mpsc, OnceLock};

enum Entry {
    State(&'static str),
    Move(TransportKind, i8, i8, i8),
}

static TRACE: OnceLock<mpsc::SyncSender<(std::time::Instant, Entry)>> = OnceLock::new();

fn send(entry: Entry) {
    if let Some(tx) = TRACE.get() {
        let _ = tx.try_send((std::time::Instant::now(), entry));
    }
}

pub(super) fn record(event: &'static str) {
    send(Entry::State(event));
}

pub(in crate::app::bumi) fn written(transport: TransportKind, command: &Command) {
    if let Command::Move { vx, vyaw, vy } = *command {
        send(Entry::Move(transport, vx, vyaw, vy));
    }
}

pub(in crate::app) fn start_trace(app: &AppHandle) {
    use std::io::Write;
    let file = path(app).with_file_name("bumi-motion-debug.log");
    let started = std::time::Instant::now();
    let (tx, rx) = mpsc::sync_channel(64);
    if TRACE.set(tx).is_err() { return; }
    // Never touch the disk on a motion, WebView or audio thread.
    let _ = std::thread::Builder::new().name("bumi-motion-trace".into()).spawn(move || {
        let Ok(mut out) = std::fs::File::create(&file) else { return };
        for (index, (at, event)) in rx.iter().enumerate() {
            if index > 0 && index % 1024 == 0 {
                let Ok(new) = std::fs::File::create(&file) else { break };
                out = new;
            }
            let ms = at.duration_since(started).as_millis();
            let result = match event {
                Entry::State(label) => writeln!(out, "{ms} {label}"),
                Entry::Move(transport, vx, yaw, vy) => {
                    let link = match transport { TransportKind::Ble => "ble", TransportKind::Wifi => "wifi" };
                    writeln!(out, "{ms} {link} vx={vx} yaw={yaw} vy={vy}")
                }
            };
            if result.is_err() { break; }
        }
    });
    record("desktop-started");
}
