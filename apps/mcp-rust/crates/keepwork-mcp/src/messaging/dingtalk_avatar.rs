use super::dingtalk::{
    belongs_to_organization, dingtalk_call_checked, dingtalk_identity_matches, dingtalk_status,
};
use super::{dingtalk_quote::valid_id, feishu::unwrap_envelope, Value};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

pub(super) async fn lookup(
    root: &str,
    profile: &str,
    peer: &str,
    name: &str,
    current: impl Fn() -> bool + Send + Sync,
) -> Option<String> {
    if !current() || !valid_id(peer) || peer.starts_with('-') || name.contains(',') {
        return None;
    }
    if !dingtalk_identity_matches(&dingtalk_status(root, profile).await.ok()?, profile) {
        return None;
    }
    let corp = profile.split_once(':')?.0;
    if !current() {
        return None;
    }
    let common = dingtalk_call_checked(
        root,
        &[
            "chat".into(),
            "search-common".into(),
            format!("--nicks={name}"),
            "--limit".into(),
            "5".into(),
            "--profile".into(),
            profile.into(),
            "-f".into(),
            "json".into(),
        ],
    )
    .await
    .ok()?;

    // A name only locates candidate groups. Only the exact peer ID in a
    // member response can supply the avatar, even when nicknames collide.
    let groups = unwrap_envelope(&common)["groups"].as_array()?;
    for group in groups.iter().take(5) {
        if !current() {
            return None;
        }
        if !belongs_to_organization(group, corp) {
            continue;
        }
        let Some(id) = group["openConversationId"]
            .as_str()
            .filter(|id| valid_id(id) && !id.starts_with('-'))
        else {
            continue;
        };
        let result = dingtalk_call_checked(
            root,
            &[
                "chat".into(),
                "group".into(),
                "members".into(),
                "list-by-ids".into(),
                "--id".into(),
                id.into(),
                "--users".into(),
                peer.into(),
                "--profile".into(),
                profile.into(),
                "-f".into(),
                "json".into(),
            ],
        )
        .await;
        if let Ok(result) = result {
            if let Some(url) = member_avatar(&result, peer, corp) {
                if current()
                    && dingtalk_identity_matches(
                        &dingtalk_status(root, profile).await.ok()?,
                        profile,
                    )
                    && current()
                {
                    return Some(url);
                }
                return None;
            }
        }
    }
    None
}

fn member_avatar(result: &Value, peer: &str, corp: &str) -> Option<String> {
    let member = unwrap_envelope(result)["members"]
        .as_array()?
        .iter()
        .find(|row| row["openDingtalkId"] == peer && belongs_to_organization(row, corp))?;
    cdn_url(member["avatarMediaId"].as_str()?)
}

pub(super) fn cdn_url(media_id: &str) -> Option<String> {
    let id = media_id.strip_prefix('@').filter(|id| id.len() <= 256)?;
    let bytes = URL_SAFE_NO_PAD.decode(id).ok()?;
    // DingTalk image media IDs pack the format, object ID, height and width.
    let extension = match bytes.as_slice() {
        [0x94 | 0x95, 0, 0xcf, ..] => "jpg",
        [0x94 | 0x95, 2, 0xcf, ..] => "png",
        _ => return None,
    };
    let (height, rest) = dimension(bytes.get(11..)?)?;
    let (width, _) = dimension(rest)?;
    Some(format!(
        "https://static.dingtalk.com/media/{id}_{width}_{height}.{extension}_80x80q90.jpg"
    ))
}

fn dimension(bytes: &[u8]) -> Option<(u16, &[u8])> {
    let (value, rest) = match bytes {
        [value @ 1..=127, rest @ ..] => (u16::from(*value), rest),
        [0xcc, value, rest @ ..] => (u16::from(*value), rest),
        [0xcd, high, low, rest @ ..] => (u16::from_be_bytes([*high, *low]), rest),
        _ => return None,
    };
    (value != 0).then_some((value, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn uses_only_the_exact_peer_avatar_and_preserves_media_dimensions() {
        let id = URL_SAFE_NO_PAD.encode([
            0x94, 2, 0xcf, 0, 0, 0, 0, 0, 0, 0, 7, 0xcd, 1, 44, 0xcc, 120,
        ]);
        let result = json!({"result":{"members":[
            {"openDingtalkId":"other","avatarMediaId":format!("@{id}")},
            {"openDingtalkId":"peer","corpId":"other-corp","avatarMediaId":format!("@{id}")},
            {"openDingtalkId":"peer","corpId":"corp","avatarMediaId":format!("@{id}")}
        ]}});
        assert!(member_avatar(&result, "missing", "corp").is_none());
        assert!(member_avatar(&result, "peer", "another-corp").is_none());
        assert_eq!(
            member_avatar(&result, "peer", "corp"),
            Some(format!(
                "https://static.dingtalk.com/media/{id}_120_300.png_80x80q90.jpg"
            ))
        );
        assert!(cdn_url("@../../anything").is_none());
        assert!(cdn_url("@lALP").is_none());
    }
}
