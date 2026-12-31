//! Read an existing inbox row's images or media attachment. The caller never supplies a
//! media ID, file path, profile or URL. Downloads live only for this lookup.
use super::dingtalk::{
    belongs_to_organization, dingtalk_call_checked, dingtalk_identity_matches, dingtalk_status,
};
use super::dingtalk_quote::valid_id;
use super::image_reply::MAX_IMAGE;
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use std::fs;
use std::io::Read;
use std::sync::LazyLock;

static DOWNLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
static MARKER: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"\[图片(?:消息)?\]\(mediaId=(@[^()\s]{1,512})\)").unwrap());
static FILE_MARKER: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^\[文件\]\s+([^\r\n]+?)\s+fileId:\s*([a-zA-Z0-9_-]{1,128})(?:\s+注意[：:]\s*如需下载使用\s*dws\s+drive\s+download\s*命令下载)?\s*$").unwrap()
});
const TOTAL: usize = 8 * 1024 * 1024;
const MAX_VIDEO: usize = 64 * 1024 * 1024;

fn invalid() -> MessageError {
    MessageError::bad("无法确认钉钉图片来源或下载不完整，请刷新会话后重试")
}

fn invalid_file() -> MessageError {
    MessageError::bad("无法验证钉钉附件或下载不完整，请在钉钉中打开原文件")
}

fn file_preview(text: &str) -> Option<(&str, &'static str)> {
    let captures = FILE_MARKER.captures(text)?;
    let name = captures.get(1)?.as_str();
    let mime = match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        _ => return None,
    };
    Some((captures.get(2)?.as_str(), mime))
}

fn mp4(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if box_size < 16 || box_size > bytes.len() || box_size % 4 != 0 {
        return false;
    }
    [&bytes[8..12]]
        .into_iter()
        .chain(bytes[16..box_size].chunks_exact(4))
        .any(|brand| {
            matches!(
                brand,
                b"isom"
                    | b"iso2"
                    | b"iso5"
                    | b"iso6"
                    | b"mp41"
                    | b"mp42"
                    | b"avc1"
                    | b"M4V "
                    | b"dash"
            )
        })
}

struct DownloadDir(PathBuf);
impl DownloadDir {
    fn create() -> Result<Self, MessageError> {
        let path = std::env::temp_dir().join(format!("keepwork-ding-{}", uuid::Uuid::new_v4()));
        #[cfg(unix)]
        let mut builder = fs::DirBuilder::new();
        #[cfg(not(unix))]
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .map_err(|_| MessageError::bad("无法创建钉钉图片临时目录"))?;
        Ok(Self(path))
    }

    fn read(&self, entry: &Value, total: &mut usize) -> Result<Value, MessageError> {
        let bytes = self.read_bytes(entry, MAX_IMAGE.min(TOTAL - *total), invalid, || {
            MessageError::bad("钉钉单张图片不能超过 5 MiB，合计不能超过 8 MiB")
        })?;
        let mime = raster_type(&bytes)
            .ok_or_else(|| MessageError::unsupported("不支持此图片格式或文件已损坏"))?;
        *total += bytes.len();
        Ok(json!({"mimeType":mime,"data":STANDARD.encode(bytes)}))
    }

    fn read_bytes(
        &self,
        entry: &Value,
        max: usize,
        invalid: fn() -> MessageError,
        too_large: fn() -> MessageError,
    ) -> Result<Vec<u8>, MessageError> {
        // Only a single file below the exact --output-dir is admissible, even
        // if DWS returns an unexpected absolute path, junction or symlink.
        let local = entry["localPath"]
            .as_str()
            .ok_or_else(invalid)?
            .replace('\\', "/");
        let name = local
            .strip_prefix("images/")
            .filter(|name| {
                !name.is_empty()
                    && !matches!(*name, "." | "..")
                    && !name.contains(['/', ':'])
                    && !name.chars().any(char::is_control)
            })
            .ok_or_else(invalid)?;
        let dir = self.0.join("images");
        let path = dir.join(name);
        let metadata = fs::symlink_metadata(&path).map_err(|_| invalid())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err(invalid());
            }
        }
        let expected = self
            .0
            .canonicalize()
            .map_err(|_| invalid())?
            .join("images")
            .join(name);
        if !metadata.is_file()
            || path.canonicalize().map_err(|_| invalid())? != expected
            || entry["sizeBytes"].as_u64() != Some(metadata.len())
            || metadata.len() == 0
        {
            return Err(invalid());
        }
        if metadata.len() > max as u64 {
            return Err(too_large());
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        fs::File::open(path)
            .and_then(|file| file.take(metadata.len() + 1).read_to_end(&mut bytes))
            .map_err(|_| invalid())?;
        if bytes.len() as u64 != metadata.len() {
            return Err(invalid());
        }
        Ok(bytes)
    }
}
impl Drop for DownloadDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(PartialEq)]
struct Target {
    feishu: bool,
    profile: String,
    root: String,
    sender: String,
    peer_alias: bool,
    resources: Vec<String>,
    file_mime: Option<&'static str>,
}

fn remote_media_row(row: &Value) -> bool {
    row["direction"] == "in"
        || (row["direction"] == "out"
            && !row["image"].is_object()
            && (matches!(row["state"].as_str(), Some("synced" | "recovered"))
                || row["remoteEvent"] == true))
}

impl Target {
    fn downloads<'a>(
        &self,
        conversation: &str,
        message_id: &str,
        result: &'a Value,
    ) -> Result<Vec<&'a Value>, MessageError> {
        let (resource_type, kinds, invalid): (_, &[_], fn() -> MessageError) =
            if self.file_mime.is_some() {
                (
                    "fileId",
                    &["file", "video", "shortvideo", "image", "picture", "photo"],
                    invalid_file,
                )
            } else {
                (
                    "mediaId",
                    &["image", "richtext", "picture", "photo"],
                    self::invalid,
                )
            };
        let [row] = result["messages"]
            .as_array()
            .ok_or_else(invalid)?
            .as_slice()
        else {
            return Err(invalid());
        };
        let corp = self.profile.split_once(':').ok_or_else(invalid)?.0;
        let ledger = &result["resourceDownloads"];
        let kind = row["messageType"]
            .as_str()
            .or_else(|| row["msgType"].as_str())
            .unwrap_or_default();
        if result["complete"] != true
            || !kinds.contains(&kind.to_ascii_lowercase().as_str())
            || result["hasMore"] == true
            || result["success"] == false
            || result["partial"] == true
            || result["failedCount"].as_u64().unwrap_or(0) != 0
            || result["failures"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
            || row["messageId"] != message_id
            || row["conversationId"] != conversation
            || row["senderId"] != self.sender
            || !belongs_to_organization(row, corp)
            || ledger["ok"] != true
            || ledger["partial"] == true
            || ledger["failedCount"].as_u64().unwrap_or(0) != 0
            || ledger["failures"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        {
            return Err(invalid());
        }
        let refs = row["resourceRefs"].as_array().ok_or_else(invalid)?;
        let downloads = ledger["downloads"].as_array().ok_or_else(invalid)?;
        if downloads.len() != self.resources.iter().collect::<HashSet<_>>().len() {
            return Err(invalid());
        }
        self.resources
            .iter()
            .map(|resource| {
                if !refs
                    .iter()
                    .any(|r| r["type"] == resource_type && r["resourceId"] == resource.as_str())
                {
                    return Err(invalid());
                }
                // DWS downloads drive files by fileId alone and can emit an empty
                // receipt ID. The single scoped message above must still reference
                // this exact fileId.
                let mut entries = downloads.iter().filter(|entry| {
                    entry["resourceType"] == resource_type
                        && entry["resourceId"] == resource.as_str()
                        && (entry["messageId"] == message_id
                            || (resource_type == "fileId" && entry["messageId"] == ""))
                });
                let entry = entries.next().ok_or_else(invalid)?;
                if entries.next().is_some() {
                    return Err(invalid());
                }
                Ok(entry)
            })
            .collect()
    }

    fn images(
        &self,
        dir: &DownloadDir,
        conversation: &str,
        message_id: &str,
        result: &Value,
    ) -> Result<Value, MessageError> {
        let mut total = 0;
        let images = self
            .downloads(conversation, message_id, result)?
            .into_iter()
            .map(|entry| dir.read(entry, &mut total))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({"messageId":message_id,"images":images}))
    }

    fn file(
        &self,
        dir: &DownloadDir,
        conversation: &str,
        message_id: &str,
        result: &Value,
    ) -> Result<(&'static str, Vec<u8>), MessageError> {
        let mime = self.file_mime.ok_or_else(invalid_file)?;
        let [entry] = self.downloads(conversation, message_id, result)?[..] else {
            return Err(invalid_file());
        };
        let video = mime == "video/mp4";
        let bytes = dir.read_bytes(
            entry,
            if video { MAX_VIDEO } else { MAX_IMAGE },
            invalid_file,
            || MessageError::unsupported("附件超过预览大小上限，请在钉钉中打开原文件"),
        )?;
        if !(if video {
            mp4(&bytes)
        } else {
            raster_type(&bytes) == Some(mime)
        }) {
            return Err(MessageError::unsupported("附件格式不支持预览或文件已损坏"));
        }
        Ok((mime, bytes))
    }
}

impl MessagingService {
    fn media_target(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        message_id: &str,
        file: bool,
    ) -> Result<Target, MessageError> {
        let invalid = if file { invalid_file } else { invalid };
        if !valid_id(message_id) || message_id.starts_with('-') || conversation.is_empty() {
            return Err(invalid());
        }
        let root = self.persona_root_of(owner, agent_id);
        let groups = self.personas.persona_messaging_groups(owner, agent_id);
        let inner = self.lock();
        let binding = &inner.runs.get(id).ok_or_else(invalid)?.binding;
        if inner.closed || !Self::has_agent_with(binding, root.as_deref(), owner, agent_id) {
            return Err(MessageError::bad("渠道不属于此分身"));
        }
        let feishu = binding.channel == "feishu";
        if binding.channel != "dingtalk" && (file || !feishu || agent_id != "default-persona") {
            if file {
                return Err(MessageError::unsupported("当前渠道不支持钉钉附件预览"));
            }
            return Err(MessageError::unsupported("当前渠道不支持读取钉钉图片"));
        }
        let row = inner
            .inbox
            .get(id)
            .and_then(|inbox| {
                inbox.messages.iter().find(|row| {
                    row["conversation"] == conversation
                        && row["id"] == message_id
                        && remote_media_row(row)
                })
            })
            .ok_or_else(invalid)?;
        let direct = row["kind"] == "direct";
        if agent_id != "default-persona"
            && (direct
                || !groups.iter().any(|g| {
                    g["channel"] == "dingtalk"
                        && g["account"] == binding.profile
                        && g["id"] == conversation
                }))
        {
            return Err(MessageError::bad("群聊未分配给此智能体"));
        }
        let sender = row["sender"]
            .as_str()
            .filter(|s| valid_id(s) && !s.starts_with('-'))
            .ok_or_else(invalid)?;
        let text = row["text"].as_str().unwrap_or_default();
        let file_preview = if file {
            Some(file_preview(text).ok_or_else(invalid_file)?)
        } else {
            None
        };
        let resources: Vec<_> = if let Some((id, _)) = file_preview {
            vec![id.to_owned()]
        } else if feishu {
            if !message_id.starts_with("om_")
                || !conversation.starts_with("oc_")
                || !matches!(row["feishuType"].as_str(), Some("image" | "post"))
            {
                return Err(MessageError::bad("当前飞书消息不含可读取的图片"));
            }
            row["feishuImageKeys"]
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .map(|key| {
                    key.as_str()
                        .filter(|s| super::feishu_media::valid_key(s))
                        .map(str::to_owned)
                        .ok_or_else(invalid)
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            MARKER
                .captures_iter(text)
                .take(5)
                .map(|c| c[1].to_string())
                .collect()
        };
        if !(1..=4).contains(&resources.len()) {
            return Err(MessageError::bad("仅支持读取包含 1 到 4 张图片的钉钉消息"));
        }
        Ok(Target {
            feishu,
            profile: binding.profile.clone(),
            root: binding.root.clone(),
            sender: sender.into(),
            peer_alias: direct
                && super::refresh::is_peer_alias(&inner.inbox[id].messages, conversation),
            resources,
            file_mime: file_preview.map(|(_, mime)| mime),
        })
    }

    pub(crate) async fn inbox_images(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        message_id: &str,
    ) -> Result<Value, MessageError> {
        let resolve = || self.media_target(owner, agent_id, id, conversation, message_id, false);
        let target = resolve()?;
        let check = || {
            if resolve()? == target {
                Ok(())
            } else {
                Err(invalid())
            }
        };
        let _permit = tokio::time::timeout(std::time::Duration::from_secs(15), DOWNLOADS.acquire())
            .await
            .map_err(|_| MessageError::bad("图片加载繁忙，请重试"))?
            .map_err(|_| invalid())?;
        check()?;
        let dir = DownloadDir::create()?;
        let cwd = dir.0.to_str().ok_or_else(invalid)?;
        if target.feishu {
            let bad = || MessageError::bad("无法验证飞书图片，请刷新会话后重试");
            let (profile, _) = super::feishu::feishu_identity_checked(cwd, &target.profile).await?;
            let app = profile.split_once(':').ok_or_else(bad)?.0;
            fs::create_dir(dir.0.join("images")).map_err(|_| bad())?;
            let mut images = Vec::new();
            let mut total = 0;
            for (index, key) in target.resources.iter().enumerate() {
                check()?;
                let path = format!("images/{index}.bin");
                let args = [
                    "im",
                    "+messages-resources-download",
                    "--message-id",
                    message_id,
                    "--file-key",
                    key,
                    "--type",
                    "image",
                    "--output",
                    &path,
                    "--as",
                    "user",
                    "--profile",
                    app,
                    "--format",
                    "json",
                ]
                .map(str::to_owned);
                let result = super::cli::lark_call(&args, cwd)
                    .await
                    .map_err(|e| MessageError::bad(e.message))?;
                let data = result.get("data").unwrap_or(&result);
                let entry = json!({"localPath":path,"sizeBytes":data["size_bytes"]});
                images.push(dir.read(&entry, &mut total).map_err(|_| bad())?);
            }
            super::feishu::feishu_identity_checked(cwd, &target.profile).await?;
            check()?;
            return Ok(json!({"messageId":message_id,"images":images}));
        }
        let (remote, result) =
            ding_download(cwd, &target, conversation, message_id, &check).await?;
        let images = target.images(&dir, &remote, message_id, &result)?;
        check()?;
        Ok(images)
    }

    pub(crate) async fn inbox_file_preview(
        &self,
        owner: &str,
        agent_id: &str,
        id: &str,
        conversation: &str,
        message_id: &str,
    ) -> Result<(&'static str, Vec<u8>), MessageError> {
        let resolve = || self.media_target(owner, agent_id, id, conversation, message_id, true);
        let target = resolve()?;
        let check = || {
            if resolve()? == target {
                Ok(())
            } else {
                Err(invalid_file())
            }
        };
        let _permit = DOWNLOADS
            .try_acquire()
            .map_err(|_| MessageError::bad("附件预览繁忙，请重试"))?;
        check()?;
        let dir = DownloadDir::create()?;
        let cwd = dir.0.to_str().ok_or_else(invalid_file)?;
        let (remote, result) =
            ding_download(cwd, &target, conversation, message_id, &check).await?;
        let file = target.file(&dir, &remote, message_id, &result)?;
        check()?;
        Ok(file)
    }
}

async fn ding_download(
    cwd: &str,
    target: &Target,
    conversation: &str,
    message_id: &str,
    check: impl Fn() -> Result<(), MessageError>,
) -> Result<(String, Value), MessageError> {
    let status = dingtalk_status(cwd, &target.profile).await?;
    if status["success"] == false || !dingtalk_identity_matches(&status, &target.profile) {
        return Err(MessageError::bad("钉钉登录账号与渠道不一致，请重新连接"));
    }
    check()?;
    let remote =
        super::refresh::remote_conversation(cwd, &target.profile, conversation, target.peer_alias)
            .await?;
    check()?;
    let result = dingtalk_call_checked(
        cwd,
        &[
            "chat".into(),
            "+messages-mget".into(),
            "--msg-ids".into(),
            message_id.into(),
            "--no-reactions".into(),
            "--download-resources".into(),
            "--output-dir".into(),
            "images".into(),
            "--profile".into(),
            target.profile.clone(),
            "-f".into(),
            "json".into(),
        ],
    )
    .await?;
    check()?;
    Ok((remote, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    fn fixture() -> (DownloadDir, Target, Value) {
        let dir = DownloadDir::create().unwrap();
        let path = dir.0.join("images");
        fs::create_dir(&path).unwrap();
        let bytes = STANDARD.decode(PNG).unwrap();
        fs::write(path.join("fixture.png"), &bytes).unwrap();
        let resources = MARKER
            .captures_iter("[图片消息](mediaId=@fixture_1)电梯")
            .map(|c| c[1].to_string())
            .collect();
        let target = Target {
            feishu: false,
            profile: "corp:user".into(),
            root: "root".into(),
            sender: "peer".into(),
            peer_alias: false,
            resources,
            file_mime: None,
        };
        let data = json!({
            "complete":true, "hasMore":false, "failedCount":0,
            "messages":[{"messageType":"richText","senderId":"peer","messageId":"msg","conversationId":"group",
                "resourceRefs":[{"type":"mediaId","resourceId":"@fixture_1"}]}],
            "resourceDownloads":{"ok":true,"downloads":[{"resourceType":"mediaId","messageId":"msg",
                "resourceId":"@fixture_1","sizeBytes":bytes.len(),"localPath":"images/fixture.png"}]}
        });
        (dir, target, data)
    }

    #[test]
    fn outgoing_previews_require_a_remote_row_not_an_owner_composed_message() {
        let mut row =
            json!({"direction":"out","state":"sent","text":"[图片消息](mediaId=@fixture_1)"});
        assert!(!remote_media_row(&row));
        row["remoteEvent"] = json!(true);
        assert!(remote_media_row(&row));
        row["remoteEvent"] = json!(false);
        row["state"] = json!("synced");
        assert!(remote_media_row(&row));
        row["image"] = json!({"name":"local.png"});
        assert!(!remote_media_row(&row));
    }

    #[test]
    fn scoped_native_download_returns_only_raster_data_then_cleans_up() {
        let (dir, target, mut data) = fixture();
        let path = dir.0.clone();
        assert_eq!(
            target.images(&dir, "group", "msg", &data).unwrap(),
            json!({"messageId":"msg","images":[{"mimeType":"image/png","data":PNG}]})
        );
        data["messages"][0]["messageType"] = json!("image");
        data["resourceDownloads"]["downloads"][0]["localPath"] = json!("images\\fixture.png");
        assert!(target.images(&dir, "group", "msg", &data).is_ok());
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn rejects_wrong_message_scope_or_unconfirmed_ledger() {
        let (dir, target, data) = fixture();
        for (pointer, forged) in [
            ("/complete", json!(false)),
            ("/hasMore", json!(true)),
            ("/failedCount", json!(1)),
            ("/messages/0/messageType", json!("text")),
            ("/messages/0/messageId", json!("other")),
            ("/messages/0/senderId", json!("stranger")),
            ("/messages/0/conversationId", json!("elsewhere")),
            ("/messages/0/resourceRefs/0/resourceId", json!("@unrelated")),
            ("/resourceDownloads/ok", json!(false)),
            ("/resourceDownloads/downloads/0/messageId", json!("wrong")),
            ("/resourceDownloads/downloads/0/messageId", json!("")),
            (
                "/resourceDownloads/downloads/0/resourceType",
                json!("fileId"),
            ),
            ("/resourceDownloads/downloads/0/resourceId", json!("@wrong")),
            ("/resourceDownloads/downloads/0/sizeBytes", json!(0)),
            (
                "/resourceDownloads/downloads/0/localPath",
                json!("images/../images/fixture.png"),
            ),
        ] {
            let mut result = data.clone();
            *result.pointer_mut(pointer).unwrap() = forged;
            assert!(
                target.images(&dir, "group", "msg", &result).is_err(),
                "{pointer}"
            );
        }
    }

    #[test]
    fn rejects_oversized_and_non_raster_downloads() {
        let (dir, target, mut data) = fixture();
        let entry = &mut data["resourceDownloads"]["downloads"][0];
        let mut used = TOTAL;
        assert!(dir.read(entry, &mut used).is_err());
        fs::write(dir.0.join("images/fixture.png"), b"<svg/>").unwrap();
        entry["sizeBytes"] = json!(6);
        assert!(target.images(&dir, "group", "msg", &data).is_err());
        fs::File::create(dir.0.join("images/fixture.png"))
            .unwrap()
            .set_len((MAX_IMAGE + 1) as u64)
            .unwrap();
        data["resourceDownloads"]["downloads"][0]["sizeBytes"] = json!(MAX_IMAGE + 1);
        let error = target.images(&dir, "group", "msg", &data).unwrap_err();
        assert!(error.message.contains("5 MiB"));
    }

    #[test]
    fn empty_file_receipt_id_requires_the_exact_scoped_file_reference() {
        let (_dir, mut target, mut data) = fixture();
        target.resources = vec!["drive-file".into()];
        target.file_mime = Some("video/mp4");
        data["messages"][0]["messageType"] = json!("file");
        data["messages"][0]["resourceRefs"] = json!([{"type":"fileId","resourceId":"drive-file"}]);
        let receipt = json!({"resourceType":"fileId","resourceId":"drive-file","messageId":""});
        data["resourceDownloads"]["partial"] = json!(false);
        data["resourceDownloads"]["downloads"] = json!([receipt]);
        assert!(target.downloads("group", "msg", &data).is_ok());
        for (pointer, forged) in [
            ("/messages/0/messageId", json!("other")),
            ("/messages/0/conversationId", json!("other")),
            ("/messages/0/senderId", json!("other")),
            ("/messages/0/resourceRefs/0/type", json!("mediaId")),
            ("/messages/0/resourceRefs/0/resourceId", json!("other")),
            ("/resourceDownloads/partial", json!(true)),
            ("/resourceDownloads/downloads", json!([receipt, receipt])),
            ("/resourceDownloads/downloads/0/resourceId", json!("other")),
            ("/resourceDownloads/downloads/0/messageId", json!("other")),
            ("/resourceDownloads/downloads/0/messageId", json!(null)),
        ] {
            let mut result = data.clone();
            *result.pointer_mut(pointer).unwrap() = forged;
            assert!(
                target.downloads("group", "msg", &result).is_err(),
                "{pointer}"
            );
        }
        data["resourceDownloads"]["downloads"][0]
            .as_object_mut()
            .unwrap()
            .remove("messageId");
        assert!(target.downloads("group", "msg", &data).is_err());
    }

    #[test]
    fn file_preview_checks_legacy_marker_scope_receipt_and_actual_type() {
        assert_eq!(
            file_preview(
                "[文件] 演示.MP4 fileId: fixture-1 注意：如需下载使用dws drive download命令下载"
            ),
            Some(("fixture-1", "video/mp4"))
        );
        for text in [
            "[文件] demo.mp4 fileId: ../file",
            "[文件] demo.svg fileId: file",
            "[文件] demo.mp4 fileId: file\n注入正文",
        ] {
            assert!(file_preview(text).is_none());
        }
        let (dir, mut target, mut result) = fixture();
        target.resources = vec!["fixture-1".into()];
        target.file_mime = Some("image/png");
        result["messages"][0]["messageType"] = json!("file");
        result["messages"][0]["resourceRefs"][0] =
            json!({"type":"fileId","resourceId":"fixture-1"});
        let entry = "/resourceDownloads/downloads/0";
        result.pointer_mut(entry).unwrap()["resourceType"] = json!("fileId");
        result.pointer_mut(entry).unwrap()["resourceId"] = json!("fixture-1");
        assert_eq!(
            target.file(&dir, "group", "msg", &result).unwrap(),
            ("image/png", STANDARD.decode(PNG).unwrap())
        );
        assert!(target.file(&dir, "other-group", "msg", &result).is_err());
        assert!(target.file(&dir, "group", "other-msg", &result).is_err());
        assert!(target.images(&dir, "group", "other-msg", &result).is_err());

        target.file_mime = Some("video/mp4");
        assert!(target.file(&dir, "group", "msg", &result).is_err());
        let mp4_header = b"\0\0\0\x18ftypisom\0\0\0\0isommp42\0\0\0\x08free";
        let path = dir.0.join("images/fixture.png");
        fs::write(&path, mp4_header).unwrap();
        result.pointer_mut(entry).unwrap()["sizeBytes"] = json!(mp4_header.len());
        assert_eq!(
            target.file(&dir, "group", "msg", &result).unwrap(),
            ("video/mp4", mp4_header.to_vec())
        );
        fs::File::create(path)
            .unwrap()
            .set_len(MAX_VIDEO as u64 + 1)
            .unwrap();
        result.pointer_mut(entry).unwrap()["sizeBytes"] = json!(MAX_VIDEO + 1);
        assert_eq!(
            target.file(&dir, "group", "msg", &result).unwrap_err().code,
            Some("UNSUPPORTED_FEATURE")
        );
    }
}
