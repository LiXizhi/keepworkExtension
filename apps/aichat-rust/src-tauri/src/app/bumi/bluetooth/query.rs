use super::error::during;
use super::super::protocol::{
    self, Reading, TeachListAssembler, VoiceControlResultAssembler, NOTIFY,
};
use super::super::{Command, TeachAction};
use btleplug::api::ValueNotification;
use futures_util::{Stream, StreamExt};
use std::time::Instant;
use tokio::sync::watch;

pub(super) const TIMED_OUT: &str = "蓝牙操作超时，请检查机器人和系统蓝牙状态。";

pub(super) async fn query_robot_voice(
    mut notifications: impl Stream<Item = ValueNotification> + Unpin,
    lifetime: &mut watch::Receiver<()>,
) -> Result<bool, String> {
    let mut assembler = VoiceControlResultAssembler::default();
    let mut saw_voice_reply = false;
    let result = during(lifetime, 5, async {
        while let Some(value) = notifications.next().await {
            if value.uuid != NOTIFY {
                continue;
            }
            saw_voice_reply |= matches!(protocol::frame_data(&value.value), Some([0x55, ..]));
            if let Some(payload) = assembler.push(&value.value, Instant::now()) {
                if let Some(enabled) = protocol::robot_voice_status(&payload?) {
                    return Ok(enabled);
                }
            }
        }
        Err("Bumi 蓝牙连接已中断。".into())
    })
    .await;
    match result {
        Err(error) if error == TIMED_OUT && saw_voice_reply =>
            Err("Bumi 的蓝牙语音回包未包含有效的开关状态。".into()),
        Err(error) if error == TIMED_OUT =>
            Err("这台 Bumi 未通过蓝牙回报语音交互状态。请在 NOETIX Run 核对语音开关和固件版本。".into()),
        other => other,
    }
}

pub(super) async fn query_reading(
    mut notifications: impl Stream<Item = ValueNotification> + Unpin,
    command: &Command,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Reading, String> {
    let mut received_notification = false;
    let mut invalid_battery = None;
    let result = during(lifetime, 4, async {
        while let Some(value) = notifications.next().await {
            if value.uuid != NOTIFY {
                continue;
            }
            received_notification = true;
            if let Some(reading) = protocol::reading(&value.value).filter(|r| r.matches(command)) {
                return Ok(reading);
            }
            if matches!(command, Command::Battery)
                && matches!(value.value.as_slice(), [0x55, 0xaa, _, 0x26, ..])
            {
                invalid_battery = Some(protocol::describe(&value.value).summary);
            }
        }
        Err("Bumi 蓝牙连接已中断。".into())
    })
    .await;
    match result {
        Err(error) if error == TIMED_OUT => {
            let query = if matches!(command, Command::Battery) {
                "电量"
            } else {
                "状态"
            };
            Err(if let Some(reason) = invalid_battery {
                format!("电量查询未取得有效读数：{reason}。")
            } else if received_notification {
                format!("已收到蓝牙通知，但 4 秒内未识别到有效的{query}回包。可开启监听后再查，查看收到的原始帧。")
            } else {
                format!("已发送{query}查询，4 秒内未收到 Bumi 的蓝牙通知。")
            })
        }
        other => other,
    }
}

pub(super) async fn query_teach_list(
    mut notifications: impl Stream<Item = ValueNotification> + Unpin,
    lifetime: &mut watch::Receiver<()>,
) -> Result<Vec<TeachAction>, String> {
    let mut received_notification = false;
    let mut received_teach_fragment = false;
    let mut assembler = TeachListAssembler::default();
    let result = during(lifetime, 6, async {
        while let Some(value) = notifications.next().await {
            if value.uuid != NOTIFY {
                continue;
            }
            received_notification = true;
            if matches!(value.value.as_slice(), [0x55, 0xaa, _, 0x23, ..]) {
                received_teach_fragment = true;
            }
            if let Some(list) = assembler.push(&value.value, Instant::now()) {
                return list;
            }
        }
        Err("Bumi 蓝牙连接已中断。".into())
    })
    .await;
    match result {
        Err(error) if error == TIMED_OUT => Err(if received_teach_fragment {
            "已收到部分示教动作列表分片，但未在 6 秒内收齐。请重试或开启蓝牙消息监听排查。".into()
        } else if received_notification {
            "已收到蓝牙通知，但 6 秒内未收到示教动作列表回包（0x23）。可开启监听查看原始帧。".into()
        } else {
            "已发送动作库查询，6 秒内未收到 Bumi 的蓝牙通知。".into()
        }),
        other => other,
    }
}
