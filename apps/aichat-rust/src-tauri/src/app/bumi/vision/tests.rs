use super::*;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

#[test]
fn inspection_reports_unique_objects_independently_of_walkability() {
    let point = serde_json::json!({"x": 0.45, "y": 0.8, "confidence": 0.88});
    let mut reply = serde_json::json!({
        "robotCount": 1, "targetCount": 1, "robot": point, "target": point,
        "headingPoint": {"x": 0.5,"y": 0.6,"confidence": 0.95},
        "reason": "桌子挡住了路"
    });
    let parse = |json: &serde_json::Value| {
        let pose = parse_inspection_reply(&json.to_string()).unwrap();
        assert!(pose.scene.is_none() && !pose.detected);
        pose.inspection.unwrap()
    };
    let both = parse(&reply);
    assert!(both.robot.is_some() && both.heading_point.is_some() && both.target.is_some());
    reply["targetCount"] = 2.into();
    reply["reason"] = serde_json::Value::Null;
    let ambiguous = parse(&reply);
    assert!(ambiguous.target.is_none());
    assert!(ambiguous.reason.unwrap().contains("多个匹配目标"));
    reply["targetCount"] = 1.into();
    reply["robot"]["confidence"] = 0.7.into();
    let partial = parse(&reply);
    assert!(partial.robot.is_none() && partial.heading_point.is_none() && partial.target.is_some());
    reply["target"]["x"] = 1.1.into();
    assert!(parse(&reply).target.is_none());
}

#[test]
fn walk_path_screens_the_requested_direction_and_only_accepts_explicit_confident_clearance() {
    let mut query: LocateInput = serde_json::from_value(serde_json::json!({
        "imageDataUrl":FRAME, "walkPath":{"direction":"backward","calibratedFloor":false,"stepM":0.15}
    })).unwrap();
    assert!(query.validate().is_ok());
    let prompt = build_prompt(&query);
    assert!(
        prompt.contains("正后方") && prompt.contains("0.15米") && prompt.contains("整张相机画面")
    );
    query.walk_path.as_mut().unwrap().direction = WalkDirection::Forward;
    query.walk_path.as_mut().unwrap().calibrated_floor = true;
    assert!(
        build_prompt(&query).contains("正前方") && build_prompt(&query).contains("右侧地面俯视图")
    );
    query.target_name = Some("讲台".into());
    assert!(query.validate().is_err());
    query.target_name = None;
    query.walk_path.as_mut().unwrap().step_m = Some(0.0);
    assert!(query.validate().is_err());
    query.walk_path.as_mut().unwrap().step_m = None;
    assert!(query.validate().is_ok());
    assert!(build_prompt(&query).contains("clearDistanceM"));

    let mut result = serde_json::json!({"robotCount":1,"robot":{"x":0.4,"y":0.5,"confidence":0.9},
        "headingPoint":{"x":0.5,"y":0.5,"confidence":0.92},"clear":true,"clearConfidence":0.91});
    for (distance, allowed) in [
        (serde_json::Value::Null, false),
        (0.79.into(), false),
        (0.8.into(), true),
        (101.0.into(), false),
    ] {
        result["clearDistanceM"] = distance;
        let walk = parse_walk_path_view(&result.to_string(), false, true)
            .unwrap()
            .walk_path
            .unwrap();
        assert_eq!(walk.clear, allowed);
    }
    let parse = |data: &serde_json::Value| {
        parse_walk_path_reply(&data.to_string()).map(|p| p.walk_path.unwrap())
    };
    assert!(parse(&result).unwrap().clear);
    for clear in [serde_json::Value::Null, false.into(), "true".into()] {
        result["clear"] = clear;
        assert!(!parse(&result).unwrap().clear);
    }
    result["clear"] = true.into();
    result["clearConfidence"] = 0.55.into();
    assert!(!parse(&result).unwrap().clear);
    result["robotCount"] = 2.into();
    assert!(parse(&result).is_err());
    result["robotCount"] = 1.into();
    result["headingPoint"] = serde_json::Value::Null;
    assert!(parse(&result).is_err());
}

#[test]
fn counted_walk_in_both_views_checks_one_pulse_and_body_height() {
    for view in ["passive", "dominant"] {
        let input: LocateInput = serde_json::from_value(serde_json::json!({
            "imageDataUrl": FRAME, "searchView":view,
            "walkPath":{"direction":"forward","calibratedFloor":false}
        }))
        .unwrap();
        input.validate().unwrap();
        let prompt = build_prompt(&input);
        for concept in ["下一步", "接地点", "终点以外", "悬空", "遮挡", "0.8米"] {
            assert!(prompt.contains(concept), "{view} omitted {concept}");
        }
    }
}

#[test]
fn counted_walk_floor_dimensions_require_a_calibrated_fixed_frame() {
    let mut request = serde_json::json!({
        "imageDataUrl":FRAME, "walkPath":{"direction":"forward","calibratedFloor":true,
            "floorSizeM": {"width":3.7,"depth":2.1}}
    });
    let input =
        |value: &serde_json::Value| serde_json::from_value::<LocateInput>(value.clone()).unwrap();
    let valid = input(&request);
    valid.validate().unwrap();
    let prompt = build_prompt(&valid);
    assert!(prompt.contains("3.7") && prompt.contains("2.1"));
    request["searchView"] = "dominant".into();
    assert!(input(&request).validate().is_err());
    request.as_object_mut().unwrap().remove("searchView");
    request["walkPath"]["calibratedFloor"] = false.into();
    assert!(input(&request).validate().is_err());
    request["walkPath"]["calibratedFloor"] = true.into();
    for (axis, invalid) in [("width", 0.0), ("width", -1.0), ("depth", 1001.0)] {
        let mut invalid_size = request.clone();
        invalid_size["walkPath"]["floorSizeM"][axis] = invalid.into();
        assert!(input(&invalid_size).validate().is_err());
    }
}

#[test]
fn counted_walk_requires_confident_visible_clearance_even_when_distant_furniture_is_reported() {
    let result = serde_json::json!({
        "robotCount":1, "robot":{"x":0.4,"y":0.5,"confidence":0.9},
        "headingPoint":{"x":0.5,"y":0.5,"confidence":0.9},
        "clear":true,"clearConfidence":0.91,"clearDistanceM":1.3,
        "reason":"椅腿在右侧，通路内有约1.3米可见空地"
    });
    let parse = |data: &serde_json::Value| {
        parse_walk_path_view(&data.to_string(), false, true)
            .unwrap()
            .walk_path
            .unwrap()
    };
    assert!(parse(&result).clear);
    let mut obstacle = result.clone();
    obstacle["clear"] = false.into();
    obstacle["reason"] = "椅腿伸入了下一步的落脚位置".into();
    let blocked = parse(&obstacle);
    assert!(!blocked.clear);
    assert!(blocked.reason.unwrap().contains("椅腿"));

    for (field, value, expected_detail) in [
        ("clearDistanceM", serde_json::Value::Null, "0.8"),
        ("clearDistanceM", 0.61.into(), "0.61"),
        ("clearConfidence", 0.62.into(), "置信"),
    ] {
        let mut unclear = result.clone();
        unclear[field] = value;
        let blocked = parse(&unclear);
        assert!(!blocked.clear);
        let reason = blocked.reason.unwrap();
        assert!(reason.contains(expected_detail), "{field}: {reason}");
    }
}

#[test]
fn inspection_query_checks_target_and_coordinate_space_and_excludes_navigation() {
    for calibrated in [false, true] {
        let mut query: LocateInput = serde_json::from_value(serde_json::json!({
            "imageDataUrl":FRAME, "inspection":{"target":"穿粉色上衣的人","calibratedFloor":calibrated}
        })).unwrap();
        assert!(query.validate().is_ok());
        let prompt = build_prompt(&query);
        assert!(
            prompt.contains("穿粉色上衣的人")
                && prompt.contains(if calibrated {
                    "右侧地面俯视图"
                } else {
                    "整张相机画面"
                })
        );
        query.target_name = Some("讲台".into());
        assert!(query.validate().is_err());
        query.target_name = None;
        query.inspection.as_mut().unwrap().target.clear();
        assert!(query.validate().is_err());
    }
}

#[test]
fn dominant_view_searches_without_the_robot_body_and_passive_prompts_stay() {
    let passive: LocateInput = serde_json::from_value(serde_json::json!({
        "imageDataUrl": FRAME,
        "inspection": {"target": "垃圾桶", "calibratedFloor": false}
    }))
    .unwrap();
    let mut explicit = serde_json::json!({
        "imageDataUrl": FRAME,
        "inspection": {"target": "垃圾桶", "calibratedFloor": false},
        "searchView": "passive"
    });
    let same: LocateInput = serde_json::from_value(explicit.clone()).unwrap();
    assert_eq!(build_prompt(&passive), build_prompt(&same));
    assert!(!build_prompt(&passive).contains("主视觉"));

    explicit["searchView"] = "dominant".into();
    let dominant: LocateInput = serde_json::from_value(explicit).unwrap();
    dominant.validate().unwrap();
    let prompt = build_prompt(&dominant);
    assert!(
        prompt.contains("主视觉")
            && prompt.contains("垃圾桶")
            && prompt.contains("robotCount 固定为 0")
    );
    assert!(!prompt.contains("只标注本帧中可见的小布米"));

    let mut grid = serde_json::json!({
        "imageDataUrl": FRAME, "goalName": "讲台", "goalCell": 1, "searchView": "dominant"
    });
    assert!(serde_json::from_value::<LocateInput>(grid.clone())
        .unwrap()
        .validate()
        .is_err());
    grid["searchView"] = "overhead".into();
    assert!(serde_json::from_value::<LocateInput>(grid)
        .unwrap()
        .validate()
        .is_err());

    let mut walk = serde_json::json!({
        "imageDataUrl": FRAME,
        "searchView": "dominant",
        "walkPath": {"direction": "forward", "calibratedFloor": true, "stepM": 0.2,
            "priorAnchor": {"x": 0.4, "y": 0.8}}
    });
    let walk_input: LocateInput = serde_json::from_value(walk.clone()).unwrap();
    walk_input.validate().unwrap();
    let walk_prompt = build_prompt(&walk_input);
    assert!(
        walk_prompt.contains("主视觉")
            && walk_prompt.contains("0.400")
            && walk_prompt.contains("0.2米")
    );
    assert!(!walk_prompt.contains("观察固定摄像头"));
    walk["searchView"] = "passive".into();
    assert!(serde_json::from_value::<LocateInput>(walk)
        .unwrap()
        .validate()
        .is_err());

    let anchor = serde_json::json!({
        "robot": {"x": 0.42, "y": 0.81, "confidence": 0.9},
        "headingPoint": {"x": 0.42, "y": 0.62, "confidence": 0.88},
        "clear": true, "clearConfidence": 0.91
    });
    let parsed = parse_walk_path_view(&anchor.to_string(), true, false)
        .unwrap()
        .walk_path
        .unwrap();
    assert!(parsed.clear && (parsed.robot.y - 0.81).abs() < 1e-6);
    assert!(parse_walk_path_reply(&anchor.to_string()).is_err());

    let lost = serde_json::json!({
        "status": "lost", "turnClear": true, "confidence": 0.86, "reason": "目标不在主视觉内"
    });
    let scene = parse_scene_reply_view(&lost.to_string(), false, true, 0.75, true)
        .unwrap()
        .scene
        .unwrap();
    assert_eq!(scene.status, SceneStatus::Lost);
    assert!(scene.turn_clear && scene.robot.is_none() && scene.confidence >= 0.75);
    let ignored = parse_scene_reply_view(&lost.to_string(), false, true, 0.75, false)
        .unwrap()
        .scene
        .unwrap();
    assert!(!ignored.turn_clear && ignored.confidence == 0.0);

    let approach = serde_json::json!({
        "imageDataUrl": FRAME,
        "searchView": "dominant",
        "sceneTarget": "穿粉色上衣的人",
        "sceneScale": {"auto": true, "greetingM": 0.8, "stepM": 0.18}
    });
    let scene_prompt = build_prompt(&serde_json::from_value(approach).unwrap());
    assert!(scene_prompt.contains("主视觉") && scene_prompt.contains("status 用 lost"));
    assert!(!scene_prompt.contains("教室固定高位摄像头"));
}

#[test]
fn parses_plain_fenced_and_chinese_vlm_replies() {
    let fenced = "```json\n{\"detected\":true,\"cell\":\"C2\",\"facing\":\"right\",\"confidence\":0.92,\"reason\":\"双脚位于C2\"}\n```";
    assert_eq!(
        parse_vision_reply(fenced, 5, false).unwrap(),
        VisionPose {
            detected: true,
            cell: Some(7),
            facing: Some(1),
            confidence: 0.92,
            reason: Some("双脚位于C2".into()),
            target: None,
            ..VisionPose::default()
        }
    );

    let chinese =
        "识别结果：{\"detected\":true,\"cell\":\"a5\",\"facing\":\"上 ↑\",\"confidence\":1.4}";
    let parsed = parse_vision_reply(chinese, 5, false).unwrap();
    assert_eq!(parsed.cell, Some(20));
    assert_eq!(parsed.facing, Some(0));
    assert_eq!(parsed.confidence, 0.0);
    let unstated =
        parse_vision_reply(r#"{"cell":"C3","facing":"left","confidence":1}"#, 5, false).unwrap();
    assert!(!unstated.detected && unstated.cell.is_none());

    let missing = r#"{"detected":false,"reason":"画面中未见机器人"}"#;
    let none = parse_vision_reply(missing, 5, false).unwrap();
    assert!(!none.detected);
    assert_eq!(none.cell, None);
}

const FRAME: &str = "data:image/jpeg;base64,/9j/4AAQSkZJRg==";
const POSE: &str = r#"{"detected":true,"cell":"B3","facing":"down","confidence":0.88}"#;

#[test]
fn target_query_uses_the_selected_grid_and_only_physical_objects() {
    let legacy: LocateInput = serde_json::from_value(serde_json::json!({
        "imageDataUrl": FRAME, "goalName": "手工地点", "goalCell": 24
    }))
    .unwrap();
    assert_eq!(legacy.grid_size, 5);
    assert!(legacy.validate().is_ok());
    assert!(build_prompt(&legacy).contains("E5"));
    let mut input = LocateInput {
        target_name: Some("椅子".into()),
        grid_size: 10,
        ..legacy
    };
    assert!(input.validate().is_ok());
    let prompt = build_prompt(&input);
    assert!(prompt.contains("J10") && prompt.contains("椅子") && prompt.contains("approachCell"));
    assert!(!prompt.contains("手工地点"));
    for invalid in [0, 1, 6, 255] {
        input.grid_size = invalid;
        assert!(input.validate().is_err());
    }
    input.grid_size = 10;
    input.goal_cell = Some(100);
    assert!(input.validate().is_err());
    input.goal_cell = None;
    input.target_name = Some(" ".into());
    assert!(input.validate().is_err());
}

#[test]
fn scene_queries_require_a_single_bounded_target_and_use_floor_coordinates() {
    let base = serde_json::json!({"imageDataUrl":FRAME,"sceneTarget":"靠门的穿粉色上衣的人",
        "sceneScale":{"widthM":8.0,"heightM":6.0,"greetingM":0.8,"stepM":0.18}});
    let input: LocateInput = serde_json::from_value(base.clone()).unwrap();
    input.validate().unwrap();
    let prompt = build_prompt(&input);
    for token in [
        "右图单独归一化",
        "白色圆头",
        "胸前有橙色",
        "靠门的穿粉色",
        "rearClear",
        "turnClear",
        "横向宽8米、纵向高6米",
        "0.8米的招呼距离",
        "一次点动约0.18米",
    ] {
        assert!(prompt.contains(token));
    }
    for (key, value) in [
        ("goalCell", serde_json::json!(1)),
        ("targetName", serde_json::json!("讲台")),
        ("goalName", serde_json::json!("旧地点")),
        ("sceneTarget", serde_json::json!(" ")),
        ("sceneTarget", serde_json::json!("a".repeat(81))),
        ("sceneScale", serde_json::Value::Null),
        (
            "sceneScale",
            serde_json::json!({"widthM":0,"heightM":8,"greetingM":0.6,"stepM":0.2}),
        ),
    ] {
        let mut invalid = base.clone();
        invalid[key] = value;
        assert!(serde_json::from_value::<LocateInput>(invalid)
            .unwrap()
            .validate()
            .is_err());
    }
}

#[test]
fn scene_confidence_threshold_defaults_to_legacy_and_rejects_invalid_requests() {
    let base = serde_json::json!({"imageDataUrl":FRAME,"sceneTarget":"垃圾桶",
        "sceneScale":{"auto":true,"greetingM":0.8}});
    let legacy: LocateInput = serde_json::from_value(base.clone()).unwrap();
    assert_eq!(legacy.scene_scale.unwrap().min_confidence, 0.75);
    for (threshold, valid) in [
        (0.0, false),
        (0.009, false),
        (0.01, true),
        (0.63, true),
        (1.0, true),
        (1.01, false),
    ] {
        let mut query = base.clone();
        query["sceneScale"]["minConfidence"] = threshold.into();
        let input: LocateInput = serde_json::from_value(query).unwrap();
        assert_eq!(input.validate().is_ok(), valid);
        assert_eq!(input.scene_scale.unwrap().min_confidence, threshold);
    }
    for invalid in [serde_json::Value::Null, serde_json::json!("0.63")] {
        let mut query = base.clone();
        query["sceneScale"]["minConfidence"] = invalid;
        assert!(serde_json::from_value::<LocateInput>(query).is_err());
    }
}

#[test]
fn scene_observations_only_expose_motion_geometry_for_a_clear_unambiguous_scene() {
    let ready = serde_json::json!({
        "status":"ready", "robot":{"x":0.1,"y":0.2}, "headingPoint":{"x":0.15,"y":0.2},
        "target":{"x":0.8,"y":0.3}, "approach":{"x":0.7,"y":0.35}, "pathClear":true,
        "confidence":0.9
    });
    let parse = |json: &serde_json::Value| {
        parse_scene_reply(&json.to_string(), true, false, default_scene_confidence())
            .unwrap()
            .scene
            .unwrap()
    };
    let result = parse(&ready);
    assert_eq!(result.status, SceneStatus::Ready);
    assert!(!result.turn_clear && !result.rear_clear);
    assert_eq!(result.target.unwrap().x, 0.8);
    assert_eq!(result.approach.unwrap().x, 0.7);
    for (field, value, expected) in [
        (
            "status",
            serde_json::json!("ambiguous"),
            SceneStatus::Ambiguous,
        ),
        ("status", serde_json::json!("lost"), SceneStatus::Lost),
        (
            "robot",
            serde_json::json!({"x":1.02,"y":0.1}),
            SceneStatus::Uncertain,
        ),
        (
            "headingPoint",
            ready["robot"].clone(),
            SceneStatus::Uncertain,
        ),
        ("target", serde_json::Value::Null, SceneStatus::Uncertain),
        ("approach", serde_json::Value::Null, SceneStatus::Uncertain),
        ("confidence", serde_json::json!(0.4), SceneStatus::Uncertain),
        ("pathClear", serde_json::json!(false), SceneStatus::Blocked),
    ] {
        let mut frame = ready.clone();
        frame[field] = value;
        frame["turnClear"] = true.into();
        frame["rearClear"] = true.into();
        frame["reason"] = "椅背遮住了部分地面".into();
        let observed = parse(&frame);
        assert_eq!(observed.status, expected);
        let reason = observed.reason.unwrap();
        assert!(reason.contains("椅背遮住了部分地面"));
        let issue = match field {
            "robot" => "机器人双脚的接地点",
            "headingPoint" => "朝向点太靠近双脚",
            "target" => "目标与地面的接触点",
            "approach" => "目标旁的停靠点",
            "confidence" => "联合置信度为 0.4",
            "pathClear" => "通路未确认畅通",
            _ => "椅背遮住了部分地面",
        };
        assert!(reason.contains(issue), "{reason}");
        assert!(observed.robot.is_none() && observed.target.is_none());
        assert!(!observed.path_clear && !observed.turn_clear && !observed.rear_clear);
    }
    let mut lower_score = ready.clone();
    lower_score["confidence"] = 0.63.into();
    let at_threshold = |scene: &serde_json::Value, threshold: f64| {
        parse_scene_reply(&scene.to_string(), true, false, threshold)
            .unwrap()
            .scene
            .unwrap()
    };
    let stricter = at_threshold(&lower_score, 0.64);
    assert_eq!(stricter.status, SceneStatus::Uncertain);
    assert!(stricter.reason.unwrap().contains("至少 0.64"));
    assert_eq!(at_threshold(&lower_score, 0.63).status, SceneStatus::Ready);
    lower_score["pathClear"] = false.into();
    assert_eq!(
        at_threshold(&lower_score, 0.63).status,
        SceneStatus::Blocked
    );
    lower_score["pathClear"] = true.into();
    lower_score["status"] = "uncertain".into();
    assert_eq!(
        at_threshold(&lower_score, 0.01).status,
        SceneStatus::Uncertain
    );
    lower_score["status"] = "ready".into();
    lower_score.as_object_mut().unwrap().remove("confidence");
    assert_eq!(
        at_threshold(&lower_score, 0.01).status,
        SceneStatus::Uncertain
    );

    let mut clear_rear = ready.clone();
    clear_rear["rearClear"] = true.into();
    assert!(
        !parse_scene_reply(
            &clear_rear.to_string(),
            false,
            false,
            default_scene_confidence()
        )
        .unwrap()
        .scene
        .unwrap()
        .rear_clear
    );
    let partial = parse(
        &serde_json::json!({"status":"uncertain", "reason":"小布米背对镜头，脚尖被桌子挡住"}),
    );
    assert_eq!(partial.status, SceneStatus::Uncertain);
    assert_eq!(
        partial.reason.as_deref(),
        Some("小布米背对镜头，脚尖被桌子挡住")
    );
    assert!(!partial.path_clear && partial.heading_point.is_none());
    assert!(parse_scene_reply(POSE, false, false, default_scene_confidence()).is_err());
}

#[test]
fn auto_scene_mode_works_without_floor_dimensions_and_requires_relative_estimates() {
    let auto_req = serde_json::json!({
        "imageDataUrl": FRAME,
        "sceneTarget": "穿粉色上衣的人",
        "sceneScale": { "auto": true, "greetingM": 0.8 }
    });
    let input: LocateInput = serde_json::from_value(auto_req.clone()).unwrap();
    input.validate().unwrap();
    let prompt = build_prompt(&input);
    for token in [
        "原始教室画面",
        "白色圆头",
        "橙色弧形饰板",
        "distanceM",
        "approachDistanceM",
        "turnDeg",
        "atGreeting",
        "0.8米",
    ] {
        assert!(prompt.contains(token), "missing token {token}");
    }
    let mut bad = auto_req.clone();
    bad["sceneScale"]["greetingM"] = serde_json::json!(0);
    assert!(serde_json::from_value::<LocateInput>(bad)
        .unwrap()
        .validate()
        .is_err());

    let ready = serde_json::json!({
        "status": "ready",
        "robot": { "x": 0.25, "y": 0.7 },
        "headingPoint": { "x": 0.30, "y": 0.65 },
        "target": { "x": 0.65, "y": 0.4 },
        "approach": { "x": 0.55, "y": 0.48 },
        "distanceM": 1.8,
        "approachDistanceM": 1.0,
        "turnDeg": 24.0,
        "atGreeting": false,
        "pathClear": true,
        "rearClear": true,
        "turnClear": true,
        "confidence": 0.9
    });
    let ok = parse_scene_reply(&ready.to_string(), true, true, default_scene_confidence())
        .unwrap()
        .scene
        .unwrap();
    assert_eq!(ok.status, SceneStatus::Ready);
    assert_eq!(ok.distance_m, Some(1.8));
    assert_eq!(ok.approach_distance_m, Some(1.0));
    assert_eq!(ok.turn_deg, Some(24.0));
    assert_eq!(ok.at_greeting, Some(false));
    assert!(ok.rear_clear);

    for (metres, expected) in [(None, false), (Some(0.79), false), (Some(0.8), true)] {
        let mut frame = ready.clone();
        frame["rearClearanceM"] = serde_json::json!(metres);
        let scene = parse_scene_reply(&frame.to_string(), false, true, default_scene_confidence())
            .unwrap()
            .scene
            .unwrap();
        assert_eq!(scene.rear_clear, expected);
    }

    let mut missing_turn = ready.clone();
    missing_turn["turnDeg"] = serde_json::Value::Null;
    let downgraded = parse_scene_reply(
        &missing_turn.to_string(),
        true,
        true,
        default_scene_confidence(),
    )
    .unwrap()
    .scene
    .unwrap();
    assert_eq!(downgraded.status, SceneStatus::Uncertain);
    assert!(downgraded.distance_m.is_none());
    assert!(downgraded.turn_deg.is_none());
    assert!(downgraded.reason.unwrap().contains("转角"));
}

#[test]
fn parses_independent_target_and_approach_on_the_fine_grid() {
    let mut payload = serde_json::json!({
        "detected": false,
        "target": {"cell": "j10", "approachCell": "J9", "confidence": 0.91}
    });
    let pose = parse_vision_reply(&payload.to_string(), 10, true).unwrap();
    assert!(!pose.detected && pose.cell.is_none());
    assert_eq!(
        pose.target,
        Some(VisualTarget {
            cell: 99,
            approach_cell: 89,
            confidence: 0.91
        })
    );
    assert!(parse_vision_reply(&payload.to_string(), 5, true)
        .unwrap()
        .target
        .is_none());
    assert!(parse_vision_reply(&payload.to_string(), 10, false)
        .unwrap()
        .target
        .is_none());
    payload["detected"] = true.into();
    payload["cell"] = "A10".into();
    let pose = parse_vision_reply(&payload.to_string(), 10, true).unwrap();
    assert_eq!(pose.cell, Some(90));
    assert_eq!(pose.confidence, 0.0);
    for (cell, approach) in [
        ("J1", "A2"),
        ("J10", "J10"),
        ("J10", "I9"),
        ("J10", "A0"),
        ("K1", "J1"),
        ("A11", "A10"),
        ("A01", "A2"),
        ("Ä1", "A1"),
    ] {
        payload["target"] =
            serde_json::json!({"cell":cell, "approachCell":approach, "confidence":0.9});
        let pose = parse_vision_reply(&payload.to_string(), 10, true).unwrap();
        assert!(pose.target.is_none(), "{cell}/{approach}");
    }
    for invalid in [
        serde_json::Value::Null,
        serde_json::json!(-0.1),
        serde_json::json!(1.3),
    ] {
        payload["target"] = serde_json::json!({"cell":99, "approachCell":98, "confidence":invalid});
        assert!(parse_vision_reply(&payload.to_string(), 10, true)
            .unwrap()
            .target
            .is_none());
    }
    payload["target"] = serde_json::Value::Null;
    assert!(parse_vision_reply(&payload.to_string(), 10, true)
        .unwrap()
        .target
        .is_none());
}

#[test]
fn ipc_accepts_camera_input_but_rejects_legacy_destinations_and_credentials() {
    let request = serde_json::json!({"operation": "locateVision", "imageDataUrl": FRAME});
    assert!(serde_json::from_value::<super::super::Request>(request.clone()).is_ok());
    for field in ["endpoint", "model", "apiKey"] {
        let mut old = request.clone();
        old[field] = "legacy-setting".into();
        assert!(serde_json::from_value::<super::super::Request>(old).is_err());
    }
}

async fn gateway_response(
    status: &str,
    response: &str,
    extra: &str,
) -> (Result<VisionPose, String>, String) {
    let reply = format!("HTTP/1.1 {status}\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{response}", response.len());
    raw_gateway_response(reply, false).await
}

async fn raw_gateway_response(
    reply: String,
    keep_body_open: bool,
) -> (Result<VisionPose, String>, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (finished, client_done) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let request = read_gateway_request(&mut reader).await;
        reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        if keep_body_open {
            let _ = client_done.await;
        }
        request
    });
    let result = request_pose(
        gateway_input(),
        "fixture-user-token",
        &format!("http://{addr}/core/v0/gpt/chat"),
    )
    .await;
    let _ = finished.send(());
    (result, server.await.unwrap())
}

async fn read_gateway_request(reader: &mut BufReader<TcpStream>) -> String {
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(reader.read_line(&mut headers).await.unwrap() > 0);
    }
    let len: usize = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    let mut payload = vec![0; len];
    reader.read_exact(&mut payload).await.unwrap();
    headers + &String::from_utf8(payload).unwrap()
}

fn gateway_input() -> LocateInput {
    LocateInput {
        image_data_url: FRAME.into(),
        goal_name: Some("讲台".into()),
        goal_cell: Some(2),
        target_name: Some("椅子".into()),
        grid_size: 10,
        scene_target: None,
        scene_scale: None,
        inspection: None,
        walk_path: None,
        search_view: None,
        walk_continue: None,
        single_frame_route: None,
    }
}

#[test]
fn only_motion_observations_receive_the_longer_transport_deadline() {
    let input = |fields: serde_json::Value| {
        let mut fields = fields;
        fields["imageDataUrl"] = FRAME.into();
        let request: LocateInput = serde_json::from_value(fields).unwrap();
        request.validate().unwrap();
        request
    };
    let inspect =
        input(serde_json::json!({"inspection":{"target":"讲台","calibratedFloor":false}}));
    let approach =
        input(serde_json::json!({"sceneTarget":"讲台","sceneScale":{"auto":true,"greetingM":0.8}}));
    let walk = input(
        serde_json::json!({"walkPath":{"direction":"forward","calibratedFloor":false,"stepM":0.1}}),
    );
    for read_only in [gateway_input(), inspect] {
        assert_eq!(read_only.request_timeout(), Duration::from_secs(15));
    }
    for motion in [approach, walk] {
        assert_eq!(motion.request_timeout(), Duration::from_secs(20));
    }
}

#[tokio::test]
async fn successive_observations_reuse_the_socket_with_the_current_login() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/core/v0/gpt/chat", listener.local_addr().unwrap());
    let server = async {
        let (socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(socket);
        let event = format!(
            "data: {}\n\n",
            serde_json::json!({"result": POSE, "is_end": true})
        );
        let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{event}", event.len());
        for token in ["fixture-first", "fixture-second"] {
            let request = read_gateway_request(&mut reader).await;
            let auth = format!("authorization: Bearer {token}");
            assert!(request.lines().any(|line| line.eq_ignore_ascii_case(&auth)));
            reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
        }
    };
    let client = async {
        for token in ["fixture-first", "fixture-second"] {
            assert!(
                request_pose(gateway_input(), token, &url)
                    .await
                    .unwrap()
                    .detected
            );
        }
    };
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(server, client)
    })
    .await
    .expect("both observations should complete on one connection");
}

#[tokio::test]
async fn returns_a_complete_sse_result_while_the_gateway_keeps_the_body_open() {
    let event = format!(
        "data: {}\r\n\r\n",
        serde_json::json!({"result": POSE, "is_end": true})
    );
    // Withhold the final zero-length HTTP chunk until the client has returned.
    let open = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{event}\r\n", event.len());
    let (pose, _) = tokio::time::timeout(Duration::from_secs(3), raw_gateway_response(open, true))
        .await
        .expect("a terminal SSE event must not wait for HTTP EOF");
    assert!(pose.unwrap().detected);
}

#[tokio::test]
async fn sends_marked_frame_with_keepwork_auth_and_reads_keepwork_stream() {
    let model_output = r#"{"detected":true,"cell":"A10","facing":"down","confidence":0.88,"target":{"cell":"J10","approachCell":"I10","confidence":0.91}}"#;
    let first = serde_json::json!({"result": &model_output[..15]});
    let second = serde_json::json!({"result": &model_output[15..], "is_end": true});
    let (result, request) = gateway_response(
        "200 OK",
        &format!("data: {first}\r\n\r\ndata: {second}\r\n\r\n"),
        "",
    )
    .await;
    let result = result.unwrap();
    let serialized = serde_json::to_value(&result).unwrap();
    assert!(serialized["timingMs"]["headers"].is_u64());
    assert!(serialized["timingMs"]["body"].is_u64());
    assert_eq!(result.cell, Some(90));
    assert_eq!(result.facing, Some(2));
    assert_eq!(result.target.unwrap().approach_cell, 98);
    let (headers, body) = request.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with("POST /core/v0/gpt/chat "));
    assert!(headers
        .to_lowercase()
        .contains("authorization: bearer fixture-user-token"));
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["model"], "keepwork-pro");
    assert_eq!(body["stream"], true);
    assert_eq!(body["messages"][0]["content"][1]["image_url"]["url"], FRAME);
    let prompt = body["messages"][0]["content"][0]["text"].as_str().unwrap();
    assert!(prompt.contains("J10") && prompt.contains("椅子"));
}

#[tokio::test]
async fn distinguishes_missing_headers_from_an_interrupted_visual_result() {
    let truncated = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 256\r\n\r\ndata: partial-response-secret";
    for (reply, stage) in [
        ("", "向 Keepwork 发送视觉定位请求或等待响应头失败"),
        (truncated, "接收 Keepwork 视觉定位结果失败"),
    ] {
        let (result, _) = raw_gateway_response(reply.to_owned(), false).await;
        let error = result.unwrap_err();
        assert!(error.starts_with(stage), "{error}");
        for private in ["fixture-user-token", FRAME, "partial-response-secret"] {
            assert!(!error.contains(private), "{error}");
        }
    }
}

#[tokio::test]
async fn reports_auth_errors_and_redirects_without_echoing_gateway_data() {
    let (unauthorized, _) = gateway_response("401 Unauthorized", "fixture-user-token", "").await;
    assert!(unauthorized.unwrap_err().contains("重新登录"));
    let (forbidden, _) = gateway_response("403 Forbidden", "fixture-user-token", "").await;
    assert!(forbidden.unwrap_err().contains("权限"));
    let (redirect, _) = gateway_response(
        "307 Temporary Redirect",
        "fixture-user-token",
        "Location: http://127.0.0.1:1/untrusted\r\n",
    )
    .await;
    assert_eq!(
        redirect.unwrap_err(),
        "Keepwork 视觉定位请求失败（HTTP 307）。"
    );
}
