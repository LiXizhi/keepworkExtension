//! Bumi's local Wi-Fi OTA protocol (NOETIX Run 3.2.2). The robot selects,
//! downloads and installs its own firmware. Never accept an image URL or bytes.
use serde::Serialize;
use serde_json::Value;

pub(super) const BUSY: &str = "Bumi 正在更新固件，请保持供电和网络连接，暂停操作机器人。";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Phase {
    #[default]
    Idle,
    Requested,
    Downloading,
    Downloaded,
    Installing,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct State {
    pub revision: u64,
    pub current_version: Option<String>,
    pub server_version: Option<String>,
    pub has_update: Option<bool>,
    pub description: String,
    pub phase: Phase,
    pub progress: Option<u8>,
}

fn version(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty() && text.len() <= 64 && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

impl State {
    pub fn from_hello(data: &Value) -> Self {
        // Whitelist only display fields. The enclosing hello also includes a device key.
        if data
            .pointer("/connect_resp/status")
            .is_some_and(|v| v.as_i64() != Some(0))
        {
            return Self::default();
        }
        let ota = &data["ota"];
        Self {
            current_version: version(&ota["current_version"])
                .or_else(|| version(&data["robot_info"]["softwareversion"])),
            server_version: version(&ota["server_version"]),
            has_update: ota["has_update"].as_bool(),
            description: ota["description"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .chars()
                .take(2048)
                .collect(),
            ..Self::default()
        }
    }

    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Requested | Phase::Downloading | Phase::Downloaded | Phase::Installing
        )
    }

    pub fn check_offer(&self, current: &str, target: &str) -> Result<(), String> {
        if self.phase != Phase::Idle
            || self.has_update != Some(true)
            || current == target
            || self.current_version.as_deref() != Some(current)
            || self.server_version.as_deref() != Some(target)
        {
            return Err("固件更新信息已变化或无法核实，请重新检查版本。".into());
        }
        Ok(())
    }

    pub fn begin(&mut self, current: &str, target: &str) -> Result<(), String> {
        self.check_offer(current, target)?;
        self.revision += 1;
        self.phase = Phase::Requested;
        self.progress = None;
        Ok(())
    }

    pub fn report(&mut self, phase: Phase, progress: Option<u8>) {
        // Idle, a stale download percentage, or silence cannot settle a write.
        if phase == Phase::Idle || matches!(self.phase, Phase::Succeeded | Phase::Failed) {
            return;
        }
        self.revision += 1;
        self.phase = phase;
        self.progress = progress;
    }
}

pub(super) fn report(data: &Value) -> Option<(Phase, Option<u8>)> {
    // NBOTAReportStatus accepts the numeric codes and their enum names.
    let status = &data["status"];
    let phase = match (status.as_i64(), status.as_str()) {
        (Some(-1), _) | (_, Some("FAILED")) => Phase::Failed,
        (Some(0), _) | (_, Some("IDLE")) => Phase::Idle,
        (Some(1), _) | (_, Some("DOWNLOADING")) => Phase::Downloading,
        (Some(2), _) | (_, Some("DOWNLOADED")) => Phase::Downloaded,
        (Some(3), _) | (_, Some("INSTALLING")) => Phase::Installing,
        (Some(4), _) | (_, Some("SUCCESS")) => Phase::Succeeded,
        _ => return None,
    };
    let progress = data["progress"]
        .as_f64()
        .filter(|p| (0.0..=100.0).contains(p))
        .map(|p| p.floor() as u8);
    Some((phase, progress))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn firmware_uses_explicit_offers_and_only_exports_display_fields() {
        let mut hello = json!({"robot_info":{"softwareversion":"3.1","key":"private"},
            "ota":{"server_version":"3.2","description":"new features"}});
        let mut state = State::from_hello(&hello);
        assert!(!serde_json::to_string(&state).unwrap().contains("private"));
        assert_eq!(state.current_version.as_deref(), Some("3.1"));
        assert!(state.begin("3.1", "3.2").is_err());
        hello["ota"]["has_update"] = json!(true);
        let mut state = State::from_hello(&hello);
        assert!(state.begin("3.1", "other").is_err());
        state.begin("3.1", "3.2").unwrap();
        assert!(state.begin("3.1", "3.2").is_err());
        state.report(Phase::Idle, None);
        assert!(state.busy());
        state.report(Phase::Installing, Some(100));
        assert!(state.busy());
        state.report(Phase::Failed, None);
        state.report(Phase::Succeeded, Some(100));
        assert_eq!(state.phase, Phase::Failed);
        assert!(state.begin("3.1", "3.2").is_err());
    }

    #[test]
    fn firmware_reports_accept_known_codes_and_ignore_invalid_progress() {
        for (code, phase) in [
            (-1, Phase::Failed),
            (0, Phase::Idle),
            (1, Phase::Downloading),
            (2, Phase::Downloaded),
            (3, Phase::Installing),
            (4, Phase::Succeeded),
        ] {
            assert_eq!(
                report(&json!({"status":code,"progress":37.8})),
                Some((phase, Some(37)))
            );
        }
        assert_eq!(
            report(&json!({"status":"FAILED","progress":101})),
            Some((Phase::Failed, None))
        );
        assert_eq!(report(&json!({"status":5,"progress":100})), None);
    }
}
