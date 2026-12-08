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
use std::sync::atomic::{AtomicBool, Ordering};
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
#[path = "ble_discovery.rs"]
mod discovery;
#[path = "ble_wake.rs"]
mod wake;
use discovery::{merge_discovered_devices, remote_name, requested_id, unique};
use wake::{next_short_links, retry_wake_restore, stale_pairing, with_idle_buttons, StalePairing, STALE_PAIRING_HINT, STALE_PAIRING_REPAIR};

pub(super) const BLUETOOTH_OFF: &str = "没有已开启的 BLE 蓝牙适配器，请开启系统蓝牙后重试。";
pub(super) const NO_ADAPTER: &str = "没有可用的 BLE 蓝牙适配器，请开启蓝牙后重试。";
/// A paired remote that drops every link before its first exchange completes usually
/// holds a stale pairing; re-pairing it is the only remedy. After a few such links the
/// guidance names it, after a few more the pairing is removed so pairing mode can
/// establish a fresh one — the same thing the user would otherwise do in Settings.
const STALE_PAIRING: &str = "遥控器每次连接后立刻断开，无法建立语音通道。请靠近电脑；若仍如此，将自动清除失效的配对并重新配对。";
const STALE_PAIRING_CLEARED: &str = "已清除失效的遥控器配对信息。现在同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式，正在自动重新配对。";
const WAKE_RESTORE_ATTEMPTS: usize = 3;
const WAKE_RESTORE_DELAY: Duration = Duration::from_millis(200);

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
    gatt_access_denied: bool,
    unreachable: bool,
    state: Option<&'static str>,
}
impl Failure {
    fn temporary(message: &str) -> Self {
        Self {
            message: message.into(),
            retry: true,
            devices: None,
            incomplete_atvv: false,
            gatt_access_denied: false,
            unreachable: false,
            state: None,
        }
    }
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn unreachable(message: &str) -> Self {
        Self {
            unreachable: true,
            ..Self::temporary(message)
        }
    }
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn pairing(message: &str) -> Self {
        Self {
            state: Some("pairing"),
            ..Self::temporary(message)
        }
    }
    fn permanent(message: &str) -> Self {
        Self {
            message: message.into(),
            retry: false,
            devices: None,
            incomplete_atvv: false,
            gatt_access_denied: false,
            unreachable: false,
            state: None,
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
            paired: None,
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
            gatt_access_denied: false,
            unreachable: false,
            state: None,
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
                if requested.is_some() {
                    break found;
                }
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
        let scanned = describe(peripherals, cancel).await?;
        #[cfg(target_os = "windows")]
        {
            let paired = super::paired::paired_devices().await;
            Ok(merge_discovered_devices(paired, scanned))
        }
        #[cfg(not(target_os = "windows"))]
        {
            Ok(scanned)
        }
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
        #[cfg(target_os = "windows")]
        {
            let paired = super::paired::paired_devices().await;
            if paired.len() > 1 {
                return Err(Failure {
                    message: "发现多个遥控器，请选择要使用的设备。".into(),
                    retry: false,
                    devices: Some(paired),
                    incomplete_atvv: false,
                    gatt_access_denied: false,
                    unreachable: false,
                    state: None,
                });
            }
            if let Some(device) = paired.into_iter().next() {
                if let Ok(id) = requested_id(&device.id) {
                    return operation(cancel, adapter.add_peripheral(&id), 10).await;
                }
            }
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
    let mut discovery_target = None;
    let mut gatt_reset_attempted = false;
    let mut refresh_gatt = false;
    let mut timings = ConnectTimings::default();
    let mut unpair_attempted = false;
    let mut pairing_mode = false;
    let mut cached_adapter: Option<Adapter> = None;
    let mut wake: Option<wake::ConnectionWatch> = None;
    while service.current(generation) {
        if !pairing_mode {
            service.update(generation, "scanning", "", None);
        }
        let attempt = async {
            let adapter = match cached_adapter.take() {
                Some(adapter)
                    if matches!(
                        with_idle_buttons(
                            service,
                            generation,
                            operation(&cancel, adapter.adapter_state(), 5),
                        )
                        .await,
                        Ok(CentralState::PoweredOn)
                    ) =>
                {
                    adapter
                }
                _ => with_idle_buttons(service, generation, powered_adapter(&cancel)).await?,
            };
            cached_adapter = Some(adapter.clone());
            let discovered = Instant::now();
            let peripheral = with_idle_buttons(
                service,
                generation,
                discover(
                    &adapter,
                    requested
                        .as_ref()
                        .or(retry_target.as_ref())
                        .or(discovery_target.as_ref()),
                    &cancel,
                ),
            )
            .await?;
            timings.discover = discovered.elapsed();
            if !pairing_mode {
                service.update(
                    generation,
                    "connecting",
                    "",
                    Some(peripheral.id().to_string()),
                );
            }
            #[cfg(target_os = "windows")]
            {
                let paired = Instant::now();
                ensure_windows_paired(
                    service,
                    generation,
                    &adapter,
                    &peripheral,
                    &mut wake,
                    pairing_mode,
                    &cancel,
                )
                .await?;
                timings.paired = Some(paired.elapsed());
                if pairing_mode {
                    pairing_mode = false;
                    service.update(
                        generation,
                        "connecting",
                        "",
                        Some(peripheral.id().to_string()),
                    );
                }
            }
            if wake.is_none() {
                wake = wake::ConnectionWatch::new(Some(&peripheral.id())).await;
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
                &mut wake,
                std::mem::take(&mut refresh_gatt),
            )
            .await;
            if let Err(error) = &mut result {
                if retry_after_gatt_denial(error, &mut gatt_reset_attempted) {
                    refresh_gatt = true;
                    // Allow the one session reset even after a transient startup retry.
                    if initial_retries == Some(0) {
                        initial_retries = Some(1);
                    }
                    discovery_target = Some(peripheral.id());
                    if let Some(mut watch) = wake.take() {
                        watch.close();
                    }
                }
                recover_missing_atvv(error, peripheral.id(), &mut retry_target);
                if error.incomplete_atvv {
                    discovery_target = Some(peripheral.id());
                }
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
        let discovery_retry = match attempt {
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
                let next_state = error.state.unwrap_or("reconnecting");
                pairing_mode = next_state == "pairing";
                service.update(generation, next_state, &error.message, None);
                error.incomplete_atvv
            }
        };
        // Wait out the backoff, unless the OS connects the remote first.
        #[cfg(target_os = "windows")]
        let watch_wake = !discovery_retry || !wake.as_ref().is_some_and(|watch| watch.connected());
        #[cfg(not(target_os = "windows"))]
        let watch_wake = {
            let _ = discovery_retry;
            true
        };
        let mut stop = cancel.clone();
        let backoff = with_idle_buttons(service, generation, sleep(Duration::from_secs(delay)));
        tokio::pin!(backoff);
        let mut stopped = false;
        loop {
            tokio::select! {
                biased;
                _ = cancelled(&mut stop) => { stopped = true; break; }
                _ = wake::wait_connected(&mut wake), if watch_wake => break,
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

// Desktop focus changes invalidate editor and pet ownership. A robot press has
// its own capture lifetime and checks the same live owner again at delivery.
fn follows_desktop_focus(target: &VoiceTarget, job: Option<&Recognition>) -> bool {
    match job {
        Some(job) => job.bumi.is_none(),
        None => matches!(target, VoiceTarget::Desktop),
    }
}

async fn desktop_owner_changed(
    changes: &mut watch::Receiver<super::MainWindowVoiceState>,
    follows_desktop: impl Fn() -> bool,
) -> Result<(), watch::error::RecvError> {
    loop {
        changes.changed().await?;
        if follows_desktop() {
            return Ok(());
        }
    }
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
        Edge::Up(Release::Tap) => {
            // The down edge already interrupted playback. Discard the short
            // capture, including any ready ASR result, and consume its release.
            cancel_utterance(ptt, recognition);
            ptt.control(data)?;
            return Ok(vec![Action::State("ready")]);
        }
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

fn missing_atvv(discovery_confirmed: bool, previously_validated: bool) -> Failure {
    if !discovery_confirmed || previously_validated {
        let mut failure = Failure::temporary("暂未读取到完整语音服务，请按键唤醒遥控器后重试。");
        failure.incomplete_atvv = cfg!(target_os = "windows");
        failure
    } else {
        let mut failure = Failure::permanent("未发现本客户端支持的完整语音服务。请断开电视或其他遥控软件、唤醒遥控器后重试；仍失败时，请提供电池仓型号和下方蓝牙服务诊断。");
        failure.incomplete_atvv = true;
        failure
    }
}

fn retry_after_gatt_denial(error: &mut Failure, attempted: &mut bool) -> bool {
    if !error.gatt_access_denied || *attempted {
        return false;
    }
    *attempted = true;
    error.retry = true;
    error.message = "Windows 暂时拒绝访问语音服务，正在重新打开同一遥控器的蓝牙会话。".into();
    true
}
fn recover_missing_atvv(
    error: &mut Failure,
    device: PeripheralId,
    retry_target: &mut Option<PeripheralId>,
) {
    if error.incomplete_atvv && !error.retry && retry_target.is_none() {
        *retry_target = Some(device);
        error.retry = true;
        error.message = "遥控器语音服务尚未完整发现，正在对同一设备重新连接一次。".into();
    }
}

#[cfg(target_os = "windows")]
fn pairing_diagnostic(device_id: &str, seen_adv: bool, detail: &str) -> String {
    format!(
        "{} {} / {} / {}\n设备 ID：{device_id}\n配对前主动扫描收到广播：{}\nWindows 配对结果：{detail}",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        if seen_adv { "是" } else { "否" },
    )
}

#[cfg(target_os = "windows")]
async fn ensure_windows_paired(
    service: &RemoteVoice,
    generation: u64,
    adapter: &Adapter,
    peripheral: &Peripheral,
    wake: &mut Option<wake::ConnectionWatch>,
    already_pairing: bool,
    cancel: &watch::Receiver<bool>,
) -> Result<(), Failure> {
    use super::paired::{ensure_paired, is_paired, BleAddressKind, PairOutcome};
    use btleplug::api::AddressType;

    let device_id = peripheral.id();
    let device_label = device_id.to_string();
    let bytes = peripheral.address().into_inner();
    let address = u64::from_be_bytes([
        0, 0, bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5],
    ]);

    // Fast path: already paired in Windows AEP inventory — no scan or WinRT
    // BluetoothLEDevice handle needed.
    if matches!(
        with_idle_buttons(service, generation, is_paired(address)).await,
        Ok(true)
    ) {
        return Ok(());
    }

    // Release any open ConnectionWatch BluetoothLEDevice handle before pairing so
    // Windows does not pin a stale unpairable device instance.
    if let Some(mut watch) = wake.take() {
        watch.close();
    }

    if !already_pairing {
        service.update(
            generation,
            "pairing",
            "遥控器尚未完成配对：请同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式，正在自动配对…",
            Some(device_label.clone()),
        );
    }

    // Actively scan for the target's pairing advertisement so Windows' BLE stack
    // refreshes its advertisement cache and exposes its Public/Random address type.
    // Stop scanning before starting PairAsync so the radio does not contend.
    let scanned = with_idle_buttons(
        service,
        generation,
        scan(adapter, Some(&device_id), cancel),
    )
    .await
    .unwrap_or_default();
    let mut address_kind = None;
    let seen_adv = !scanned.is_empty();
    if let Some(found) = scanned.into_iter().next() {
        if let Ok(Some(props)) = operation(cancel, found.properties(), 2).await {
            address_kind = match props.address_type {
                Some(AddressType::Public) => Some(BleAddressKind::Public),
                Some(AddressType::Random) => Some(BleAddressKind::Random),
                None => None,
            };
        }
    }

    let mut stop = cancel.clone();
    let outcome = with_idle_buttons(service, generation, async {
        tokio::select! {
            biased;
            _ = cancelled(&mut stop) => Err(Failure::permanent("已停止。")),
            result = timeout(Duration::from_secs(15), ensure_paired(address, address_kind)) => match result {
                Ok(Ok(outcome)) => Ok(outcome),
                Ok(Err(message)) => {
                    eprintln!("[remote-voice] windows pair error ({device_label}): {message}");
                    service.set_diagnostic(generation, pairing_diagnostic(&device_label, seen_adv, &message));
                    Err(Failure::pairing(&message))
                }
                Err(_) => {
                    let detail = "PairAsync timed out after 15s (cancelled)";
                    eprintln!("[remote-voice] windows pair timeout ({device_label}): {detail}");
                    service.set_diagnostic(generation, pairing_diagnostic(&device_label, seen_adv, detail));
                    Err(Failure::pairing("蓝牙配对超时。请同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式后重试。"))
                }
            }
        }
    })
    .await?;

    match outcome {
        PairOutcome::AlreadyPaired => Ok(()),
        PairOutcome::NewlyPaired => {
            eprintln!("[remote-voice] windows pair succeeded ({device_label})");
            with_idle_buttons(service, generation, sleep(Duration::from_millis(400))).await;
            Ok(())
        }
        PairOutcome::AccessDenied { detail } => {
            eprintln!("[remote-voice] windows pair denied ({device_label}): {detail}");
            service.set_diagnostic(generation, pairing_diagnostic(&device_label, seen_adv, &detail));
            Err(Failure::permanent(
                "系统拒绝蓝牙配对，请检查 Keepwork 蓝牙权限后重试。",
            ))
        }
        PairOutcome::Busy { detail } => {
            eprintln!("[remote-voice] windows pair busy ({device_label}): {detail}");
            service.set_diagnostic(generation, pairing_diagnostic(&device_label, seen_adv, &detail));
            Err(Failure::pairing("系统蓝牙正在进行配对，请稍候片刻…"))
        }
        PairOutcome::Rejected { detail } => {
            eprintln!("[remote-voice] windows pair rejected ({device_label}): {detail}");
            service.set_diagnostic(generation, pairing_diagnostic(&device_label, seen_adv, &detail));
            Err(Failure::pairing(
                "遥控器拒绝了配对，可能仍绑定在电视或其他设备上。请同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式；如仍失败，请在系统蓝牙设置中先删除该设备。",
            ))
        }
        PairOutcome::NeedsPairingMode { detail } => {
            eprintln!("[remote-voice] windows pair waiting ({device_label}): {detail}");
            service.set_diagnostic(generation, pairing_diagnostic(&device_label, seen_adv, &detail));
            Err(Failure::pairing(
                "遥控器尚未完成配对：请同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式，正在自动配对…",
            ))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn connection(
    service: &RemoteVoice,
    generation: u64,
    adapter: &Adapter,
    peripheral: &Peripheral,
    cancel: &watch::Receiver<bool>,
    initial_retries: &mut Option<u8>,
    timings: &mut ConnectTimings,
    unpair_attempted: &mut bool,
    wake: &mut Option<wake::ConnectionWatch>,
    #[cfg_attr(not(target_os = "windows"), allow(unused_variables))] refresh_gatt: bool,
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
        (peripheral.services(), peripheral.characteristics(), None::<String>)
    };
    #[cfg(target_os = "windows")]
    let (mut windows_session, services, chars, note, discovery_confirmed) = {
        let opened = with_idle_buttons(
            service,
            generation,
            within(cancel, 25, session::open(wake::address(&device_id), refresh_gatt)),
        )
        .await?;
        timings.connect = opened.open;
        timings.services = opened.discovery;
        timings.refresh = opened.refresh;
        (
            opened.session,
            opened.services,
            opened.chars,
            opened.note,
            opened.discovery_confirmed,
        )
    };
    #[cfg(not(target_os = "windows"))]
    let discovery_confirmed = !chars.is_empty();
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
        missing_atvv(discovery_confirmed, known)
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
    let mut needs_stale_unpair = false;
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
            // Subscribe serially: BLE ATT permits only one outstanding GATT request
            // per ACL link, and concurrent CCCD writes during Windows link bring-up
            // can trigger Unreachable / ProtocolError while SMP/HOGP settles.
            transport.subscribe(&control, cancel).await?;
            transport.subscribe(&audio, cancel).await?;
            write(&transport, &tx, GET_CAPS, cancel).await
        };
        let setup_mode = *service.demo_mode.borrow();
        let mut stop = cancel.clone();
        let negotiated = Instant::now();
        // negotiate can receive the first physical press before GET_CAPS finishes.
        let follows_desktop = AtomicBool::new(true);
        let negotiation = tokio::select! {
            biased;
            _ = cancelled(&mut stop) => return Ok(()),
            changed = desktop_owner_changed(&mut main_window_changes, || follows_desktop.load(Ordering::Relaxed)) => {
                if changed.is_err() { return Ok(()); }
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
                follows_desktop.store(follows_desktop_focus(&voice_target, None), Ordering::Relaxed);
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
                    let elapsed = negotiated.elapsed();
                    timings.negotiate = elapsed;
                    let still_connected = transport.is_connected(cancel).await.unwrap_or(false);
                    // Only genuine short link drops count toward stale-pairing recovery.
                    // Transient failures while the link is still connected (e.g. SMP/HOGP
                    // settle right after wake) must never wipe a valid system bond.
                    short_links = next_short_links(short_links, elapsed, error.unreachable, still_connected);
                    if stale_pairing(short_links, *unpair_attempted) == StalePairing::Repair {
                        needs_stale_unpair = true;
                        return Err(Failure::pairing(STALE_PAIRING));
                    }
                    let message = match stale_pairing(short_links, *unpair_attempted) {
                        StalePairing::No => error.message.clone(),
                        _ => STALE_PAIRING.to_owned(),
                    };
                    eprintln!("[remote-voice] handshake failed after {} ms (link {}, unreachable {}, short_links {}): {}",
                        elapsed.as_millis(), still_connected, error.unreachable, short_links, message);
                    service.update(generation, "reconnecting", &message, None);
                    if still_connected {
                        with_idle_buttons(service, generation, sleep(Duration::from_millis(250))).await;
                    }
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
    service.complete_connection(generation, &voice_source, startup_target.is_none());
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
        let follows_desktop = follows_desktop_focus(&voice_target, recognition.as_ref());
        tokio::select! {
            biased;
            _=cancelled(&mut stop)=>return Ok(()),
            _=demo_changes.changed()=>continue,
            _=key_changes.changed()=>continue,
            changed=desktop_owner_changed(&mut main_window_changes, || follows_desktop)=>{
                if changed.is_err() { return Ok(()); }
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
                    // The key that woke the remote can expire while GATT restores
                    // its subscriptions. Keep processing Home and Clear while waiting.
                    let restored = with_idle_buttons(service, generation, async {
                        retry_wake_restore(
                            cancel,
                            WAKE_RESTORE_ATTEMPTS,
                            WAKE_RESTORE_DELAY,
                            || async {
                                transport.subscribe(&control, cancel).await.is_ok()
                                    && transport.subscribe(&audio, cancel).await.is_ok()
                            },
                            || async { transport.is_connected(cancel).await.unwrap_or(false) },
                        )
                        .await
                    }).await;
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
            if job.bumi.is_none() && service.robot_voice_commands() && bumi_robot_is_connected() {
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
            if !service.input_target_current(generation, owner) || (job.bumi.is_none() && service.robot_voice_commands() && bumi_robot_is_connected()) {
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
    drop(transport);
    #[cfg(target_os = "windows")]
    drop(windows_session);
    if needs_stale_unpair {
        // Release every BluetoothLEDevice handle before asking Windows to unpair.
        if let Some(mut watch) = wake.take() {
            watch.close();
        }
        *unpair_attempted = true;
        let message = match unpair_stale(&device_id).await {
            Ok(()) => STALE_PAIRING_CLEARED.to_owned(),
            Err(reason) if reason.is_empty() => STALE_PAIRING.to_owned(),
            Err(reason) => format!("{STALE_PAIRING}（{reason}）"),
        };
        eprintln!("[remote-voice] stale pairing removed: {message}");
        return Err(Failure::pairing(&message));
    }
    result
}

#[cfg(test)]
#[path = "ble_startup_tests.rs"]
mod startup_tests;

#[cfg(test)]
#[path = "ble_gesture_tests.rs"]
mod gesture_tests;

#[cfg(test)]
#[path = "ble_tests.rs"]
mod tests;
