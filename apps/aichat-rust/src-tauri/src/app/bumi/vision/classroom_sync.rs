//! Read-only localization for synchronizing a fixed camera and the virtual classroom.

use super::{
    current_login, inspection_markers, read_markers_json, request_frame_markers,
    validate_image_data_url, Inspection, CHAT_URL, READ_ONLY_TIMEOUT,
};
use tauri::AppHandle;
use tokio::sync::watch;

pub(in super::super) async fn locate_classroom_robot(
    app: &AppHandle,
    image: &str,
    mut lifetime: watch::Receiver<()>,
) -> Result<Inspection, String> {
    validate_image_data_url(image)?;
    const PROMPT: &str =
        "只观察照片中真实的小布米双足机器人（白色圆头、胸前橙色饰板）。忽略屏幕、海报和倒影。\
        返回 JSON。robotCount 是可见真机数量，robot 是双脚与地面接触点的中心，\
        headingPoint 是从双脚沿胸口和脚尖的真实正前方向前延伸的可见地面点。\
        前后不清时 headingPoint 为 null。多个匹配或位置不清时 robot 为 null。\
        坐标按整张照片归一化，原点左上，x向右、y向下。每个点格式为 {x,y,confidence}，\
        所有数值在 0 到 1 之间。reason 可简要说明遮挡或歧义。";
    tokio::select! {
        biased;
        _ = lifetime.changed() => Err("虚拟教室已关闭。".into()),
        result = async {
            let token = current_login(app).await?;
            let (text, _) = request_frame_markers(image, None, PROMPT, &token, CHAT_URL, READ_ONLY_TIMEOUT, 256).await?;
            Ok(inspection_markers(&read_markers_json(&text)?))
        } => result,
    }
}

#[cfg(test)]
mod tests {
    use super::inspection_markers;

    #[test]
    fn sync_requires_a_single_robot_with_a_confident_visible_heading() {
        let feet = serde_json::json!({"x": 0.6, "y": 0.8, "confidence": 0.95});
        let mut markers = serde_json::json!({
            "robotCount": 2, "robot": feet,
            "headingPoint": {"x": 0.6, "y": 0.5, "confidence": 0.9}
        });
        let ambiguous = inspection_markers(&markers);
        assert!(ambiguous.robot.is_none() && ambiguous.heading_point.is_none());
        markers["robotCount"] = 1.into();
        markers["headingPoint"]["confidence"] = 0.74.into();
        assert!(inspection_markers(&markers).heading_point.is_none());
        markers["headingPoint"] = feet;
        assert!(inspection_markers(&markers).heading_point.is_none());
    }
}
