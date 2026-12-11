//! Relative motion estimated from movement frames successfully written to one
//! peripheral. The BLE protocol does not return a measured heading or position.
use super::Command;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);
// RC003 and touch controls normally refresh every 100 ms. Avoid predicting
// unbounded travel if a release is lost or the machine goes to sleep.
const MAX_PREDICTION: Duration = Duration::from_millis(500);
// Bumi SDK walking axis_mappings.scalez. This is a nominal command rate.
const FULL_SCALE_YAW_RAD_PER_SEC: f64 = 1.0;

#[derive(Clone, Copy, Serialize)]
pub(super) struct CommandPose {
    pub(super) epoch: u64,
    x: f64,
    z: f64,
    yaw: f64,
    moving: bool,
}

pub(super) struct DriveEstimate {
    pose: CommandPose,
    axes: [i8; 3],
    since: Instant,
}

impl Default for DriveEstimate {
    fn default() -> Self {
        Self {
            pose: CommandPose {
                epoch: NEXT_EPOCH.fetch_add(1, Ordering::Relaxed),
                x: 0.0,
                z: 0.0,
                yaw: 0.0,
                moving: false,
            },
            axes: [0; 3],
            since: Instant::now(),
        }
    }
}

impl DriveEstimate {
    pub(super) fn sample(&self, now: Instant) -> CommandPose {
        let mut pose = self.pose;
        let elapsed = now.saturating_duration_since(self.since);
        let seconds = elapsed.min(MAX_PREDICTION).as_secs_f64();
        let [vx, vyaw, vy] = self.axes.map(f64::from);
        // Translation uses the classroom gait's nominal rates at RC003 amplitude.
        // Both control panels use the same signed BLE axes, including mixed
        // joystick translation and rotation. Local +X is left when facing +Z.
        let scale = seconds / f64::from(Command::REMOTE_AXIS_MAX);
        let forward = scale * vx * if vx < 0.0 { 0.32 } else { 0.50 };
        let side = scale * vy * 0.36;
        let turn = seconds * (vyaw / f64::from(i8::MAX)) * FULL_SCALE_YAW_RAD_PER_SEC;
        let half = turn / 2.0;
        let arc = if half.abs() > 1e-8 {
            half.sin() / half
        } else {
            1.0
        };
        let (sin, cos) = (pose.yaw + half).sin_cos();
        pose.x += arc * (sin * forward + cos * side);
        pose.z += arc * (cos * forward - sin * side);
        pose.yaw += turn;
        pose.moving = self.axes != [0; 3] && elapsed < MAX_PREDICTION;
        pose
    }

    pub(super) fn written(&mut self, frame: &[u8], now: Instant) {
        if let [0x55, 0xaa, 8, 0x13, vx, yaw, vy, 8] = frame {
            self.pose = self.sample(now);
            self.since = now;
            self.axes = [*vx as i8, *yaw as i8, *vy as i8];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{bluetooth::remote_motion_command, protocol::frame};
    use super::*;
    use crate::remote_voice::buttons::directions::Motion;

    // Feed the exact Rust output into the browser test, with a mock GATT
    // writer whose accepted movement and stop frames have known timestamps.
    #[test]
    fn wire_turn_samples_reach_the_classroom() {
        let emit = |pose: CommandPose| {
            println!("BUMI_TURN_SAMPLE {}", serde_json::to_string(&pose).unwrap());
        };
        let mut drive = DriveEstimate::default();
        let mut now = drive.since;
        emit(drive.sample(now));
        for (motion, micros, expected) in [
            (Motion::TurnLeft, 831_213, 30.0),
            (Motion::TurnRight, 1_246_821, -15.0),
        ] {
            let command = frame(remote_motion_command(motion, Command::REMOTE_AXIS_MAX)).unwrap();
            for elapsed in (0..micros).step_by(100_000) {
                drive.written(&command, now + Duration::from_micros(elapsed));
            }
            now += Duration::from_micros(micros);
            drive.written(&frame(Command::STOP).unwrap(), now);
            let pose = drive.sample(now);
            assert!((pose.yaw.to_degrees() - expected).abs() < 0.01);
            emit(pose);
        }
        let mut reconnected = DriveEstimate::default();
        reconnected.written(
            &frame(remote_motion_command(
                Motion::TurnLeft,
                Command::REMOTE_AXIS_MAX,
            ))
            .unwrap(),
            now,
        );
        emit(reconnected.sample(now + Duration::from_millis(250)));
    }

    #[test]
    fn left_and_right_use_signed_delivered_yaw_and_elapsed_time() {
        for (motion, byte, sign) in [
            (Motion::TurnLeft, 0x50, 1.0),
            (Motion::TurnRight, 0xb0, -1.0),
        ] {
            let mut estimate = DriveEstimate::default();
            let start = estimate.since;
            let command = frame(remote_motion_command(motion, Command::REMOTE_AXIS_MAX)).unwrap();
            assert_eq!(&command[4..7], &[0, byte, 0]);
            for ms in [0, 100, 210, 305, 430] {
                estimate.written(&command, start + Duration::from_millis(ms));
            }
            estimate.written(
                &frame(Command::STOP).unwrap(),
                start + Duration::from_millis(500),
            );
            let pose = estimate.sample(start + Duration::from_secs(9));
            assert_eq!((pose.x, pose.z, pose.moving), (0.0, 0.0, false));
            assert!((pose.yaw - sign * (80.0 / 127.0) * 0.5).abs() < 1e-12);
        }
    }

    #[test]
    fn touchscreen_axis_magnitude_scales_turn_and_translation_follows_new_heading() {
        let mut estimate = DriveEstimate::default();
        let start = estimate.since;
        let at = |ms| start + Duration::from_millis(ms);
        let touch = |vx, vyaw, vy| frame(Command::Move { vx, vyaw, vy }).unwrap();
        estimate.written(&touch(0, 40, 0), start);
        estimate.written(&touch(80, 0, 0), at(400));
        estimate.written(&touch(0, 0, 0), at(600));
        let pose = estimate.sample(at(900));
        let yaw = 0.4_f64 * (40.0 / 127.0);
        assert!((pose.yaw - yaw).abs() < 1e-12);
        assert!((pose.x - 0.1 * yaw.sin()).abs() < 1e-12);
        assert!((pose.z - 0.1 * yaw.cos()).abs() < 1e-12);
        estimate.written(&touch(0, -40, 0), at(900));
        let stale = estimate.sample(at(9900));
        assert!(!stale.moving);
        assert!((stale.yaw - (yaw - 0.5 * (40.0 / 127.0))).abs() < 1e-12);
    }
}
