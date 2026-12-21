use super::{
    robot_voice_write_only, Bluetooth, Command, Connection, LocomotionMode, Ordering, Snapshot,
};

impl Bluetooth {
    pub(in crate::app::bumi) fn has_robot_link(&self) -> bool {
        self.connection.is_some()
    }

    pub(in crate::app::bumi) fn snapshot(&self) -> Snapshot {
        let locomotion_mode = self.connection.as_ref().and_then(|c| c.locomotion_mode);
        Snapshot {
            available: true,
            box_action_audio_requested: None,
            conversation_motion: None,
            guided_motion_version: Some(1),
            remote_motion_version: Some(2),
            remote_auto_route: Some(true),
            remote_menu_switch: Some(true),
            remote_classroom_keys_version: Some(1),
            remote_native_strafe: Some(true),
            remote_native_motion_version: Some(1),
            remote_lateral_mode_version: Some(1),
            remote_manual_speed_version: Some(1),
            remote_manual_speed_axes: Some(Command::REMOTE_MANUAL_AXES),
            remote_background_version: Some(1),
            remote_voice_command_version: Some(1),
            remote_classroom_voice_step_version: Some(1),
            remote_classroom_voice_status_version: Some(1),
            remote_classroom_voice_route_version: Some(2),
            remote_voice_gestures: Some(true),
            remote_voice_continue: Some(true),
            remote_voice_step_directions: Some(true),
            vision_version: Some(2),
            scene_vision_version: Some(1),
            scene_confidence_version: Some(1),
            scene_walk_path_version: Some(1),
            walk_path_reference_version: Some(1),
            automatic_walk_clearance_version: Some(1),
            walk_floor_scale_version: Some(1),
            scene_inspection_version: Some(1),
            search_view_version: Some(1),
            walk_continue_version: Some(1),
            single_frame_route_version: Some(1),
            single_frame_estimated_step_version: Some(1),
            single_frame_directions_version: Some(1),
            single_frame_pulse_directions_version: Some(1),
            single_frame_forward_count_version: Some(1),
            scene_spoken_choice: Some(true),
            classroom_pulse_version: Some(1),
            teach_version: Some(1),
            wifi_control_version: Some(1),
            wifi_history_version: Some(1),
            wifi_auto_discovery_version: Some(1),
            robot_camera_version: Some(1),
            robot_audio_version: Some(1),
            robot_voice_version: Some(1),
            robot_voice_write_only: self
                .connection
                .as_ref()
                .map(|connection| robot_voice_write_only(connection.transport_kind())),
            robot_voice_sent: None,
            firmware_update_version: Some(1),
            robot_unbind_version: Some(1),
            firmware: self.connection.as_ref().and_then(Connection::firmware),
            robot_voice_enabled: self
                .connection
                .as_ref()
                .and_then(|connection| connection.robot_voice_enabled),
            audio_files: Some(
                self.connection
                    .as_ref()
                    .map(|connection| connection.audio_files.clone())
                    .unwrap_or_default(),
            ),
            transport: self.connection.as_ref().map(Connection::transport_kind),
            wifi_ip: self.connection.as_ref().and_then(Connection::wifi_ip),
            wifi_auto_reconnect_name: self
                .wifi_reconnect
                .as_ref()
                .map(|target| target.name.clone().unwrap_or_else(|| target.ip.clone())),
            wifi_info: self.wifi_info.clone(),
            wifi_devices: self.wifi_devices.clone(),
            wifi_credentials: self.wifi_credentials.clone(),
            walk_intent_version: Some(1),
            walk_intent: None,
            vision_pose: None,
            connection_id: self.connection.as_ref().map(|c| c.id.clone()),
            devices: self
                .devices
                .iter()
                .map(|(device, _, _)| device.clone())
                .collect(),
            connected: self
                .connection
                .as_ref()
                .map(|connection| connection.device.clone()),
            battery: self
                .connection
                .as_ref()
                .and_then(|connection| connection.battery),
            status: self
                .connection
                .as_ref()
                .and_then(|connection| connection.status),
            moving: self
                .connection
                .as_ref()
                .is_some_and(|connection| connection.moving),
            walk_mode: locomotion_mode == Some(LocomotionMode::Walk),
            locomotion_mode,
            gait_confirmed: self.connection.as_ref().map(|c| c.gait_confirmed),
            teach_recording: self
                .connection
                .as_ref()
                .is_some_and(|connection| connection.teach_recording),
            teach_actions: Some(
                self.connection
                    .as_ref()
                    .map(|connection| connection.teach_actions.borrow().to_vec())
                    .unwrap_or_default(),
            ),
            listening: self
                .listener
                .as_ref()
                .is_some_and(|listener| listener.active.load(Ordering::Relaxed))
                || self.wifi_monitor.load(Ordering::Relaxed),
        }
    }
}
