//! Small, cached group portraits from the bound conversation's members.
//! Only generated DingTalk CDN URLs are downloaded; member URLs are never used.
#[cfg(test)]
use super::avatar_image::MAX_BYTES;
use super::avatar_image::{decode, download};
use super::dingtalk::{
    belongs_to_organization, dingtalk_call_checked, dingtalk_identity_matches, dingtalk_status,
};
use super::{dingtalk_avatar::cdn_url, dingtalk_quote::valid_id, feishu::unwrap_envelope, Value};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{imageops, DynamicImage, ImageFormat, Rgba, RgbaImage};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    io::Cursor,
};

const MAX_DOWNLOADS: usize = 12;

async fn member_details(root: &str, profile: &str, group: &str, users: String) -> Option<Value> {
    dingtalk_call_checked(
        root,
        &[
            "chat".into(),
            "group".into(),
            "members".into(),
            "list-by-ids".into(),
            "--id".into(),
            group.into(),
            "--users".into(),
            users,
            "--profile".into(),
            profile.into(),
            "-f".into(),
            "json".into(),
        ],
    )
    .await
    .ok()
}

pub(super) fn valid_member_id(id: &str) -> bool {
    valid_id(id) && !id.starts_with('-')
}

pub(super) async fn member_avatars(
    root: &str,
    profile: &str,
    group: &str,
    users: &[&str],
    current: impl Fn() -> bool,
) -> Option<HashMap<String, String>> {
    let (corp, _) = profile.split_once(':')?;
    if !valid_member_id(group)
        || users.is_empty()
        || users.len() > 50
        || !users.iter().all(|id| valid_member_id(id))
        || !current()
        || !dingtalk_identity_matches(&dingtalk_status(root, profile).await.ok()?, profile)
        || !current()
    {
        return None;
    }
    let raw = member_details(root, profile, group, users.join(",")).await?;
    let data = unwrap_envelope(&raw);
    if !scoped(&raw, corp, group)
        || raw["success"] == false
        || data["success"] == false
        || !current()
        || !dingtalk_identity_matches(&dingtalk_status(root, profile).await.ok()?, profile)
        || !current()
    {
        return None;
    }
    Some(
        data["members"]
            .as_array()?
            .iter()
            .filter_map(|row| {
                let id = row["openDingtalkId"].as_str()?;
                if !users.contains(&id) || !scoped(row, corp, group) {
                    return None;
                }
                Some((id.to_owned(), cdn_url(row["avatarMediaId"].as_str()?)?))
            })
            .collect(),
    )
}

pub(super) async fn lookup(
    root: &str,
    profile: &str,
    group: &str,
    current: impl Fn() -> bool + Send + Sync,
) -> Option<String> {
    if !current()
        || !valid_id(group)
        || group.starts_with('-')
        || !dingtalk_identity_matches(&dingtalk_status(root, profile).await.ok()?, profile)
    {
        return None;
    }
    let corp = profile.split_once(':')?.0;
    let client = super::avatar_image::client()?;
    let (current, client) = (&current, &client);
    let avatar = collect(
        corp,
        group,
        |cursor| async move {
            if !current() {
                return None;
            }
            dingtalk_call_checked(
                root,
                &[
                    "chat".into(),
                    "group".into(),
                    "members".into(),
                    "--id".into(),
                    group.into(),
                    "--cursor".into(),
                    cursor,
                    "--profile".into(),
                    profile.into(),
                    "-f".into(),
                    "json".into(),
                ],
            )
            .await
            .ok()
        },
        |users| async move {
            if !current() {
                return None;
            }
            member_details(root, profile, group, users).await
        },
        |url| async move {
            if !current() {
                return None;
            }
            download(client, url).await
        },
    )
    .await?;
    // Do not publish a portrait if the native account changed during the read.
    if !current()
        || !dingtalk_identity_matches(&dingtalk_status(root, profile).await.ok()?, profile)
    {
        return None;
    }
    current().then_some(avatar)
}

fn compose(images: Vec<DynamicImage>) -> Option<String> {
    let slots: &[(u32, u32, u32)] = match images.len() {
        1 => &[(0, 0, 80)],
        2 => &[(1, 21, 38), (41, 21, 38)],
        3 => &[(21, 1, 38), (1, 41, 38), (41, 41, 38)],
        _ => return None,
    };
    let mut canvas = RgbaImage::from_pixel(80, 80, Rgba([240, 242, 245, 255]));
    for (image, &(x, y, size)) in images.into_iter().zip(slots) {
        let tile = image
            .resize_to_fill(size, size, imageops::FilterType::Triangle)
            .to_rgba8();
        imageops::overlay(&mut canvas, &tile, i64::from(x), i64::from(y));
    }
    let mut output = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(canvas)
        .write_to(&mut output, ImageFormat::Png)
        .ok()?;
    Some(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(output.into_inner())
    ))
}

fn scoped(raw: &Value, corp: &str, group: &str) -> bool {
    [raw, unwrap_envelope(raw)].iter().all(|row| {
        belongs_to_organization(row, corp)
            && ["openConversationId", "open_conversation_id"]
                .iter()
                .all(|field| {
                    row.get(*field)
                        .is_none_or(|id| id.is_null() || id.as_str() == Some(group))
                })
    })
}

async fn collect<P, PF, M, MF, D, DF>(
    corp: &str,
    group: &str,
    page: P,
    details: M,
    download: D,
) -> Option<String>
where
    P: Fn(String) -> PF,
    PF: Future<Output = Option<Value>>,
    M: Fn(String) -> MF,
    MF: Future<Output = Option<Value>>,
    D: Fn(String) -> DF,
    DF: Future<Output = Option<Vec<u8>>>,
{
    let mut images = Vec::new();
    let mut members = HashSet::new();
    let mut urls = HashSet::new();
    let mut cursors = HashSet::new();
    let mut cursor = "0".to_owned();
    let mut attempts = 0;
    'pages: for _ in 0..5 {
        if !cursors.insert(cursor.clone()) {
            break;
        }
        let Some(raw) = page(cursor.clone()).await else {
            break;
        };
        let data = unwrap_envelope(&raw);
        if !scoped(&raw, corp, group) {
            return None;
        }
        if raw["success"] == false || data["success"] == false {
            break;
        }
        let Some(rows) = data["members"]
            .as_array()
            .or_else(|| data["list"].as_array())
        else {
            break;
        };
        let mut rows: Vec<_> = rows.iter().take(1000).cloned().collect();
        // Native member listings may contain IDs/names only. Read exact member
        // details in bounded batches, never infer an avatar from a nickname.
        let mut requested = HashSet::new();
        let missing: Vec<_> = rows
            .iter()
            .filter(|row| belongs_to_organization(row, corp))
            .filter(|row| row["avatarMediaId"].as_str().and_then(cdn_url).is_none())
            .filter_map(|row| {
                row["openDingtalkId"]
                    .as_str()
                    .filter(|id| valid_id(id) && !id.starts_with('-'))
            })
            .filter(|id| requested.insert((*id).to_owned()))
            .take(100)
            .collect();
        if !missing.is_empty() {
            if let Some(raw_details) = details(missing.join(",")).await {
                if !scoped(&raw_details, corp, group) {
                    return None;
                }
                let member_details = unwrap_envelope(&raw_details);
                if raw_details["success"] != false && member_details["success"] != false {
                    if let Some(found) = member_details["members"].as_array() {
                        for row in &mut rows {
                            if !row["openDingtalkId"]
                                .as_str()
                                .is_some_and(|id| requested.contains(id))
                            {
                                continue;
                            }
                            if let Some(detail) = found.iter().find(|detail| {
                                detail["openDingtalkId"] == row["openDingtalkId"]
                                    && belongs_to_organization(detail, corp)
                                    && detail["avatarMediaId"].as_str().and_then(cdn_url).is_some()
                            }) {
                                row["avatarMediaId"] = detail["avatarMediaId"].clone();
                            }
                        }
                    }
                }
            }
        }
        for row in &rows {
            if !belongs_to_organization(row, corp) {
                continue;
            }
            let Some(id) = row["openDingtalkId"]
                .as_str()
                .filter(|id| valid_id(id) && !id.starts_with('-'))
            else {
                continue;
            };
            let Some(url) = row["avatarMediaId"].as_str().and_then(cdn_url) else {
                continue;
            };
            if !members.insert(id.to_owned()) || !urls.insert(url.clone()) {
                continue;
            }
            attempts += 1;
            if let Some(bytes) = download(url).await {
                if let Ok(Some(image)) = tokio::task::spawn_blocking(move || decode(bytes)).await {
                    images.push(image);
                }
            }
            if images.len() == 3 || attempts == MAX_DOWNLOADS {
                break 'pages;
            }
        }
        if data["hasMore"] != true {
            break;
        }
        cursor = match &data["nextCursor"] {
            Value::String(s) if !s.is_empty() && s.len() <= 512 => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => break,
        };
    }
    tokio::task::spawn_blocking(move || compose(images))
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn member(id: u8) -> Value {
        let media = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode([0x94, 2, 0xcf, 0, 0, 0, 0, 0, 0, 0, id, 80, 80]);
        json!({"openDingtalkId":format!("peer-{id}"),"avatarMediaId":format!("@{media}")})
    }

    fn png(color: [u8; 4], width: u32, height: u32) -> Vec<u8> {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(width, height, Rgba(color)));
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[tokio::test]
    async fn skips_missing_broken_and_duplicate_avatars_across_pages_and_stops_at_three() {
        let pages = Mutex::new(Vec::new());
        let downloads = Mutex::new(Vec::new());
        let result = collect(
            "corp",
            "group",
            |cursor| {
                pages.lock().unwrap().push(cursor.clone());
                let result = if cursor == "0" {
                    json!({"result":{"members":[
                    {"openDingtalkId":"missing"},
                    {"openDingtalkId":"invalid","avatarMediaId":"@bad"},
                    member(1),member(2),member(3),member(3)
                ],"hasMore":true,"nextCursor":"next"}})
                } else {
                    json!({"list":[member(4),member(5),member(6)],"hasMore":false})
                };
                async move { Some(result) }
            },
            |_| std::future::ready(None),
            |url| {
                downloads.lock().unwrap().push(url);
                let count = downloads.lock().unwrap().len();
                async move {
                    match count {
                        1 => None,
                        2 => Some(b"broken image".to_vec()),
                        3 => Some(png([255, 0, 0, 255], 90, 40)),
                        4 => Some(png([0, 255, 0, 255], 40, 90)),
                        _ => Some(png([0, 0, 255, 255], 80, 80)),
                    }
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(*pages.lock().unwrap(), ["0", "next"]);
        assert_eq!(downloads.lock().unwrap().len(), 5);
        let bytes = STANDARD
            .decode(result.strip_prefix("data:image/png;base64,").unwrap())
            .unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (80, 80));
        assert_eq!(image.get_pixel(40, 20).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(20, 60).0, [0, 255, 0, 255]);
        assert_eq!(image.get_pixel(60, 60).0, [0, 0, 255, 255]);
    }

    #[tokio::test]
    async fn rejects_cross_organization_and_cross_conversation_pages_without_downloading() {
        for extra in [
            json!({"corpId":"elsewhere"}),
            json!({"openConversationId":"other-group"}),
        ] {
            let mut result = json!({"members":[member(1)]});
            result
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(collect(
                "corp",
                "group",
                |_| std::future::ready(Some(result.clone())),
                |_| -> std::future::Ready<Option<Value>> {
                    panic!("mismatched context must not query member details")
                },
                |_| -> std::future::Ready<Option<Vec<u8>>> {
                    panic!("mismatched context must not fetch images")
                }
            )
            .await
            .is_none());
        }
    }

    #[tokio::test]
    async fn empty_and_unsupported_member_results_have_no_portrait_or_retry_loop() {
        for result in [
            json!({"error":{"code":"unsupported"}}),
            json!({"members":[]}),
            json!({"members":[{"openDingtalkId":"peer"}],"hasMore":true,"nextCursor":"0"}),
        ] {
            let calls = Mutex::new(0);
            let portrait = collect(
                "corp",
                "group",
                |_| {
                    *calls.lock().unwrap() += 1;
                    std::future::ready(Some(result.clone()))
                },
                |_| std::future::ready(None),
                |_| std::future::ready(None),
            )
            .await;
            assert!(portrait.is_none());
            assert_eq!(*calls.lock().unwrap(), 1);
        }
    }

    #[test]
    fn decodes_jpeg_portraits() {
        let mut output = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(80, 80)
            .write_to(&mut output, ImageFormat::Jpeg)
            .unwrap();
        assert!(decode(output.into_inner()).is_some());
    }

    #[tokio::test]
    async fn exact_member_details_supply_missing_avatars_and_ignore_other_members_and_organizations(
    ) {
        let raw = json!({"list":[{"openDingtalkId":"peer-1"},{"openDingtalkId":"peer-2"}],"hasMore":false});
        let requested = Mutex::new(Vec::new());
        let fetched = Mutex::new(Vec::new());
        let portrait = collect(
            "corp",
            "group",
            |_| std::future::ready(Some(raw.clone())),
            |users| {
                requested.lock().unwrap().push(users);
                let mut wrong_corp = member(1);
                wrong_corp["corpId"] = json!("other-corp");
                std::future::ready(Some(
                    json!({"result":{"members":[member(99),wrong_corp,member(2)]}}),
                ))
            },
            |url| {
                fetched.lock().unwrap().push(url);
                std::future::ready(Some(png([1, 2, 3, 255], 80, 80)))
            },
        )
        .await;
        assert!(portrait.is_some());
        assert_eq!(*requested.lock().unwrap(), ["peer-1,peer-2"]);
        assert_eq!(
            *fetched.lock().unwrap(),
            [cdn_url(member(2)["avatarMediaId"].as_str().unwrap()).unwrap()]
        );
    }

    #[tokio::test]
    async fn bounds_failed_downloads_and_member_pagination() {
        let downloads = Mutex::new(0);
        let portrait = collect("corp", "group", |_| std::future::ready(Some(json!({
            "members":(1..=20).map(member).collect::<Vec<_>>(),"hasMore":true,"nextCursor":"next"
        }))), |_| std::future::ready(None), |_| {
            *downloads.lock().unwrap() += 1;
            std::future::ready(None)
        }).await;
        assert!(portrait.is_none());
        assert_eq!(*downloads.lock().unwrap(), MAX_DOWNLOADS);

        let pages = Mutex::new(0);
        assert!(collect(
            "corp",
            "group",
            |_| {
                let mut count = pages.lock().unwrap();
                *count += 1;
                std::future::ready(Some(
                    json!({"members":[],"hasMore":true,"nextCursor":count.to_string()}),
                ))
            },
            |_| std::future::ready(None),
            |_| std::future::ready(None)
        )
        .await
        .is_none());
        assert_eq!(*pages.lock().unwrap(), 5);
    }

    #[test]
    fn accepts_one_or_two_images_and_rejects_invalid_or_oversized_images() {
        assert!(compose(Vec::new()).is_none());
        for count in 1..=2 {
            let images = (0..count)
                .map(|_| decode(png([10, 20, 30, 255], 80, 80)).unwrap())
                .collect();
            assert!(compose(images)
                .unwrap()
                .starts_with("data:image/png;base64,"));
        }
        assert!(decode(b"<svg><script/></svg>".to_vec()).is_none());
        assert!(decode(vec![0; MAX_BYTES + 1]).is_none());
        assert!(decode(png([0; 4], 513, 1)).is_none());
    }
}
