use super::*;

#[test]
fn scan_names_distinguish_boxes_from_robots_and_generic_blufi_devices() {
    assert!(is_box_name("BUMI_CC68C724632A"));
    for wrong in ["NTXB", "BLUFI", "BUMI_632A", "BUMI_CC68C724632G"] {
        assert!(!is_box_name(wrong));
    }
}

#[test]
fn credential_limits_are_utf8_bytes_and_allow_open_networks() {
    assert!(validate_credentials(" 家庭 Wi-Fi ", "").is_ok());
    assert!(validate_credentials(&"网".repeat(11), "").is_err());
    assert!(validate_credentials("", "password").is_err());
    assert!(validate_credentials("Wi-Fi", &"x".repeat(64)).is_ok());
    assert!(validate_credentials("Wi-Fi", &"x".repeat(65)).is_err());
    assert!(validate_credentials("Wi-Fi", "x\0y").is_err());
}

#[test]
fn frames_match_blufi_mtu_with_remaining_length_and_wrapping_sequence() {
    let mut sequence = 254;
    let bytes: Vec<u8> = (0..32).collect();
    let frames = encode_frames(STA_SSID, &bytes, &mut sequence);
    assert_eq!(frames[0][..6], [0x09, 0x10, 254, 16, 32, 0]);
    assert_eq!(frames[0][6..], bytes[..14]);
    assert_eq!(frames[1][..6], [0x09, 0x10, 255, 16, 18, 0]);
    assert_eq!(frames[1][6..], bytes[14..28]);
    assert_eq!(frames[2], [0x09, 0, 0, 4, 28, 29, 30, 31]);
    assert_eq!(
        encode_frames(STA_PASSWORD, b"", &mut sequence),
        [[0x0d, 0, 1, 0]]
    );
    assert_eq!(
        encode_frames(CONNECT_AP, b"", &mut sequence),
        [[0x0c, 0, 2, 0]]
    );
}

#[test]
fn waiting_failure_and_malformed_reports_cannot_confirm_wifi() {
    let mut decoder = ReportDecoder::default();
    assert_eq!(decoder.receive(&[0x3d, 4, 0, 3, 1, 2, 0]), Ok(false));
    assert_eq!(decoder.receive(&[0x3d, 4, 1, 3, 1, 3, 0]), Ok(false));
    assert!(decoder.receive(&[0x3d, 4, 2, 3, 1, 1, 0]).is_err());
    assert!(decoder.receive(&[0x49, 4, 3, 1, 0x02]).is_err());
    assert!(decoder.receive(&[0x3d, 4, 4, 3, 1, 0]).is_err());
    assert!(decoder.receive(&[0x3d, 5, 5, 3, 1, 0, 0]).is_err());
    assert_eq!(decoder.receive(&[0x3d, 4, 6, 3, 1, 0, 0]), Ok(true));
}

#[test]
fn fragmented_report_needs_a_matching_final_frame() {
    let mut sequence = 255;
    let mut payload = [0; 18];
    payload[0] = 1;
    let frames = encode_frames(WIFI_REPORT, &payload, &mut sequence);
    let mut decoder = ReportDecoder::default();
    assert_eq!(decoder.receive(&frames[0]), Ok(false));
    let mut wrong_sequence = frames[1].clone();
    wrong_sequence[2] += 1;
    assert!(decoder.receive(&wrong_sequence).is_err());
    assert_eq!(decoder.receive(&frames[0]), Ok(false));
    assert_eq!(decoder.receive(&frames[1]), Ok(true));
}
