//! Pairing and service recovery for the ATVV channel: deciding when an incomplete
//! service discovery or a GATT denial warrants another attempt on the same remote,
//! and establishing the Windows pairing a fresh remote needs before it can connect.
use super::Failure;
#[cfg(target_os = "windows")]
use super::{cancelled, operation, scan, wake, with_idle_buttons, RemoteVoice};
#[cfg(target_os = "windows")]
use btleplug::api::Peripheral as _;
use btleplug::platform::PeripheralId;
#[cfg(target_os = "windows")]
use btleplug::platform::{Adapter, Peripheral};
#[cfg(target_os = "windows")]
use std::time::Duration;
#[cfg(target_os = "windows")]
use tokio::sync::watch;
#[cfg(target_os = "windows")]
use tokio::time::{sleep, timeout};
pub(super) fn missing_atvv(discovery_confirmed: bool, previously_validated: bool) -> Failure {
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

pub(super) fn retry_after_gatt_denial(error: &mut Failure, attempted: &mut bool) -> bool {
    if !error.gatt_access_denied || *attempted {
        return false;
    }
    *attempted = true;
    error.retry = true;
    error.message = "Windows 暂时拒绝访问语音服务，正在重新打开同一遥控器的蓝牙会话。".into();
    true
}
pub(super) fn recover_missing_atvv(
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
pub(super) async fn ensure_windows_paired(
    service: &RemoteVoice,
    generation: u64,
    adapter: &Adapter,
    peripheral: &Peripheral,
    wake: &mut Option<wake::ConnectionWatch>,
    already_pairing: bool,
    cancel: &watch::Receiver<bool>,
) -> Result<(), Failure> {
    use super::super::paired::{ensure_paired, is_paired, BleAddressKind, PairOutcome};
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
