//! Native BLE transport. Retrieving already connected peripherals is required:
//! paired HID remotes often stop advertising while the OS owns their keyboard.
use super::atvv::{Action, Caps, Ptt, AUDIO, CHUNK_SAMPLES, CONTROL, GET_CAPS, SERVICE, TX};
use super::buttons::directions::bumi_robot_is_connected;
use super::gestures::{Edge, Press, RecordGesture, Release};
use super::{
    asr, cancelled, RecordingFeedback, RecordingFocus, RecordingPhase, RecordingTarget,
    RemoteVoice, VoiceConfig, VoiceDevice, VoiceTarget,
};
#[cfg(not(target_os = "windows"))]
use btleplug::api::WriteType;
use btleplug::api::{
    Central, CentralEvent, CentralState, Characteristic, Manager as _, Peripheral as _,
    RetrievePeripheralsOptions, ScanFilter, Service, ValueNotification,
};
use btleplug::platform::{Adapter, Manager, Peripheral, PeripheralId};
use futures_util::{future::pending, Stream, StreamExt};
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::time::{sleep, timeout};
#[cfg_attr(target_os = "windows", allow(unused_imports))]
use uuid::Uuid;

#[path = "ble_startup.rs"]
mod startup;
use startup::{NotificationInbox, TimedNotification};
#[path = "ble_gatt.rs"]
mod gatt;
#[path = "ble_wake.rs"]
mod wake;

pub(super) const BLUETOOTH_OFF: &str = "没有已开启的 BLE 蓝牙适配器，请开启系统蓝牙后重试。";
pub(super) const NO_ADAPTER: &str = "没有可用的 BLE 蓝牙适配器，请开启蓝牙后重试。";
/// A paired remote that drops every link before its first exchange completes usually
/// holds a stale pairing; re-pairing it is the only remedy. After a few such links the
/// guidance names it, after a few more the pairing is removed so pairing mode can
/// establish a fresh one — the same thing the user would otherwise do in Settings.
const STALE_PAIRING: &str = "遥控器每次连接后立刻断开，无法建立语音通道。请靠近电脑；若仍如此，将自动清除失效的配对并重新配对。";
const STALE_PAIRING_CLEARED: &str = "已清除失效的遥控器配对信息。现在同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式，正在自动重新配对。";
const STALE_PAIRING_HINT: u32 = 4;
const STALE_PAIRING_REPAIR: u32 = 6;

#[derive(Debug, PartialEq, Eq)]
enum StalePairing {
    No,
    Hint,
    Repair,
}
fn stale_pairing(short_links: u32, repair_done: bool) -> StalePairing {
    if short_links >= STALE_PAIRING_REPAIR && !repair_done {
        StalePairing::Repair
    } else if short_links >= STALE_PAIRING_HINT {
        StalePairing::Hint
    } else {
        StalePairing::No
    }
}

/// Removes a pairing that no longer sustains a link. Only Windows pairs from here.
async fn unpair_stale(id: &PeripheralId) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        super::paired::unpair(wake::address(id)).await
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = id;
        Err(String::new())
    }
}

#[derive(Clone, Debug)]
struct Failure {
    message: String,
    retry: bool,
    devices: Option<Vec<VoiceDevice>>,
    incomplete_atvv: bool,
}
impl Failure {
    fn temporary(message: &str) -> Self {
        Self {
            message: message.into(),
            retry: true,
            devices: None,
            incomplete_atvv: false,
        }
    }
    fn permanent(message: &str) -> Self {
        Self {
            message: message.into(),
            retry: false,
            devices: None,
            incomplete_atvv: false,
        }
    }
}
fn bluetooth_error(error: btleplug::Error) -> Failure {
    match error {
        btleplug::Error::PermissionDenied => {
            Failure::permanent("系统拒绝了蓝牙访问，请在系统设置允许 Keepwork 使用蓝牙后重试。")
        }
        btleplug::Error::NoAdapterAvailable => Failure::temporary(NO_ADAPTER),
        other => {
            let message = other.to_string().to_lowercase();
            if [
                "denied",
                "unauthorized",
                "not authorized",
                "0x80070005",
                "0x80070522",
            ]
            .iter()
            .any(|s| message.contains(s))
            {
                Failure::permanent("蓝牙访问被系统拒绝，请检查 Keepwork 蓝牙权限后重试。")
            } else {
                Failure::temporary("遥控器连接中断或蓝牙操作失败，请检查配对并按键唤醒遥控器。")
            }
        }
    }
}
async fn operation<T>(
    cancel: &watch::Receiver<bool>,
    future: impl Future<Output = btleplug::Result<T>>,
    seconds: u64,
) -> Result<T, Failure> {
    let mut stop = cancel.clone();
    tokio::select! {
        biased;
        _=cancelled(&mut stop)=> Err(Failure::permanent("已停止。")),
        result=timeout(Duration::from_secs(seconds),future)=> match result {
            Ok(result)=>result.map_err(bluetooth_error),
            Err(_)=>Err(Failure::temporary("蓝牙操作超时，请检查设备配对、权限和连接状态。")),
        }
    }
}
fn requested_id(device: &str) -> Result<PeripheralId, Failure> {
    #[cfg(target_os = "macos")]
    {
        Uuid::parse_str(device)
            .map(Into::into)
            .map_err(|_| Failure::permanent("macOS 蓝牙设备 ID 必须是系统 CoreBluetooth UUID。"))
    }
    #[cfg(target_os = "windows")]
    {
        device
            .parse::<btleplug::api::BDAddr>()
            .map(Into::into)
            .map_err(|_| {
                Failure::permanent("Windows 蓝牙设备 ID 必须是 XX:XX:XX:XX:XX:XX 格式的地址。")
            })
    }
}
fn remote_name(name: &str) -> bool {
    super::paired::known_remote_name(name)
}
fn unique(mut peripherals: Vec<Peripheral>) -> Vec<Peripheral> {
    let mut seen = std::collections::HashSet::new();
    peripherals.retain(|p| seen.insert(p.id()));
    peripherals
}
async fn describe(
    peripherals: Vec<Peripheral>,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<VoiceDevice>, Failure> {
    let mut devices = Vec::new();
    for peripheral in unique(peripherals).into_iter().take(256) {
        let name = operation(cancel, peripheral.properties(), 3)
            .await?
            .and_then(|properties| properties.local_name)
            .unwrap_or_else(|| "小米遥控器".into());
        devices.push(VoiceDevice {
            id: peripheral.id().to_string(),
            name: name.chars().take(120).collect(),
            connected: operation(cancel, peripheral.is_connected(), 3).await?,
        });
    }
    devices.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok(devices)
}
async fn choose(
    peripherals: Vec<Peripheral>,
    cancel: &watch::Receiver<bool>,
) -> Result<Option<Peripheral>, Failure> {
    let mut peripherals = unique(peripherals);
    if peripherals.len() > 1 {
        return Err(Failure {
            message: "发现多个遥控器，请选择要使用的设备。".into(),
            retry: false,
            devices: Some(describe(peripherals, cancel).await?),
            incomplete_atvv: false,
        });
    }
    Ok(peripherals.pop())
}

async fn known_peripherals(
    adapter: &Adapter,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<Peripheral>, Failure> {
    #[allow(unused_mut)]
    let mut remotes = operation(
        cancel,
        adapter.retrieve_peripherals(RetrievePeripheralsOptions {
            identifiers: None,
            services: Some(vec![SERVICE]),
        }),
        10,
    )
    .await?;
    // Windows retrieval never carries advertised names, so a keyboard-service lookup
    // cannot be recognised as a remote there and only delays discovery.
    #[cfg(not(target_os = "windows"))]
    let keyboards = operation(
        cancel,
        adapter.retrieve_peripherals(RetrievePeripheralsOptions {
            identifiers: None,
            services: Some(vec![Uuid::from_u128(0x0000181200001000800000805f9b34fb)]),
        }),
        10,
    )
    .await?;
    #[cfg(not(target_os = "windows"))]
    for peripheral in keyboards {
        if let Some(properties) = operation(cancel, peripheral.properties(), 5).await? {
            if properties.local_name.as_deref().is_some_and(remote_name) {
                remotes.push(peripheral);
            }
        }
    }
    Ok(unique(remotes))
}

/// An awake remote advertises within a few hundred milliseconds. The scan ends shortly
/// after the first match so a second remote is still reported, without holding every
/// connection for the full window.
const SCAN_LIMIT: Duration = Duration::from_secs(8);
const SCAN_SETTLE: Duration = Duration::from_secs(2);
const SCAN_POLL: Duration = Duration::from_millis(250);

fn scan_settled(first_match: Option<Instant>, now: Instant) -> bool {
    first_match.is_some_and(|first| now.saturating_duration_since(first) >= SCAN_SETTLE)
}

async fn matching_peripherals(
    adapter: &Adapter,
    requested: Option<&PeripheralId>,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<Peripheral>, Failure> {
    let mut candidates = vec![];
    for peripheral in operation(cancel, adapter.peripherals(), 5).await? {
        if let Some(id) = requested {
            if &peripheral.id() == id {
                candidates.push(peripheral);
            }
        } else if let Some(properties) = operation(cancel, peripheral.properties(), 5).await? {
            if properties.services.contains(&SERVICE)
                || properties.local_name.as_deref().is_some_and(remote_name)
            {
                candidates.push(peripheral);
            }
        }
    }
    Ok(candidates)
}

async fn scan(
    adapter: &Adapter,
    requested: Option<&PeripheralId>,
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<Peripheral>, Failure> {
    let scanning = async {
        operation(cancel, adapter.start_scan(ScanFilter::default()), 10).await?;
        let deadline = Instant::now() + SCAN_LIMIT;
        let mut first_match = None;
        let candidates = loop {
            let found = matching_peripherals(adapter, requested, cancel).await?;
            if !found.is_empty() {
                first_match.get_or_insert_with(Instant::now);
                if scan_settled(first_match, Instant::now()) { break found; }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { break matching_peripherals(adapter, requested, cancel).await?; }
            let mut stop = cancel.clone();
            tokio::select! { biased; _=cancelled(&mut stop)=>return Err(Failure::permanent("已停止。")), _=sleep(remaining.min(SCAN_POLL))=>{} }
        };
        Ok(candidates)
    }.await;
    let _ = timeout(Duration::from_secs(2), adapter.stop_scan()).await;
    scanning
}

#[cfg(target_os = "macos")]
pub(super) async fn known_devices() -> Result<Vec<VoiceDevice>, String> {
    let (_sender, cancel) = watch::channel(false);
    let result = async {
        let adapter = powered_adapter(&cancel).await?;
        describe(known_peripherals(&adapter, &cancel).await?, &cancel).await
    }
    .await;
    result.map_err(|error: Failure| error.message)
}

pub(super) async fn scan_devices(
    cancel: &watch::Receiver<bool>,
) -> Result<Vec<VoiceDevice>, String> {
    let result = async {
        let adapter = powered_adapter(cancel).await?;
        let mut peripherals = known_peripherals(&adapter, cancel).await?;
        peripherals.extend(scan(&adapter, None, cancel).await?);
        describe(peripherals, cancel).await
    }
    .await;
    result.map_err(|error: Failure| error.message)
}
async fn discover(
    adapter: &Adapter,
    requested: Option<&PeripheralId>,
    cancel: &watch::Receiver<bool>,
) -> Result<Peripheral, Failure> {
    if let Some(id) = requested {
        #[cfg(target_os = "windows")]
        {
            return operation(cancel, adapter.add_peripheral(id), 10).await;
        }
        #[cfg(target_os = "macos")]
        {
            let known = operation(
                cancel,
                adapter.retrieve_peripherals(RetrievePeripheralsOptions {
                    identifiers: Some(vec![id.clone()]),
                    services: None,
                }),
                10,
            )
            .await?;
            let known = known.into_iter().filter(|p| &p.id() == id).collect();
            if let Some(peripheral) = choose(known, cancel).await? {
                return Ok(peripheral);
            }
        }
    } else {
        if let Some(peripheral) = choose(known_peripherals(adapter, cancel).await?, cancel).await? {
            return Ok(peripheral);
        }
    }
    choose(scan(adapter, requested, cancel).await?, cancel)
        .await?
        .ok_or_else(|| {
            Failure::temporary(
                "未找到小米遥控器，请先在系统蓝牙设置配对并按键唤醒；也可填写设备 ID。",
            )
        })
}

#[cfg(target_os = "macos")]
async fn adapters() -> Result<Vec<Adapter>, Failure> {
    use futures_util::future::{BoxFuture, Shared};
    use futures_util::FutureExt;
    type Pending = Shared<BoxFuture<'static, Result<Vec<Adapter>, Failure>>>;
    static ADAPTERS: tokio::sync::Mutex<Option<Pending>> = tokio::sync::Mutex::const_new(None);

    // btleplug allocates a long-lived CoreBluetooth thread on each enumeration. Keep
    // the single macOS central across PTT stop/wake. If enumeration is interrupted,
    // resume the same retained future instead of constructing another manager thread.
    let mut slot = ADAPTERS.lock().await;
    let pending = slot.get_or_insert_with(|| {
        async {
            let manager = Manager::new().await.map_err(bluetooth_error)?;
            manager.adapters().await.map_err(bluetooth_error)
        }
        .boxed()
        .shared()
    });
    let result = pending.clone().await;
    if result.is_err() {
        *slot = None;
    }
    result
}

/// Creating the shared central triggers the OS dialog only after the caller
/// has admitted a remote, an undecided grant, and a foreground startup intent.
#[cfg(target_os = "macos")]
pub(super) async fn prepare_bluetooth() {
    let _ = timeout(Duration::from_secs(8), adapters()).await;
}

#[cfg(target_os = "macos")]
fn saved_remote_matches(
    requested: &PeripheralId,
    actual: &PeripheralId,
    name: Option<&str>,
    services: &[Uuid],
) -> bool {
    requested == actual
        && (services.contains(&SERVICE) || name.is_some_and(super::paired::known_remote_name))
}

/// Read-only recovery of an explicit target, including a sleeping peripheral.
/// Retrieval proves the system knows this UUID, not that it is currently paired.
#[cfg(target_os = "macos")]
pub(super) async fn saved_remote(device: &str) -> Result<super::paired::Probe, String> {
    use super::paired::Probe;
    let result: Result<Probe, Failure> = async {
        let requested = requested_id(device)?;
        let (_sender, cancel) = watch::channel(false);
        let adapter = powered_adapter(&cancel).await?;
        let known = operation(
            &cancel,
            adapter.retrieve_peripherals(RetrievePeripheralsOptions {
                identifiers: Some(vec![requested.clone()]),
                services: None,
            }),
            5,
        )
        .await?;
        for peripheral in known {
            if peripheral.id() != requested {
                continue;
            }
            if let Some(properties) = operation(&cancel, peripheral.properties(), 2).await? {
                if saved_remote_matches(
                    &requested,
                    &peripheral.id(),
                    properties.local_name.as_deref(),
                    &properties.services,
                ) {
                    return Ok(Probe::Available(peripheral.id().to_string()));
                }
            }
        }
        Ok(Probe::Retry(
            "系统尚未找到保存的指定遥控器，请检查设备 ID 并按键唤醒；不会改连其他设备。".into(),
        ))
    }
    .await;
    match result {
        Ok(probe) => Ok(probe),
        Err(error) if error.retry => Ok(Probe::Retry(error.message)),
        Err(error) => Err(error.message),
    }
}

#[cfg(windows)]
async fn adapters() -> Result<Vec<Adapter>, Failure> {
    let manager = Manager::new().await.map_err(bluetooth_error)?;
    manager.adapters().await.map_err(bluetooth_error)
}

fn radio_unavailable(absent: bool, denied: bool) -> Failure {
    if denied {
        Failure::permanent("蓝牙访问未获允许。请到系统设置 → 隐私与安全性 → 蓝牙中允许系统显示的应用，再点启动语音输入。")
    } else {
        Failure::temporary(if absent { NO_ADAPTER } else { BLUETOOTH_OFF })
    }
}

async fn powered_adapter(cancel: &watch::Receiver<bool>) -> Result<Adapter, Failure> {
    let mut stop = cancel.clone();
    let available = tokio::select! {
        biased;
        _ = cancelled(&mut stop) => return Err(Failure::permanent("已停止。")),
        result = timeout(Duration::from_secs(15), adapters()) =>
            result.map_err(|_| Failure::temporary("读取蓝牙适配器超时，将重新连接。"))??,
    };
    let absent = available.is_empty();
    let mut last_error = None;
    for adapter in available {
        match operation(cancel, adapter.adapter_state(), 5).await {
            Ok(CentralState::PoweredOn) => return Ok(adapter),
            Ok(_) => {}
            Err(error) if !error.retry => return Err(error),
            Err(error) => last_error = Some(error),
        }
    }
    #[cfg(target_os = "macos")]
    let denied = {
        extern "C" {
            fn keepwork_voice_bluetooth_denied() -> bool;
        }
        unsafe { keepwork_voice_bluetooth_denied() }
    };
    #[cfg(not(target_os = "macos"))]
    let denied = false;
    if denied {
        return Err(radio_unavailable(absent, true));
    }
    Err(last_error.unwrap_or_else(|| radio_unavailable(absent, false)))
}

async fn with_idle_buttons<T>(
    service: &RemoteVoice,
    generation: u64,
    work: impl Future<Output = T>,
) -> T {
    tokio::pin!(work);
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut key_changes = super::buttons::activity_changes();
    loop {
        tokio::select! {
            biased;
            output = &mut work => return output,
            _ = key_changes.changed() => service.dispatch_idle_buttons(generation),
            _ = tick.tick() => service.dispatch_idle_buttons(generation),
        }
    }
}

/// A failed attempt to a sleeping remote costs about two seconds, so the backoff stays
/// short; on Windows the OS link watch below ends it as soon as a key wakes the remote.
const RECONNECT_DELAY_CAP: u64 = 4;
fn next_delay(delay: u64) -> u64 {
    (delay * 2).min(RECONNECT_DELAY_CAP)
}

/// Live-test hook: the next connection behaves as if its first discovery missed ATVV,
/// so the Windows GATT cache refresh runs against the real remote.
#[cfg(test)]
pub(super) static SIMULATE_MISSING_ATVV: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Wall-clock cost of one connection attempt, published with the GATT diagnostic.
#[derive(Default)]
pub(super) struct ConnectTimings {
    pub discover: Duration,
    pub connect: Duration,
    pub services: Duration,
    pub refresh: Option<Duration>,
    pub paired: Option<Duration>,
    pub negotiate: Duration,
}
impl ConnectTimings {
    fn line(&self) -> String {
        let ms = |value: Duration| value.as_millis();
        let refresh = self.refresh.map_or(String::new(), |value| {
            format!("，刷新服务缓存 {} 毫秒", ms(value))
        });
        let paired = self.paired.map_or(String::new(), |value| {
            format!("，配对检查 {} 毫秒", ms(value))
        });
        format!(
            "连接耗时：查找 {} 毫秒，蓝牙连接 {} 毫秒，服务发现 {} 毫秒{refresh}{paired}，能力协商 {} 毫秒",
            ms(self.discover), ms(self.connect), ms(self.services), ms(self.negotiate)
        )
    }
}

pub(super) async fn run(
    service: &RemoteVoice,
    generation: u64,
    config: VoiceConfig,
    cancel: watch::Receiver<bool>,
    toolbar_attempt: bool,
) -> Result<(), String> {
    let requested = if config.device.is_empty() {
        None
    } else {
        Some(requested_id(&config.device).map_err(|error| error.message)?)
    };
    let mut delay = 2;
    let mut initial_retries = toolbar_attempt.then_some(1);
    // Partial discovery can be a transient OS cache failure. Retry once, keeping
    // the exact identity even if another remote becomes available meanwhile.
    let mut retry_target = None;
    let mut timings = ConnectTimings::default();
    let mut unpair_attempted = false;
    let mut wake = wake::ConnectionWatch::new(requested.as_ref().map(wake::address)).await;
    while service.current(generation) {
        service.update(generation, "scanning", "", None);
        let attempt = async {
            let adapter = with_idle_buttons(service, generation, powered_adapter(&cancel)).await?;
            let discovered = Instant::now();
            let peripheral = with_idle_buttons(
                service,
                generation,
                discover(
                    &adapter,
                    requested.as_ref().or(retry_target.as_ref()),
                    &cancel,
                ),
            )
            .await?;
            timings.discover = discovered.elapsed();
            if wake.is_none() {
                wake = wake::ConnectionWatch::new(Some(wake::address(&peripheral.id()))).await;
            }
            service.update(
                generation,
                "connecting",
                "",
                Some(peripheral.id().to_string()),
            );
            #[cfg(target_os = "windows")]
            {
                let paired = Instant::now();
                ensure_windows_paired(service, generation, &peripheral, &cancel).await?;
                timings.paired = Some(paired.elapsed());
            }
            let mut result = connection(
                service,
                generation,
                &adapter,
                &peripheral,
                &cancel,
                &mut initial_retries,
                &mut timings,
                &mut unpair_attempted,
            )
            .await;
            if let Err(error) = &mut result {
                recover_missing_atvv(error, peripheral.id(), &mut retry_target);
                eprintln!("[remote-voice] {} | {}", error.message, timings.line());
            }
            service.dialogue.exit("disconnected");
            service.disarm(generation);
            // No audio request survives this attempt. Release this client's
            // GATT subscriptions, never OS pairing or another app's connection.
            // The custom Windows session releases its own subscriptions before
            // closing. btleplug releases its independently owned device below.
            #[cfg(not(target_os = "windows"))]
            for ch in peripheral
                .characteristics()
                .iter()
                .filter(|c| c.service_uuid == SERVICE && [AUDIO, CONTROL].contains(&c.uuid))
            {
                let _ = timeout(Duration::from_secs(1), peripheral.unsubscribe(ch)).await;
            }
            let _ = timeout(Duration::from_secs(2), peripheral.disconnect()).await;
            result
        }
        .await;
        service.disarm(generation);
        if !service.current(generation) || *cancel.borrow() {
            break;
        }
        match attempt {
            Ok(()) => break,
            Err(error) if error.devices.is_some() => {
                service.offer_devices(generation, error.devices.unwrap());
                return Ok(());
            }
            Err(error) if !error.retry => return Err(error.message),
            Err(error) => {
                if let Some(retries) = &mut initial_retries {
                    if *retries == 0 {
                        return Err(error.message);
                    }
                    *retries -= 1;
                }
                service.update(generation, "reconnecting", &error.message, None);
            }
        }
        // Wait out the backoff, unless the OS connects the remote first.
        let mut stop = cancel.clone();
        let backoff = with_idle_buttons(service, generation, sleep(Duration::from_secs(delay)));
        tokio::pin!(backoff);
        let mut stopped = false;
        loop {
            tokio::select! {
                biased;
                _ = cancelled(&mut stop) => { stopped = true; break; }
                _ = wake::wait_connected(&mut wake) => break,
                _ = &mut backoff => break,
            }
        }
        if stopped {
            break;
        }
        delay = next_delay(delay);
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
pub(super) enum RecognitionError {
    Cloud(String),
    Focus(String),
    Partial(String, String),
}
type Preview = Box<dyn FnMut(&str) + Send>;
type SpeechRequest = Pin<Box<dyn Future<Output = Result<String, String>> + Send>>;
type RecognitionWork = Pin<Box<dyn Future<Output = Result<String, RecognitionError>> + Send>>;
type PcmStream = tokio::sync::mpsc::Receiver<Vec<i16>>;
const MAX_PENDING_CHUNKS: usize = 16_000 * 60 / CHUNK_SAMPLES;

struct Recognition {
    work: RecognitionWork,
    bumi: Option<super::BumiDelivery>,
    audio: Option<tokio::sync::mpsc::Sender<Vec<i16>>>,
    feedback: Option<std::sync::Arc<RecordingFeedback>>,
    stream_started: bool,
    received_audio: bool,
    released: bool,
    interrupted: Option<String>,
    result: Option<Result<String, RecognitionError>>,
}

impl Recognition {
    fn start(
        service: &RemoteVoice,
        bumi: Option<super::BumiDelivery>,
        editor_target: impl FnOnce() -> RecordingTarget,
        cancel: watch::Receiver<bool>,
        speech: std::sync::Arc<asr::SpeechConnection>,
    ) -> Self {
        let target = if bumi.is_some() {
            Ok(None)
        } else {
            editor_target()
        };
        let window = target
            .as_ref()
            .ok()
            .and_then(|target| service.recording_window(target.as_ref()));
        let mut job = Self::with_window(target, window, move |pcm, preview| {
            Box::pin(async move { speech.transcribe(pcm, cancel, preview).await })
        });
        job.bumi = bumi;
        job
    }
    fn with_transcriber(
        target: RecordingTarget,
        transcribe: impl FnOnce(PcmStream, Preview) -> SpeechRequest + Send + 'static,
    ) -> Self {
        Self::with_window(target, None, transcribe)
    }
    fn with_window(
        target: RecordingTarget,
        window: Option<super::RecordingWindow>,
        transcribe: impl FnOnce(PcmStream, Preview) -> SpeechRequest + Send + 'static,
    ) -> Self {
        let (focus, feedback) = match target {
            Ok(Some(mut feedback)) => (
                Ok(feedback.focus.take()),
                Some(std::sync::Arc::new(feedback)),
            ),
            Ok(None) => (Ok(None), None),
            Err(message) => (Err(message), None),
        };
        let (audio, stream) = tokio::sync::mpsc::channel(MAX_PENDING_CHUNKS);
        let preview = feedback.clone();
        let work = async move {
            let preview: Preview = Box::new(move |text| {
                if let Some(owner) = &preview {
                    (owner.notify)(RecordingPhase::Preview(text.to_owned()));
                }
            });
            recognize_for_focus(focus, stream, window, move |pcm| transcribe(pcm, preview)).await
        };
        Self {
            work: Box::pin(work),
            bumi: None,
            audio: Some(audio),
            feedback,
            stream_started: false,
            received_audio: false,
            released: false,
            interrupted: None,
            result: None,
        }
    }
    fn live_status(&self, phase: &'static str) -> (&'static str, &str) {
        match self.result.as_ref() {
            Some(Err(RecognitionError::Focus(message))) => ("input-blocked", message),
            Some(Err(RecognitionError::Cloud(message))) => ("cloud-error", message),
            _ => (phase, ""),
        }
    }

    fn set_result(&mut self, result: Result<String, RecognitionError>) {
        if matches!(
            result,
            Err(RecognitionError::Focus(_) | RecognitionError::Cloud(_))
        ) {
            if let Some(owner) = self.feedback.take() {
                (owner.notify)(RecordingPhase::Preview(String::new()));
                // Dropping the feedback also ends the pet indicator for this press.
            }
        }
        self.result = Some(result);
    }

    // Report recording only after actual decoded PCM arrives. A stream-start
    // notification by itself is possible even when a waking mic sends no audio.
    fn enqueue(&mut self, pcm: Vec<i16>) -> bool {
        if pcm.is_empty() || self.result.is_some() {
            return false;
        }
        let first = !self.received_audio;
        if first {
            self.received_audio = true;
            if let Some(owner) = &self.feedback {
                (owner.notify)(RecordingPhase::Recording);
            }
        }
        if let Some(audio) = &self.audio {
            if let Err(tokio::sync::mpsc::error::TrySendError::Full(_)) = audio.try_send(pcm) {
                self.interrupted = Some("语音处理积压超过限制。".into());
                self.audio.take();
            }
        }
        first
    }
    fn release(&mut self) {
        if let Some(owner) = &self.feedback {
            (owner.notify)(RecordingPhase::Transcribing);
        }
        self.released = true;
        self.audio.take();
    }
    fn finish(&mut self) -> Result<String, RecognitionError> {
        let text = self
            .result
            .take()
            .expect("only released completed work is delivered")?;
        match self.interrupted.take() {
            Some(reason) => Err(RecognitionError::Partial(text, reason)),
            None => Ok(text),
        }
    }
}
fn input_target_lost() -> RecognitionError {
    RecognitionError::Focus("输入窗口已切换，本次语音已取消，请重新按住语音键。".into())
}
async fn recognize_for_focus(
    focus: RecordingFocus,
    mut audio: PcmStream,
    mut window: Option<super::RecordingWindow>,
    transcribe: impl FnOnce(PcmStream) -> SpeechRequest,
) -> Result<String, RecognitionError> {
    if window.as_ref().is_some_and(|window| !window.current()) {
        return Err(input_target_lost());
    }
    let Some(ready) = focus.map_err(RecognitionError::Focus)? else {
        return transcribe(audio).await.map_err(RecognitionError::Cloud);
    };
    // Start the handshake on key-down in parallel with pet focus. Keep all PCM local
    // until the owner confirms focus. Both futures are owned by this physical press.
    let (gate, gated_audio) = tokio::sync::mpsc::channel(1);
    let forward = async move {
        tokio::select! {
            biased;
            _ = super::recording_window_changed(&mut window) => return Err(input_target_lost()),
            ready = timeout(Duration::from_secs(3), ready) => {
                if !matches!(ready, Ok(Ok(true))) {
                    return Err(RecognitionError::Focus("语音输入框未获得焦点。请打开输入框，再重新按住语音键。".into()));
                }
            }
        }
        while window.as_ref().is_none_or(|window| window.current()) {
            let chunk = tokio::select! {
                biased;
                _ = super::recording_window_changed(&mut window) => return Err(input_target_lost()),
                chunk = audio.recv() => chunk,
            };
            let Some(chunk) = chunk else {
                break;
            };
            if gate.send(chunk).await.is_err() {
                break;
            }
        }
        if window.as_ref().is_some_and(|window| !window.current()) {
            Err(input_target_lost())
        } else {
            Ok(())
        }
    };
    let recognize = async move {
        transcribe(gated_audio)
            .await
            .map_err(RecognitionError::Cloud)
    };
    let ((), text) = tokio::try_join!(forward, recognize)?;
    Ok(text)
}

pub(super) async fn confirm_composer(
    focus: RecordingFocus,
    mut window: Option<super::RecordingWindow>,
) -> Result<(), RecognitionError> {
    if window.as_ref().is_some_and(|window| !window.current()) {
        return Err(input_target_lost());
    }
    if let Some(ack) = focus.map_err(RecognitionError::Focus)? {
        tokio::select! {
            biased;
            _ = super::recording_window_changed(&mut window) => return Err(input_target_lost()),
            result = timeout(Duration::from_secs(1), ack) => {
                if !matches!(result, Ok(Ok(true))) {
                    return Err(RecognitionError::Focus("AIChat 当前没有可用的输入框，请打开聊天输入框后重试。".into()));
                }
            }
        }
    }
    if window.as_ref().is_some_and(|window| !window.current()) {
        Err(input_target_lost())
    } else {
        Ok(())
    }
}

fn deliver_bumi_result(
    deliver: &super::BumiDelivery,
    result: Result<String, RecognitionError>,
) -> (&'static str, String) {
    let (status, message) = match result {
        Ok(text) if text.trim().is_empty() => return ("ready", String::new()),
        Ok(text) if text.encode_utf16().take(121).count() > 120 || text.contains('\0') => {
            ("input-blocked", "请重新说一句简短的 Bumi 指令。".to_owned())
        }
        Ok(text) => {
            return match deliver(Ok(text.trim())) {
                Ok(()) => ("ready", String::new()),
                Err(error) => ("input-blocked", error),
            }
        }
        Err(RecognitionError::Partial(_, _) | RecognitionError::Cloud(_)) => (
            "cloud-error",
            "未能完整识别 Bumi 指令，请重新按住语音键说一次。".into(),
        ),
        Err(RecognitionError::Focus(error)) => ("input-blocked", error),
    };
    let _ = deliver(Err(&message));
    (status, message)
}

#[cfg(target_os = "macos")]
async fn only_connected_bumi_voice_source(adapter: &Adapter, source: &PeripheralId) -> bool {
    // HID reports hardware identity, CoreBluetooth reports UUIDs. There is
    // no public MAC-to-UUID mapping. The connected RC003 exposes ATVV, so
    // only accept a unique system-wide ATVV result matching the actual press.
    let options = RetrievePeripheralsOptions {
        identifiers: None,
        services: Some(vec![SERVICE]),
    };
    let Ok(Ok(connected)) = timeout(
        Duration::from_secs(2),
        adapter.retrieve_peripherals(options),
    )
    .await
    else {
        return false;
    };
    same_voice_source_only(source, connected.iter().map(|device| device.id()))
}

#[cfg(any(target_os = "macos", test))]
fn same_voice_source_only<T: PartialEq>(
    source: &T,
    connected: impl IntoIterator<Item = T>,
) -> bool {
    let mut found = false;
    for candidate in connected {
        if candidate != *source {
            return false;
        }
        found = true;
    }
    found
}
fn cancel_utterance(ptt: &mut Ptt, recognition: &mut Option<Recognition>) {
    // Drop the owned socket lease and upload future before clearing the current input.
    *recognition = None;
    ptt.cancel_current();
}
fn handle_record_control(
    data: &[u8],
    now: Instant,
    dialogue: &std::sync::Arc<super::dialogue::Dialogue>,
    target: &VoiceTarget,
    gesture: &mut RecordGesture,
    ptt: &mut Ptt,
    recognition: &mut Option<Recognition>,
) -> Result<Vec<Action>, String> {
    match target {
        VoiceTarget::Desktop => {}
        VoiceTarget::Blocked => {
            *gesture = RecordGesture::default();
            return ptt.discard_buffered_control(data);
        }
        VoiceTarget::Bumi(_) => {
            // Two short robot commands must never become a desktop double-tap.
            *gesture = RecordGesture::default();
            return ptt.control(data);
        }
    }
    // Firmware can report a press twice (request + stream start),
    // or release before the first audio frame arrives.
    match gesture.control(data, now, dialogue.active()) {
        Edge::Down(press) => match press {
            Press::DialogueRecord => {
                *recognition = None;
                dialogue.record("record");
                return Ok(ptt.discard_press(data));
            }
            Press::Second => {
                cancel_utterance(ptt, recognition);
                // Still capture this hold in case it is not a tap.
            }
            Press::Dictate => dialogue.interrupt(),
            Press::Duplicate => {}
        },
        Edge::Up(Release::Enter) => {
            cancel_utterance(ptt, recognition);
            dialogue.enter();
        }
        _ => {}
    }
    ptt.control(data)
}

/// Windows ATVV channel operations live in a WinRT session on the system GATT cache.
#[cfg(target_os = "windows")]
#[path = "ble_session.rs"]
mod session;

/// Runs a `Failure`-returning Bluetooth operation with the shared stop and timeout policy.
async fn within<T>(
    cancel: &watch::Receiver<bool>,
    seconds: u64,
    work: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    let mut stop = cancel.clone();
    tokio::select! {
        biased;
        _=cancelled(&mut stop)=>Err(Failure::permanent("已停止。")),
        result=timeout(Duration::from_secs(seconds),work)=>result.unwrap_or_else(|_|Err(Failure::temporary("蓝牙操作超时，请检查设备配对、权限和连接状态。"))),
    }
}

/// The ATVV channel operations used by the session loop. On Windows the channel is
/// owned by a WinRT session that reads the system GATT cache and survives link loss;
/// elsewhere btleplug owns a connection that is rebuilt after every disconnect.
enum Transport<'a> {
    #[cfg(not(target_os = "windows"))]
    Ble(&'a Peripheral),
    #[cfg(target_os = "windows")]
    Windows(&'a mut session::Session),
}
impl Transport<'_> {
    /// Windows keeps the session while the remote drops its link between key presses.
    fn keeps_session_across_link_loss(&self) -> bool {
        match self {
            #[cfg(not(target_os = "windows"))]
            Self::Ble(_) => false,
            #[cfg(target_os = "windows")]
            Self::Windows(_) => true,
        }
    }
    async fn subscribe(
        &self,
        characteristic: &Characteristic,
        cancel: &watch::Receiver<bool>,
    ) -> Result<(), Failure> {
        match self {
            #[cfg(not(target_os = "windows"))]
            Self::Ble(peripheral) => {
                operation(cancel, peripheral.subscribe(characteristic), 5).await
            }
            #[cfg(target_os = "windows")]
            Self::Windows(session) => {
                within(cancel, 5, session.subscribe(characteristic.uuid)).await
            }
        }
    }
    async fn disconnect(&mut self) {
        match self {
            #[cfg(not(target_os = "windows"))]
            Self::Ble(peripheral) => {
                let _ = timeout(Duration::from_secs(2), peripheral.disconnect()).await;
            }
            #[cfg(target_os = "windows")]
            Self::Windows(session) => {
                let _ = timeout(Duration::from_secs(3), session.disconnect()).await;
                session.close();
            }
        }
    }
    async fn is_connected(
        &self,
        #[cfg_attr(target_os = "windows", allow(unused))] cancel: &watch::Receiver<bool>,
    ) -> Result<bool, Failure> {
        match self {
            #[cfg(not(target_os = "windows"))]
            Self::Ble(peripheral) => operation(cancel, peripheral.is_connected(), 3).await,
            #[cfg(target_os = "windows")]
            Self::Windows(session) => Ok(session.link_connected()),
        }
    }
    async fn notifications(
        &self,
        #[cfg_attr(target_os = "windows", allow(unused))] cancel: &watch::Receiver<bool>,
    ) -> Result<Pin<Box<dyn Stream<Item = ValueNotification> + Send>>, Failure> {
        match self {
            #[cfg(not(target_os = "windows"))]
            Self::Ble(peripheral) => operation(cancel, peripheral.notifications(), 5).await,
            #[cfg(target_os = "windows")]
            Self::Windows(session) => Ok(session.notifications()),
        }
    }
    /// Waits until the OS connects the remote. Only the Windows session knows about
    /// links it does not own; elsewhere this returns at once.
    async fn wait_for_link(&self, cancel: watch::Receiver<bool>) -> Result<(), Failure> {
        match self {
            #[cfg(not(target_os = "windows"))]
            Self::Ble(_) => Ok(()),
            #[cfg(target_os = "windows")]
            Self::Windows(session) => {
                let mut stop = cancel;
                tokio::select! {
                    biased;
                    _=cancelled(&mut stop)=>Err(Failure::permanent("已停止。")),
                    _=session.wait_connected()=>Ok(()),
                }
            }
        }
    }
}

async fn write(
    transport: &Transport<'_>,
    tx: &Characteristic,
    data: &[u8],
    cancel: &watch::Receiver<bool>,
) -> Result<(), Failure> {
    match transport {
        #[cfg(not(target_os = "windows"))]
        Transport::Ble(peripheral) => {
            operation(
                cancel,
                peripheral.write(tx, data, WriteType::WithResponse),
                5,
            )
            .await
        }
        #[cfg(target_os = "windows")]
        Transport::Windows(session) => within(cancel, 5, session.write(tx.uuid, data)).await,
    }
}

fn missing_atvv(empty: bool, previously_validated: bool) -> Failure {
    if empty || previously_validated {
        Failure::temporary("系统尚未恢复遥控器的语音服务，将重新连接。")
    } else {
        let mut failure = Failure::permanent("未发现本客户端支持的完整语音服务。请断开电视或其他遥控软件、唤醒遥控器后重试；仍失败时，请提供电池仓型号和下方蓝牙服务诊断。");
        failure.incomplete_atvv = true;
        failure
    }
}
fn recover_missing_atvv(
    error: &mut Failure,
    device: PeripheralId,
    retry_target: &mut Option<PeripheralId>,
) {
    if error.incomplete_atvv && retry_target.is_none() {
        *retry_target = Some(device);
        error.retry = true;
        error.message = "遥控器语音服务尚未完整发现，正在对同一设备重新连接一次。".into();
    }
}

#[cfg(target_os = "windows")]
async fn ensure_windows_paired(
    service: &RemoteVoice,
    generation: u64,
    peripheral: &Peripheral,
    cancel: &watch::Receiver<bool>,
) -> Result<(), Failure> {
    use super::paired::{ensure_paired, PairOutcome};
    let bytes = peripheral.address().into_inner();
    let address = u64::from_be_bytes([
        0, 0, bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5],
    ]);
    let mut stop = cancel.clone();
    let outcome = with_idle_buttons(service, generation, async {
        tokio::select! {
            biased;
            _ = cancelled(&mut stop) => Err(Failure::permanent("已停止。")),
            result = timeout(Duration::from_secs(15), ensure_paired(address)) => match result {
                Ok(Ok(outcome)) => Ok(outcome),
                Ok(Err(message)) => Err(Failure::temporary(&message)),
                Err(_) => Err(Failure::temporary("蓝牙配对超时。请同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式后重试。")),
            }
        }
    })
    .await?;
    match outcome {
        PairOutcome::AlreadyPaired => Ok(()),
        PairOutcome::NewlyPaired => {
            with_idle_buttons(service, generation, sleep(Duration::from_millis(400))).await;
            Ok(())
        }
        PairOutcome::NeedsPairingMode => Err(Failure::temporary(
            "遥控器尚未完成配对：请同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式，正在自动配对…",
        )),
    }
}

async fn connection(
    service: &RemoteVoice,
    generation: u64,
    adapter: &Adapter,
    peripheral: &Peripheral,
    cancel: &watch::Receiver<bool>,
    initial_retries: &mut Option<u8>,
    timings: &mut ConnectTimings,
    unpair_attempted: &mut bool,
) -> Result<(), Failure> {
    let mut events =
        with_idle_buttons(service, generation, operation(cancel, adapter.events(), 5)).await?;
    let device_id = peripheral.id();
    let voice_source = device_id.to_string();
    // A newly resumed radio can publish its characteristics in stages. Remember only
    // the last successfully negotiated device across reconnects and service restarts.
    static LAST_VALIDATED: std::sync::Mutex<Option<PeripheralId>> = std::sync::Mutex::new(None);
    fn report(
        timings: &ConnectTimings,
        device: &str,
        services: &BTreeSet<Service>,
        chars: &BTreeSet<Characteristic>,
        note: Option<&str>,
    ) -> String {
        let note = note.map_or_else(String::new, |note| format!("\n{note}"));
        format!(
            "{}\n{note}{}",
            gatt::report(device, services, chars),
            timings.line()
        )
    }
    #[cfg(not(target_os = "windows"))]
    let (services, chars, note) = {
        let connected = Instant::now();
        if !with_idle_buttons(
            service,
            generation,
            operation(cancel, peripheral.is_connected(), 5),
        )
        .await?
        {
            with_idle_buttons(
                service,
                generation,
                operation(cancel, peripheral.connect(), 15),
            )
            .await?;
        }
        timings.connect = connected.elapsed();
        let discovered = Instant::now();
        with_idle_buttons(
            service,
            generation,
            operation(cancel, peripheral.discover_services(), 15),
        )
        .await?;
        timings.services = discovered.elapsed();
        (peripheral.services(), peripheral.characteristics(), None)
    };
    #[cfg(target_os = "windows")]
    let (mut windows_session, services, chars, note) = {
        let opened = with_idle_buttons(
            service,
            generation,
            session::open(wake::address(&device_id)),
        )
        .await?;
        timings.connect = opened.open;
        timings.services = opened.discovery;
        timings.refresh = opened.refresh;
        (opened.session, opened.services, opened.chars, opened.note)
    };
    service.set_diagnostic(
        generation,
        report(
            timings,
            &device_id.to_string(),
            &services,
            &chars,
            note.as_deref(),
        ),
    );
    let gatt::Channels { tx, control, audio } = gatt::channels(&chars).ok_or_else(|| {
        let known = LAST_VALIDATED.lock().unwrap().as_ref() == Some(&device_id);
        missing_atvv(chars.is_empty(), known)
    })?;
    #[cfg(not(target_os = "windows"))]
    let mut transport = Transport::Ble(peripheral);
    #[cfg(target_os = "windows")]
    let mut transport = Transport::Windows(
        windows_session
            .as_mut()
            .expect("complete ATVV channels open a session"),
    );

    let mut main_window_changes = service.main_window.subscribe();
    let mut main_window_state = *main_window_changes.borrow_and_update();
    let result = async {
    // Subscribe and negotiate. A Windows remote may bring its link up only briefly per
    // key press, so wait for such a window and repeat the handshake at the next one.
    let mut short_links = 0u32;
    let mut startup_target = None;
    let mut voice_target = VoiceTarget::Desktop;
    let mut startup_press_bound = false;
    let negotiated = loop {
        if transport.keeps_session_across_link_loss() && !transport.is_connected(cancel).await? {
            service.update(generation, "reconnecting", "正在等待遥控器唤醒，按任意键即可连接。", None);
            with_idle_buttons(service, generation, transport.wait_for_link(cancel.clone())).await?;
        }
        let stream = with_idle_buttons(service, generation, transport.notifications(cancel)).await?;
        let mut notifications = NotificationInbox::new(stream);
        let setup = async {
            // Register both channels without waiting for the first subscription's
            // acknowledgement. The reader is already listening to both.
            tokio::try_join!(
                transport.subscribe(&control, cancel),
                transport.subscribe(&audio, cancel),
            )?;
            write(&transport, &tx, GET_CAPS, cancel).await
        };
        let setup_mode = *service.demo_mode.borrow();
        let mut stop = cancel.clone();
        let negotiated = Instant::now();
        let negotiation = tokio::select! {
            biased;
            _ = cancelled(&mut stop) => return Ok(()),
            changed = main_window_changes.changed() => {
                if changed.is_err() { return Ok(()); }
                main_window_state = *main_window_changes.borrow_and_update();
                startup_target.take();
                startup_press_bound = false;
                voice_target = VoiceTarget::Desktop;
                service.update(generation, "ready", "", None);
                continue;
            }
            result = with_idle_buttons(service, generation, startup::negotiate(&mut notifications, setup, |at| {
                if setup_mode.active || *service.demo_mode.borrow() != setup_mode { return; }
                startup_press_bound = true;
                voice_target = service.voice_target_at(at, &voice_source);
                if !matches!(voice_target, VoiceTarget::Blocked) {
                    service.update(generation, "preparing-microphone", "", None);
                }
                if matches!(voice_target, VoiceTarget::Desktop) && !service.dialogue.active() {
                    startup_target = Some(service.prepare_recording_focus(generation));
                }
            })) => result,
        };
        match negotiation {
            Ok((caps, backlog)) => {
                timings.negotiate = negotiated.elapsed();
                break (caps, backlog, notifications, startup_target, voice_target, startup_press_bound, setup_mode);
            }
            Err(error) => {
                if let Some(Ok(Some(owner))) = &startup_target { (owner.notify)(RecordingPhase::NoAudio); }
                if error.retry && transport.keeps_session_across_link_loss() {
                    // A fresh physical press must re-read the window owner after reconnecting.
                    startup_target.take();
                    startup_press_bound = false;
                    voice_target = VoiceTarget::Desktop;
                    // The link dropped mid-handshake; the next key press brings it back.
                    timings.negotiate = negotiated.elapsed();
                    // A link that never survives its first exchange points at a stale
                    // pairing rather than at a sleeping remote; say so after a few tries.
                    short_links = if negotiated.elapsed() < Duration::from_millis(600) { short_links + 1 } else { 0 };
                    if stale_pairing(short_links, *unpair_attempted) == StalePairing::Repair {
                        // The pairing itself is unusable: every link dies before its first
                        // exchange. Remove it once; the next attempts pair again from
                        // pairing mode through the regular ensure-paired path.
                        *unpair_attempted = true;
                        let message = match unpair_stale(&device_id).await {
                            Ok(()) => STALE_PAIRING_CLEARED.to_owned(),
                            Err(reason) if reason.is_empty() => STALE_PAIRING.to_owned(),
                            Err(reason) => format!("{STALE_PAIRING}（{reason}）"),
                        };
                        eprintln!("[remote-voice] stale pairing removed: {message}");
                        return Err(Failure::temporary(&message));
                    }
                    let message = match stale_pairing(short_links, *unpair_attempted) {
                        StalePairing::No => error.message.clone(),
                        _ => STALE_PAIRING.to_owned(),
                    };
                    eprintln!("[remote-voice] handshake failed after {} ms (link {}): {}", negotiated.elapsed().as_millis(),
                        transport.is_connected(cancel).await.unwrap_or(false), message);
                    service.update(generation, "reconnecting", &message, None);
                    if transport.is_connected(cancel).await? { with_idle_buttons(service, generation, sleep(Duration::from_millis(300))).await; }
                    continue;
                }
                timings.negotiate = negotiated.elapsed();
                return Err(error);
            }
        }
    };
    let (caps, mut backlog, mut notifications, mut startup_target, mut voice_target, mut startup_press_bound, setup_mode) = negotiated;
    *LAST_VALIDATED.lock().unwrap() = Some(device_id.clone());
    if let Err(message) = service.arm(generation) {
        if let Some(Ok(Some(owner))) = &startup_target { (owner.notify)(RecordingPhase::NoAudio); }
        return Err(Failure::permanent(&message));
    }
    // A usable connection retains the normal background reconnection policy.
    *initial_retries = None;
    if startup_target.is_none() { service.update(generation, "ready", "", None); }
    service.set_diagnostic(generation, report(timings, &device_id.to_string(), &services, &chars, note.as_deref()));
    eprintln!("[remote-voice] ready | {}", timings.line());
    let mut ptt = Ptt::new(caps);
    let mut gesture = RecordGesture::default();
    let mut recognition: Option<Recognition> = None;
    let speech = std::sync::Arc::new(asr::SpeechConnection::default());
    let mut heartbeat = tokio::time::interval(Duration::from_millis(50));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut health_ticks = 0;
    let mut cleared_at = None;
    let mut demo_mode = setup_mode;
    let mut demo_changes = service.demo_mode.subscribe();
    let mut key_changes = super::buttons::activity_changes();
    let mut voice_pressed = false;
    let mut demo_press = false;
    // OS link transitions of the remote (Windows); never fires elsewhere.
    let mut link: Option<watch::Receiver<bool>> = match &transport {
        #[cfg(target_os = "windows")]
        Transport::Windows(session) => Some(session.receiver()),
        #[cfg(not(target_os = "windows"))]
        _ => None,
    };
    loop {
        let latest_mode = *demo_changes.borrow_and_update();
        if latest_mode != demo_mode {
            demo_mode = latest_mode;
            let had_target = startup_target.take().is_some();
            let was_recognizing = recognition.is_some();
            startup_press_bound = false;
            voice_target = VoiceTarget::Desktop;
            demo_press |= voice_pressed;
            gesture = RecordGesture::default();
            cancel_utterance(&mut ptt, &mut recognition);
            if had_target || was_recognizing {
                service.update(generation, "ready", "", None);
            }
        }
        service.dispatch_home(generation);
        if super::dialogue::take_ok() && !service.demo_mode.borrow().active {
            service.dialogue.record("ok");
        }
        if service.poll_clear(generation) {
            cleared_at = Some(Instant::now());
            startup_target.take();
            gesture = RecordGesture::default();
            cancel_utterance(&mut ptt, &mut recognition);
            service.clear(generation);
        }
        let mut stop = cancel.clone();
        tokio::select! {
            biased;
            _=cancelled(&mut stop)=>return Ok(()),
            _=demo_changes.changed()=>continue,
            _=key_changes.changed()=>continue,
            changed=main_window_changes.changed()=>{
                if changed.is_err() { return Ok(()); }
                main_window_state = *main_window_changes.borrow_and_update();
                // A single physical press may have been prepared during GATT
                // negotiation. Invalidate its target and binding as well as
                // the active recognition; the next press must arbitrate again.
                startup_target.take();
                startup_press_bound = false;
                voice_target = VoiceTarget::Desktop;
                gesture = RecordGesture::default();
                cancel_utterance(&mut ptt, &mut recognition);
                service.update(generation, "ready", "", None);
                continue;
            },
            event=events.next()=>match event {
                Some(CentralEvent::DeviceDisconnected(id)) if id==peripheral.id()=>return Err(Failure::temporary("遥控器蓝牙已断开，将重新连接；上一段录音不会重发。")),
                Some(CentralEvent::StateUpdate(CentralState::PoweredOff))=>return Err(Failure::temporary("蓝牙已关闭，请开启后重新连接。")),
                None=>return Err(Failure::temporary("蓝牙状态连接已结束。")),
                _=>{},
            },
            _=wake::link_changed(&mut link)=>{
                if link.as_mut().is_some_and(|link| *link.borrow_and_update()) {
                    // The remote came back: Windows restores descriptors only for bonded
                    // devices, so rewrite them, then resume without a new negotiation.
                    let restored = transport.subscribe(&control, cancel).await.is_ok() && transport.subscribe(&audio, cancel).await.is_ok();
                    if restored {
                        service.update(generation, if startup_target.is_some() { "preparing-microphone" } else { "ready" }, "", None);
                    } else {
                        service.update(generation, "reconnecting", "遥控器已唤醒，正在恢复语音通道；请松开后重新按住语音键。", None);
                    }
                } else {
                    cancel_utterance(&mut ptt, &mut recognition);
                    if let Some(Ok(Some(owner))) = &startup_target { (owner.notify)(RecordingPhase::NoAudio); }
                    startup_target.take();
                    startup_press_bound = false;
                    voice_target = VoiceTarget::Desktop;
                    gesture = RecordGesture::default();
                    service.update(generation, "reconnecting", "遥控器蓝牙已断开，按任意键唤醒后自动恢复；上一段录音不会重发。", None);
                }
                continue;
            },
            result=async {
                if let Some(job) = recognition.as_mut().filter(|job| job.result.is_none()) { job.work.as_mut().await }
                else { pending().await }
            }=>{
                if let Some(job) = &mut recognition {
                    job.set_result(result);
                    if matches!(job.result, Some(Err(_))) {
                        let (state, error) = job.live_status("transcribing");
                        service.update(generation, state, error, None);
                    }
                }
            },
            _=heartbeat.tick()=>{
                if service.poll_clear(generation) {
                    cleared_at = Some(Instant::now());
                    startup_target.take();
                    gesture = RecordGesture::default();
                    cancel_utterance(&mut ptt,&mut recognition);
                    service.clear(generation);
                }
                if ptt.preparation_timed_out() {
                    let reason = "未收到足够的遥控器音频，正在重新连接语音通道；请松开语音键后重试。";
                    service.update(generation, "reconnecting", reason, None);
                    if let Some(owner) = recognition.as_ref().and_then(|job| job.feedback.as_ref()) {
                        (owner.notify)(RecordingPhase::NoAudio);
                    }
                    let close = ptt.abort();
                    write(&transport, &tx, &close, cancel).await?;
                    return Err(Failure::temporary(reason));
                }
                if ptt.expired() {
                    if let Some(tail) = ptt.interrupt_capture() {
                        let Some(job) = &mut recognition else { return Err(Failure::temporary("录音状态失效，请重新按键。")); };
                        job.enqueue(tail);
                        let message = "单次输入已达到 10 分钟上限，请松开语音键。";
                        job.interrupted = Some(message.into());
                        job.audio.take();
                        service.update(generation, "recording-limit", message, None);
                    }
                }
                health_ticks+=1;
                if health_ticks%20==0 && !transport.keeps_session_across_link_loss() && !transport.is_connected(cancel).await? { return Err(Failure::temporary("遥控器连接已断开。")); }
            },
            received = async {
                if let Some(item) = backlog.pop() { Ok(item) } else { notifications.next().await }
            } => {
                let TimedNotification { packet: notification, at } = received?;
                let discard_demo = demo_press || service.demo_mode.borrow().blocks(at);
                if notification.uuid == CONTROL {
                    let edge = match notification.value.as_slice() {
                        [0x08 | 0x10, ..] | [0x04 | 0x11, _, 2, _, ..] => Some(true),
                        [0x00 | 0x13, ..] => Some(false),
                        _ => None,
                    };
                    if let Some(pressed) = edge {
                        if pressed && !voice_pressed {
                            if !std::mem::take(&mut startup_press_bound) {
                                startup_target.take();
                                voice_target = if discard_demo { VoiceTarget::Desktop } else { service.voice_target_at(at, &voice_source) };
                            }
                            if matches!(voice_target, VoiceTarget::Blocked) {
                                cancel_utterance(&mut ptt, &mut recognition);
                                service.update(generation, "input-blocked", "请在前台 Bumi 窗口开启遥控，再按住语音键。", None);
                            }
                        }
                        voice_pressed = pressed;
                        demo_press = pressed && discard_demo;
                        service.update_key_activity(generation, Some(pressed));
                    }
                }
                let actions=if notification.uuid==CONTROL {
                    if !service.current(generation) { return Ok(()); }
                    if discard_demo || cleared_at.is_some_and(|cutoff| at <= cutoff) {
                        ptt.discard_buffered_control(&notification.value)
                    } else {
                        handle_record_control(&notification.value, at, &service.dialogue, &voice_target,
                            &mut gesture, &mut ptt, &mut recognition)
                    }
                } else if notification.uuid==AUDIO { ptt.audio(&notification.value).map(|_|vec![]) } else { Ok(vec![]) };
                let actions=match actions {
                    Ok(actions)=>actions,
                    Err(message) if recognition.is_some() && notification.uuid == CONTROL
                        && matches!(notification.value.first(), Some(0x00 | 0x13)) => {
                        let job = recognition.as_mut().unwrap();
                        job.interrupted = Some(message);
                        job.release();
                        ptt.busy = true;
                        service.update(generation,"transcribing","",None);
                        vec![]
                    }
                    Err(message) if recognition.is_some() && ptt.interrupt_capture().is_some() => {
                        let job = recognition.as_mut().unwrap();
                        job.interrupted = Some(message.clone());
                        job.audio.take();
                        service.update(generation, "audio-error", &message, None);
                        continue;
                    }
                    Err(message)=>{
                        let close=ptt.abort(); write(&transport, &tx,&close,cancel).await?;
                        // MIC_CLOSE invalidates Notify on firmware 2671.
                        // End this attempt so only freshly subscribed audio
                        // can enter the next physical PTT session.
                        return Err(Failure::temporary(&format!("{message} 正在重新连接语音通道，请稍后重新录制。")));
                    }
                };
                while let Some(pcm) = ptt.take_chunk() {
                    if recognition.as_mut().is_some_and(|job| job.enqueue(pcm)) {
                        service.update(generation, "recording", "", None);
                    }
                }
                if notification.uuid == CONTROL && matches!(notification.value.first(), Some(0x00 | 0x13)) {
                    // An interrupted capture discarded its tail until this physical release.
                    if let Some(job) = recognition.as_mut().filter(|j| j.interrupted.is_some() && !j.released && actions.is_empty()) {
                        job.release();
                        ptt.busy = true;
                        service.update(generation,"transcribing","",None);
                    }
                }
                for action in actions {
                    match action {
                        Action::AcknowledgePress(data) => {
                            notifications.drain_available(&mut backlog)?;
                            if !backlog.mic_open_obsolete() { write(&transport, &tx, &data, cancel).await?; }
                        }
                        Action::OpenMic(data)=>{
                            // MIC_OPEN is the earliest accepted key-down indication. Signal the pet
                            // before waiting for its GATT response or the first audio packet.
                            service.update(generation, "preparing-microphone", "", None);
                            let mut job = Recognition::start(
                                service, voice_target.bumi_delivery(),
                                || startup_target.take().unwrap_or_else(|| service.prepare_recording_focus(generation)),
                                cancel.clone(), speech.clone());
                            notifications.drain_available(&mut backlog)?;
                            if backlog.mic_open_obsolete() {
                                recognition = Some(job);
                                continue;
                            }
                            // Poll both immediately. The WebSocket handshake must not delay MIC_OPEN,
                            // and the GATT write acknowledgement must not delay the handshake.
                            let mic = write(&transport, &tx, &data, cancel);
                            tokio::pin!(mic);
                            tokio::select! {
                                result = job.work.as_mut() => {
                                    job.set_result(result);
                                    let (state, error) = job.live_status("preparing-microphone");
                                    service.update(generation, state, error, None);
                                    mic.await?;
                                }
                                result = &mut mic => { result?; }
                            }
                            recognition = Some(job);
                        }
                        Action::State(state)=>{
                            if state == "recording" {
                                if recognition.as_ref().is_some_and(|job| job.stream_started) {
                                    // ATVV ignores duplicate stream IDs. A new ID supersedes all earlier work.
                                    recognition = None;
                                }
                                let job = recognition.get_or_insert_with(|| Recognition::start(
                                    service, voice_target.bumi_delivery(),
                                    || startup_target.take().unwrap_or_else(|| service.prepare_recording_focus(generation)),
                                    cancel.clone(), speech.clone()));
                                job.stream_started = true;
                                let (state, error) = job.live_status("preparing-microphone");
                                service.update(generation, state, error, None);
                                continue;
                            } else if state != "busy" {
                                let (phase, error) = recognition.as_ref().map_or((state, ""), |job| job.live_status(state));
                                service.update(generation, phase, error, None);
                                if state == "no-audio" {
                                    if let Some(owner) = recognition.as_ref().and_then(|job| job.feedback.as_ref()) {
                                        (owner.notify)(RecordingPhase::NoAudio);
                                    }
                                }
                                recognition = None;
                            } else {
                                service.update(generation,state,"",None);
                            }
                        }
                        Action::Recognize{samples}=>{
                            let Some(job) = &mut recognition else { return Err(Failure::temporary("录音状态失效，请重新按键。")); };
                            let (phase, error) = job.live_status("transcribing");
                            service.update(generation,phase,error,None);
                            job.enqueue(samples);
                            job.release();
                        }
                    }
                }
            },

        }
        if !gesture.defer_result(Instant::now()) && recognition.as_ref().is_some_and(|job| job.released && job.result.is_some()) {
            let started = Instant::now();
            let mut job = recognition.take().unwrap();
            let mut result = job.finish();
            ptt.busy = false;
            if *service.demo_mode.borrow() != demo_mode {
                service.update(generation, "ready", "", None);
                continue;
            }
            if !transport.is_connected(cancel).await? {
                return Err(Failure::temporary("识别结束前蓝牙已断开，本段结果已丢弃。"));
            }
            // A desktop utterance already in progress can finish after the
            // Bumi window takes focus. Do not prepare or edit that window.
            if job.bumi.is_none() && bumi_robot_is_connected() {
                service.update(generation, "ready", "", None);
                continue;
            }
            if !service.input_target_current(generation, job.feedback.as_deref()) {
                service.update(generation, "ready", "", None);
                continue;
            }
            let pending_text = match &result {
                Ok(text) | Err(RecognitionError::Partial(text, _)) => !text.is_empty(),
                _ => false,
            };
            let owner = job.feedback.as_deref();
            if job.bumi.is_none() && pending_text && !owner.is_some_and(|target| target.pet_delivery.is_some()) {
                let ready = tokio::select! {
                    biased;
                    _=cancelled(&mut stop)=>return Ok(()),
                    ready=confirm_composer(
                        service.prepare_composer(owner.and_then(|target| target.window_revision)),
                        service.recording_window(owner),
                    )=>ready,
                };
                if let Err(blocked) = ready { result = Err(blocked); }
            }
            if service.poll_clear(generation) {
                cleared_at = Some(Instant::now());
                startup_target.take();
                gesture = RecordGesture::default();
                cancel_utterance(&mut ptt, &mut recognition);
                service.clear(generation);
                continue;
            }
            if !service.input_target_current(generation, owner) || (job.bumi.is_none() && bumi_robot_is_connected()) {
                service.update(generation, "ready", "", None);
                continue;
            }
            if let Some(deliver) = &job.bumi {
                // Robot voice is an explicitly bound, independent session target.
                if !service.input_allowed(generation, started) { continue; }
                #[cfg(target_os = "macos")]
                if matches!(&result, Ok(text) if !text.trim().is_empty()) {
                    if !only_connected_bumi_voice_source(adapter, &peripheral.id()).await {
                        result = Err(RecognitionError::Focus("无法确认语音来自方向键所用的遥控器。请只连接一只 RC003 并重试。".into()));
                    }
                    if !service.input_allowed(generation, started) { continue; }
                }
                let (state, error) = deliver_bumi_result(deliver, result);
                service.update(generation, state, &error, None);
                continue;
            }
            match result {
                Ok(text) if text.is_empty() => service.update(generation, "ready", "", None),
                Ok(text) => { service.deliver_recognition(generation, owner, &text, true).await; }
                Err(RecognitionError::Partial(text, error)) => {
                    if text.is_empty() || service.deliver_recognition(generation, owner, &text, false).await {
                        service.update(generation, "cloud-error", &format!("部分语音未能识别。{error}"), None);
                    }
                }
                Err(RecognitionError::Cloud(error)) => service.update(generation, "cloud-error", &error, None),
                Err(RecognitionError::Focus(error)) => service.update(generation, "input-blocked", &error, None),
            }
        }
    }
    }.await;
    transport.disconnect().await;
    result
}

#[cfg(test)]
#[path = "ble_startup_tests.rs"]
mod startup_tests;

#[cfg(test)]
#[path = "ble_gesture_tests.rs"]
mod gesture_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bumi_rejects_another_connected_atvv_even_if_a_voice_device_was_explicitly_selected() {
        assert!(!same_voice_source_only(&"RC001-uuid", []));
        assert!(!same_voice_source_only(&"RC001-uuid", ["RC003-uuid"]));
        assert!(!same_voice_source_only(
            &"RC001-uuid",
            ["RC001-uuid", "RC003-uuid"]
        ));
        assert!(same_voice_source_only(
            &"RC003-uuid",
            ["RC003-uuid", "RC003-uuid"]
        ));
    }

    #[test]
    fn bumi_press_never_focuses_an_editor_or_turns_partial_audio_into_a_command() {
        let delivered = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let received = delivered.clone();
        let target: super::super::BumiDelivery = std::sync::Arc::new(move |outcome| {
            if let Ok(text) = outcome {
                received.lock().unwrap().push(text.to_owned());
            }
            Ok(())
        });
        let (_cancel, receiver) = watch::channel(false);
        let service = RemoteVoice::new(std::path::Path::new("unused-recognition-test"));
        let job = Recognition::start(
            &service,
            Some(target),
            || panic!("a Bumi recording must not prepare chat, pet, or system input"),
            receiver,
            std::sync::Arc::new(asr::SpeechConnection::default()),
        );
        let bound = job.bumi.as_ref().unwrap();
        for partial in ["跳舞", "走到讲台", "停止"] {
            let result = Err(RecognitionError::Partial(partial.into(), "断线".into()));
            assert_eq!(deliver_bumi_result(bound, result).0, "cloud-error");
        }
        assert_eq!(
            deliver_bumi_result(bound, Ok("跳舞".repeat(161))).0,
            "input-blocked"
        );
        assert_eq!(
            deliver_bumi_result(bound, Ok("跳舞\0停止".into())).0,
            "input-blocked"
        );
        assert_eq!(deliver_bumi_result(bound, Ok(" 跳舞。 ".into())).0, "ready");
        assert_eq!(deliver_bumi_result(bound, Ok("走到讲台".into())).0, "ready");
        assert_eq!(&delivered.lock().unwrap()[..], &["跳舞。", "走到讲台"]);
    }
    use std::sync::Arc;
    fn released_job(
        target: RecordingTarget,
        work: impl Future<Output = Result<String, String>> + Send + 'static,
    ) -> Recognition {
        let mut job = Recognition::with_transcriber(target, move |_, _| Box::pin(work));
        job.release();
        job
    }

    #[tokio::test]
    async fn key_down_opens_one_stream_which_receives_all_pcm_and_finishes_only_on_release() {
        use std::sync::Mutex;
        let events = Arc::new(Mutex::new(Vec::new()));
        let ui = events.clone();
        let target = RecordingFeedback {
            pet_delivery: None,
            focus: None,
            window_revision: None,
            notify: Box::new(move |phase| {
                ui.lock().unwrap().push(match phase {
                    RecordingPhase::Recording => "record".into(),
                    RecordingPhase::NoAudio => "no-audio".into(),
                    RecordingPhase::Preview(text) => text,
                    RecordingPhase::Transcribing => "waiting".into(),
                    RecordingPhase::End => "end".into(),
                });
            }),
        };
        let captured = Arc::new(Mutex::new(Vec::new()));
        let received = captured.clone();
        let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let opened = connected.clone();
        let mut job =
            Recognition::with_transcriber(Ok(Some(target)), move |mut audio, mut preview| {
                Box::pin(async move {
                    opened.store(true, std::sync::atomic::Ordering::Relaxed);
                    let mut first = true;
                    while let Some(chunk) = audio.recv().await {
                        received.lock().unwrap().extend(chunk);
                        if first {
                            preview("早期假设");
                            first = false;
                        }
                    }
                    Ok("完整结果".into())
                })
            });
        assert!(futures_util::poll!(&mut job.work).is_pending());
        assert!(connected.load(std::sync::atomic::Ordering::Relaxed));
        job.stream_started = true;
        assert!(
            events.lock().unwrap().is_empty(),
            "a stream start alone contains no audio"
        );
        let mut ptt = Ptt::new(Caps {
            version: 0x100,
            frame_size: 1,
        });
        ptt.control(&[4, 0, 2, 1]).unwrap();
        for i in 0..800 {
            ptt.audio(&vec![if i == 0 { 0 } else { 0x77 }; CHUNK_SAMPLES / 2])
                .unwrap();
            job.enqueue(ptt.take_chunk().unwrap());
            assert!(futures_util::poll!(&mut job.work).is_pending());
            if i == 0 {
                assert_eq!(&*events.lock().unwrap(), &["record", "早期假设"]);
            }
        }
        ptt.audio(&[0x77; 2]).unwrap();
        let Action::Recognize { samples } = ptt.control(&[0]).unwrap().pop().unwrap() else {
            panic!("invalid release")
        };
        job.enqueue(samples);
        job.release();
        assert_eq!(job.work.as_mut().await.unwrap(), "完整结果");
        let pcm = captured.lock().unwrap();
        assert_eq!(pcm.len(), 800 * CHUNK_SAMPLES + 4);
        assert_eq!(&pcm[..CHUNK_SAMPLES], vec![0; CHUNK_SAMPLES]);
        assert_eq!(pcm.last(), Some(&i16::MAX));
        drop(job);
        assert_eq!(
            &*events.lock().unwrap(),
            &["record", "早期假设", "waiting", "end"]
        );
    }

    #[tokio::test]
    async fn pending_capacity_closes_only_the_contiguous_prefix_for_literal_completion() {
        let mut job = Recognition::with_transcriber(Ok(None), |mut pcm, _| {
            Box::pin(async move {
                let mut count = 0;
                while pcm.recv().await.is_some() {
                    count += 1;
                }
                assert_eq!(count, MAX_PENDING_CHUNKS);
                Ok("发送提示词".into())
            })
        });
        for _ in 0..MAX_PENDING_CHUNKS + 2 {
            job.enqueue(vec![100]);
        }
        job.release();
        job.result = Some(job.work.as_mut().await);
        assert!(
            matches!(job.finish(),Err(RecognitionError::Partial(text,_)) if text=="发送提示词")
        );
    }

    #[test]
    fn unavailable_adapters_retry_across_sleep_but_confirmed_denial_stops() {
        assert!(bluetooth_error(btleplug::Error::NoAdapterAvailable).retry);
        assert!(bluetooth_error(btleplug::Error::TimedOut(Duration::from_secs(5))).retry);
        let localized_denial = btleplug::Error::Other("HRESULT(0x80070005): 拒绝访问".into());
        assert!(!bluetooth_error(localized_denial).retry);
        assert!(missing_atvv(true, false).retry);
        assert!(missing_atvv(false, true).retry);
        assert!(!missing_atvv(false, false).retry);
        for absent in [false, true] {
            assert!(radio_unavailable(absent, false).retry);
            assert!(!radio_unavailable(absent, true).retry);
        }
    }

    #[test]
    fn incomplete_first_discovery_retries_once_and_pins_the_same_remote() {
        #[cfg(target_os = "macos")]
        let identity = "12345678-1234-5678-1234-567812345678";
        #[cfg(windows)]
        let identity = "E8:55:40:EE:4D:D9";
        let device = requested_id(identity).unwrap();
        let mut target = None;
        let mut first = missing_atvv(false, false);
        recover_missing_atvv(&mut first, device.clone(), &mut target);
        assert!(first.retry);
        assert_eq!(target.as_ref(), Some(&device));
        let mut second = missing_atvv(false, false);
        recover_missing_atvv(&mut second, device.clone(), &mut target);
        assert!(!second.retry);
        assert!(second.message.contains("蓝牙服务诊断"));
        assert!(!second.message.contains("设备不提供"));
        // Permission/cancellation errors cannot be converted into connection retries.
        for mut error in [
            bluetooth_error(btleplug::Error::PermissionDenied),
            Failure::permanent("已停止。"),
        ] {
            let mut target = None;
            recover_missing_atvv(&mut error, device.clone(), &mut target);
            assert!(!error.retry);
            assert!(target.is_none());
        }
        for empty in [false, true] {
            let mut error = missing_atvv(empty, true);
            recover_missing_atvv(&mut error, device.clone(), &mut target);
            assert!(
                error.retry,
                "previously validated devices retain sleep recovery"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn saved_uuid_requires_exact_identity_and_remote_evidence_without_a_connection() {
        let requested = requested_id("12345678-1234-5678-1234-567812345678").unwrap();
        let other = requested_id("12345678-1234-5678-1234-567812345679").unwrap();
        assert!(saved_remote_matches(
            &requested,
            &requested,
            Some("小米蓝牙语音遥控器"),
            &[]
        ));
        assert!(saved_remote_matches(
            &requested,
            &requested,
            None,
            &[SERVICE]
        ));
        for name in [
            None,
            Some("Xiaomi"),
            Some("Bluetooth Remote"),
            Some("Xiaomi Keyboard"),
            Some("Xiaomi Headphones"),
        ] {
            assert!(!saved_remote_matches(&requested, &requested, name, &[]));
        }
        assert!(!saved_remote_matches(
            &requested,
            &other,
            Some("RC003"),
            &[SERVICE]
        ));
        assert!(requested_id("AA:BB:CC:DD:EE:FF").is_err());
    }

    #[test]
    fn invalid_identifiers_and_permission_errors_are_bounded() {
        assert!(requested_id("invalid").is_err());
        assert!(!bluetooth_error(btleplug::Error::PermissionDenied).retry);
        assert!(bluetooth_error(btleplug::Error::NotConnected).retry);
        assert!(remote_name("Xiaomi Bluetooth Remote 2 Pro"));
        assert!(!remote_name("普通键盘"));
    }

    #[test]
    fn reconnect_backoff_stays_short_and_scan_ends_soon_after_the_first_remote() {
        // A sleeping remote fails within seconds; waiting half a minute between
        // attempts was what made a key press take so long to reconnect.
        let mut delay = 2;
        let mut delays = Vec::new();
        for _ in 0..6 {
            delays.push(delay);
            delay = next_delay(delay);
        }
        assert_eq!(delays, [2, 4, 4, 4, 4, 4]);
        assert!(
            delays.iter().sum::<u64>() < 30,
            "five retries no longer exceed one old backoff slot"
        );

        let now = Instant::now();
        assert!(
            !scan_settled(None, now),
            "no advertisement keeps the full window"
        );
        assert!(!scan_settled(Some(now), now));
        assert!(!scan_settled(
            Some(now),
            now + SCAN_SETTLE - Duration::from_millis(1)
        ));
        assert!(
            scan_settled(Some(now), now + SCAN_SETTLE),
            "a second remote still gets the settle window"
        );
        assert!(scan_settled(Some(now - SCAN_LIMIT), now));
    }

    #[test]
    fn stale_pairing_is_named_after_a_few_dead_links_and_removed_only_once() {
        for links in 0..STALE_PAIRING_HINT {
            assert_eq!(
                stale_pairing(links, false),
                StalePairing::No,
                "{links} short links are still a sleeping remote"
            );
        }
        assert_eq!(stale_pairing(STALE_PAIRING_HINT, false), StalePairing::Hint);
        assert_eq!(
            stale_pairing(STALE_PAIRING_REPAIR - 1, false),
            StalePairing::Hint
        );
        assert_eq!(
            stale_pairing(STALE_PAIRING_REPAIR, false),
            StalePairing::Repair,
            "a confirmed dead bond is removed for the user"
        );
        assert_eq!(
            stale_pairing(STALE_PAIRING_REPAIR + 5, false),
            StalePairing::Repair
        );
        assert_eq!(
            stale_pairing(STALE_PAIRING_REPAIR, true),
            StalePairing::Hint,
            "never thrash pair and unpair"
        );
        assert!(
            STALE_PAIRING_CLEARED.contains("主页 + 菜单") && STALE_PAIRING.contains("自动清除")
        );
        // The remote has no indicator light, so no pairing message may ask for one.
        assert!(!STALE_PAIRING_CLEARED.contains("指示灯") && !STALE_PAIRING.contains("指示灯"));
        assert!(STALE_PAIRING_CLEARED.contains("3～5 秒"));
    }

    #[test]
    fn timing_line_reports_each_measured_phase_and_hides_unknown_ones() {
        let mut timings = ConnectTimings::default();
        assert_eq!(
            timings.line(),
            "连接耗时：查找 0 毫秒，蓝牙连接 0 毫秒，服务发现 0 毫秒，能力协商 0 毫秒"
        );
        timings.discover = Duration::from_millis(1200);
        timings.connect = Duration::from_millis(50);
        timings.services = Duration::from_millis(2_500);
        timings.refresh = Some(Duration::from_millis(900));
        timings.paired = Some(Duration::from_millis(60));
        timings.negotiate = Duration::from_millis(300);
        assert_eq!(
            timings.line(),
            "连接耗时：查找 1200 毫秒，蓝牙连接 50 毫秒，服务发现 2500 毫秒，刷新服务缓存 900 毫秒，配对检查 60 毫秒，能力协商 300 毫秒"
        );
    }

    #[tokio::test]
    async fn early_recognition_failure_ends_pet_feedback_before_release() {
        for (focus_allowed, expected) in [(false, "input-blocked"), (true, "cloud-error")] {
            let events = Arc::new(std::sync::Mutex::new(Vec::new()));
            let observed = events.clone();
            let (ack, focus) = tokio::sync::oneshot::channel();
            ack.send(focus_allowed).unwrap();
            let target = RecordingFeedback {
                pet_delivery: None,
                focus: Some(focus),
                window_revision: None,
                notify: Box::new(move |phase| observed.lock().unwrap().push(phase)),
            };
            let mut job = Recognition::with_transcriber(Ok(Some(target)), |_, _| {
                Box::pin(async { Err("ASR unavailable".into()) })
            });
            let result = job.work.as_mut().await;
            job.set_result(result);
            assert!(!job.released);
            for phase in ["preparing-microphone", "transcribing", "no-audio"] {
                let (state, reason) = job.live_status(phase);
                assert_eq!(state, expected);
                assert!(!reason.is_empty());
            }
            assert!(!job.enqueue(vec![0; CHUNK_SAMPLES]));
            job.release();
            assert!(matches!(
                &events.lock().unwrap()[..],
                [RecordingPhase::Preview(_), RecordingPhase::End]
            ));
        }
    }

    #[tokio::test]
    async fn pet_handshake_is_immediate_but_pcm_waits_for_its_own_focus() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (send_focus, focus) = tokio::sync::oneshot::channel();
        let (send, pcm) = tokio::sync::mpsc::channel(2);
        send.send(vec![9]).await.unwrap();
        drop(send); // Even a fast release before focus returns can complete normally.
        let opened = Arc::new(AtomicBool::new(false));
        let observed = opened.clone();
        let work = recognize_for_focus(Ok(Some(focus)), pcm, None, move |mut gated| {
            Box::pin(async move {
                observed.store(true, Ordering::SeqCst);
                assert_eq!(gated.recv().await, Some(vec![9]));
                assert_eq!(gated.recv().await, None);
                Ok("发送提示词".into())
            })
        });
        tokio::pin!(work);
        assert!(futures_util::poll!(&mut work).is_pending());
        assert!(opened.load(Ordering::SeqCst));
        send_focus.send(true).unwrap();
        assert_eq!(work.await.unwrap(), "发送提示词");
    }

    #[tokio::test(start_paused = true)]
    async fn delivery_requires_a_positive_foreground_composer_ack_but_external_paste_is_immediate()
    {
        use tokio::sync::oneshot;
        assert_eq!(confirm_composer(Ok(None), None).await, Ok(()));
        let (sender, receiver) = oneshot::channel();
        let checked = confirm_composer(Ok(Some(receiver)), None);
        tokio::pin!(checked);
        assert!(futures_util::poll!(&mut checked).is_pending());
        sender.send(true).unwrap();
        assert_eq!(checked.await, Ok(()));
        let (refused, receiver) = oneshot::channel();
        refused.send(false).unwrap();
        assert!(matches!(
            confirm_composer(Ok(Some(receiver)), None).await,
            Err(RecognitionError::Focus(_))
        ));
        let (_silent, receiver) = oneshot::channel();
        assert!(matches!(
            confirm_composer(Ok(Some(receiver)), None).await,
            Err(RecognitionError::Focus(_))
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn unavailable_pet_focus_blocks_cloud_work_and_keeps_cloud_errors_distinct() {
        use tokio::sync::oneshot;
        let (refused, negative) = oneshot::channel();
        refused.send(false).unwrap();
        let (closed, unavailable) = oneshot::channel();
        drop(closed);
        let (silent, unanswered) = oneshot::channel();
        for focus in [
            Ok(Some(negative)),
            Ok(Some(unavailable)),
            Ok(Some(unanswered)),
            Err("桌宠未就绪".into()),
        ] {
            let (send, pcm) = tokio::sync::mpsc::channel(2);
            send.send(vec![3]).await.unwrap();
            drop(send);
            let result = recognize_for_focus(focus, pcm, None, |mut gated| Box::pin(async move {
                let received = gated.recv().await;
                panic!("focus refusal must drop the handshake before sending audio or EOF: {received:?}")
            })).await;
            assert!(matches!(result, Err(RecognitionError::Focus(_))));
        }
        assert!(
            silent.send(true).is_err(),
            "a timed-out acknowledgement cannot deliver"
        );
        let (_send, pcm) = tokio::sync::mpsc::channel(1);
        let result = recognize_for_focus(Ok(None), pcm, None, |_| {
            Box::pin(async { Err("network".into()) })
        })
        .await;
        assert_eq!(result, Err(RecognitionError::Cloud("network".into())));
    }

    #[tokio::test]
    async fn presentation_switch_cancels_focus_and_final_composer_waits_in_both_directions() {
        let profile =
            std::env::temp_dir().join(format!("keepwork-voice-window-{}", uuid::Uuid::new_v4()));
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::sync::oneshot;
        let voice = Arc::new(RemoteVoice::new(&profile));
        for visible in [true, false] {
            voice.sync_main_window_visible(visible);
            let (ready, focus) = oneshot::channel();
            let mut owner = RecordingFeedback {
                pet_delivery: (!visible).then(|| Box::new(|_: &str, _: &str| -> Result<tokio::sync::oneshot::Receiver<bool>, String> { unreachable!() }) as Box<crate::remote_voice::PetDelivery>),
                focus: Some(focus),
                window_revision: Some(voice.main_window_voice_state().revision),
                notify: Box::new(|_| {}),
            };
            let window = voice.recording_window(Some(&owner));
            let (send, pcm) = tokio::sync::mpsc::channel(2);
            send.send(vec![42]).await.unwrap();
            drop(send);
            let audio_forwarded = Arc::new(AtomicUsize::new(0));
            let forwarded = audio_forwarded.clone();
            let work =
                recognize_for_focus(Ok(owner.focus.take()), pcm, window, move |mut audio| {
                    Box::pin(async move {
                        // The connection may be prepared in parallel, but no PCM may
                        // cross the focus gate after this window revision is revoked.
                        while let Some(chunk) = audio.recv().await {
                            forwarded.fetch_add(chunk.len(), Ordering::SeqCst);
                        }
                        Ok("late transcript".into())
                    })
                });
            tokio::pin!(work);
            assert!(futures_util::poll!(&mut work).is_pending());
            voice.sync_main_window_visible(!visible);
            assert!(matches!(work.await, Err(RecognitionError::Focus(_))));
            assert_eq!(audio_forwarded.load(Ordering::SeqCst), 0);
            assert!(
                ready.send(true).is_err(),
                "late focus acknowledgement must lose its receiver"
            );

            voice.sync_main_window_visible(visible);
            owner.window_revision = Some(voice.main_window_voice_state().revision);
            let (accepted, ack) = oneshot::channel();
            let checked = confirm_composer(Ok(Some(ack)), voice.recording_window(Some(&owner)));
            tokio::pin!(checked);
            assert!(futures_util::poll!(&mut checked).is_pending());
            voice.sync_main_window_visible(!visible);
            assert!(matches!(checked.await, Err(RecognitionError::Focus(_))));
            assert!(
                accepted.send(true).is_err(),
                "late edit acknowledgement must lose its receiver"
            );
        }
        drop(voice);
        // RemoteVoice reads its optional configuration without creating a profile.
        assert!(!profile.exists());
    }

    #[test]
    fn clear_drops_a_pending_recognition_so_late_text_and_voice_send_cannot_complete() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::task::{Context, Poll};
        for text in ["late private transcript", "发送提示词。"] {
            let mut ptt = Ptt::new(Caps {
                version: 0x100,
                frame_size: 120,
            });
            ptt.busy = true;
            let completed = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&completed);
            let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
            let mut recognition = Some(released_job(Ok(None), async move {
                let result = receiver.await.map_err(|_| "cancelled".to_owned())?;
                count.fetch_add(1, Ordering::SeqCst);
                Ok(result)
            }));
            let mut context = Context::from_waker(futures_util::task::noop_waker_ref());
            assert!(matches!(
                recognition
                    .as_mut()
                    .unwrap()
                    .work
                    .as_mut()
                    .poll(&mut context),
                Poll::Pending
            ));
            cancel_utterance(&mut ptt, &mut recognition);
            assert!(recognition.is_none());
            assert!(!ptt.busy);
            assert!(
                sender.send(text.to_string()).is_err(),
                "the revoked utterance must have no receiver"
            );
            assert_eq!(completed.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn clear_wins_over_an_already_ready_result_without_poisoning_the_next_utterance() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for text in ["already ready transcript", "发送提示词"] {
            let mut ptt = Ptt::new(Caps {
                version: 0x100,
                frame_size: 120,
            });
            ptt.busy = true;
            let completed = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&completed);
            let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
            let mut recognition = Some(released_job(Ok(None), async move {
                let result = receiver.await.map_err(|_| "cancelled".to_owned())?;
                count.fetch_add(1, Ordering::SeqCst);
                Ok(result)
            }));
            sender.send(text.to_string()).unwrap();
            cancel_utterance(&mut ptt, &mut recognition);
            assert!(recognition.is_none());
            assert_eq!(completed.load(Ordering::SeqCst), 0);
            let next = released_job(Ok(None), async { Ok("fresh next utterance".into()) });
            assert_eq!(next.work.await.unwrap(), "fresh next utterance");
        }
    }
}
