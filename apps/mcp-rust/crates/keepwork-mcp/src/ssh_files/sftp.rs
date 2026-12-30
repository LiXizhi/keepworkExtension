//! SFTP v3 over the system SSH client's subsystem pipes. Paths are binary
//! string fields, never shell or interactive sftp commands. The remote account
//! determines access. Only the direct, local client uses this transport.
use super::MAX_FILE;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, ChildStdout};

const BROKEN: &str = "ssh-sftp-disconnected";
const FAILED: &str = "ssh-sftp-failed";
const EXISTS: &str = "ssh-sftp-exists";
const TOO_LARGE: &str = "ssh-file-too-large";
const MAX_PACKET: usize = 256 * 1024;
const MAX_ENTRIES: usize = 4096;
const BLOCK: usize = 32 * 1024;
const WINDOW: usize = 8;
const FILE: u32 = 0o100000;
const DIRECTORY: u32 = 0o040000;

// SSH_FXP packet types.
const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const FSTAT: u8 = 8;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REALPATH: u8 = 16;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;

type Result<T> = std::result::Result<T, String>;

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && name.len() <= 255
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn check_path(path: &str) -> Result<()> {
    if path != "/"
        && (path.len() > 4096 || !path.starts_with('/') || !path[1..].split('/').all(valid_name))
    {
        return Err(FAILED.into());
    }
    Ok(())
}

fn string(bytes: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + bytes.len());
    v.extend((bytes.len() as u32).to_be_bytes());
    v.extend(bytes);
    v
}

struct Attributes {
    kind: u32,
    size: Option<u64>,
    modified: Option<u32>,
}

// All lengths and record counts come from the peer. Parse within a single
// bounded packet and never allocate from an unchecked count or string length.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (field, rest) = self.0.split_at_checked(count).ok_or(BROKEN)?;
        self.0 = rest;
        Ok(field)
    }

    fn number(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn string(&mut self) -> Result<&'a [u8]> {
        let len = self.number()?;
        self.take(len as usize)
    }

    fn attrs(&mut self) -> Result<Attributes> {
        let flags = self.number()?;
        if flags & !0x8000_000f != 0 {
            return Err(BROKEN.into());
        }
        let size = if flags & 1 != 0 {
            Some(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
        } else {
            None
        };
        if flags & 2 != 0 {
            self.take(8)?; // uid and gid
        }
        let kind = if flags & 4 != 0 {
            self.number()? & 0o170000
        } else {
            0
        };
        let modified = if flags & 8 != 0 {
            self.number()?; // atime
            Some(self.number()?)
        } else {
            None
        };
        if flags & 0x8000_0000 != 0 {
            for _ in 0..self.number()? {
                self.string()?;
                self.string()?;
            }
        }
        Ok(Attributes {
            kind,
            size,
            modified,
        })
    }

    fn name(&mut self) -> Result<(&'a [u8], Attributes)> {
        let name = self.string()?;
        self.string()?; // longname is unstructured, never used for file types
        Ok((name, self.attrs()?))
    }
}

struct Reply {
    kind: u8,
    id: u32,
    bytes: Vec<u8>,
}

impl Reply {
    fn order(batch: &mut [Self], first: u32) -> Result<()> {
        batch.sort_unstable_by_key(|reply| reply.id.wrapping_sub(first));
        for (i, reply) in batch.iter().enumerate() {
            if reply.id != first.wrapping_add(i as u32) {
                return Err(BROKEN.into());
            }
        }
        Ok(())
    }

    fn eof(&self) -> bool {
        self.kind == STATUS && self.bytes.starts_with(&1u32.to_be_bytes())
    }

    fn expect(&self, kind: u8) -> Result<Fields<'_>> {
        let mut fields = Fields(&self.bytes);
        if self.kind == STATUS {
            // Never expose the server's free-form error text.
            return match fields.number()? {
                0 if kind == STATUS => Ok(fields),
                0 | 5..=7 => Err(BROKEN.into()),
                2 => Err("ssh-sftp-missing".into()),
                3 => Err("ssh-sftp-denied".into()),
                11 => Err(EXISTS.into()),
                _ => Err(FAILED.into()),
            };
        }
        if self.kind != kind {
            return Err(BROKEN.into());
        }
        Ok(fields)
    }

    fn handle(&self) -> Result<Vec<u8>> {
        let id = self.expect(HANDLE)?.string()?;
        if id.len() > 256 {
            return Err(BROKEN.into());
        }
        Ok(string(id))
    }
}

pub(super) struct Sftp {
    input: ChildStdin,
    output: ChildStdout,
    next_id: u32,
    home: String,
}

impl Sftp {
    pub(super) async fn connect(input: ChildStdin, output: ChildStdout) -> Result<Self> {
        let mut client = Self {
            input,
            output,
            next_id: 1,
            home: String::new(),
        };
        // INIT/VERSION carry the protocol version in place of a request id.
        client.send(INIT, 3, &[]).await?;
        let version = client.receive().await?;
        if version.kind != VERSION || version.id != 3 {
            return Err(BROKEN.into());
        }
        let reply = client.request(REALPATH, string(b".")).await?;
        let mut fields = reply.expect(NAME)?;
        if fields.number()? != 1 {
            return Err(BROKEN.into());
        }
        let (name, _) = fields.name()?;
        let home = std::str::from_utf8(name).map_err(|_| FAILED)?;
        check_path(home)?;
        client.home = home.to_owned();
        Ok(client)
    }

    pub(super) fn home(&self) -> &str {
        &self.home
    }

    async fn send(&mut self, kind: u8, id: u32, body: &[u8]) -> Result<()> {
        let mut packet = Vec::with_capacity(9 + body.len());
        packet.extend((5 + body.len() as u32).to_be_bytes());
        packet.push(kind);
        packet.extend(id.to_be_bytes());
        packet.extend(body);
        self.input
            .write_all(&packet)
            .await
            .map_err(|_| BROKEN.into())
    }

    async fn receive(&mut self) -> Result<Reply> {
        let len = self.output.read_u32().await.map_err(|_| BROKEN)? as usize;
        if !(5..=MAX_PACKET).contains(&len) {
            return Err(BROKEN.into());
        }
        let kind = self.output.read_u8().await.map_err(|_| BROKEN)?;
        let id = self.output.read_u32().await.map_err(|_| BROKEN)?;
        let mut bytes = vec![0; len - 5];
        self.output
            .read_exact(&mut bytes)
            .await
            .map_err(|_| BROKEN)?;
        Ok(Reply { kind, id, bytes })
    }

    async fn request(&mut self, kind: u8, body: Vec<u8>) -> Result<Reply> {
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        self.send(kind, id, &body).await?;
        let reply = self.receive().await?;
        if reply.id != id {
            return Err(BROKEN.into());
        }
        Ok(reply)
    }

    // Pipeline a bounded number of blocks per round trip. Drain the full batch
    // even for a permission error, so the next operation stays synchronized.
    async fn batch(&mut self, kind: u8, requests: Vec<Vec<u8>>) -> Result<Vec<Reply>> {
        let first = self.next_id;
        let mut replies = Vec::with_capacity(requests.len());
        for body in &requests {
            self.send(kind, self.next_id, body).await?;
            self.next_id = self.next_id.wrapping_add(1);
        }
        for _ in requests {
            replies.push(self.receive().await?);
        }
        Reply::order(&mut replies, first)?;
        Ok(replies)
    }

    async fn finish<T>(&mut self, handle: Vec<u8>, result: Result<T>) -> Result<T> {
        if !matches!(&result, Err(reason) if reason == BROKEN) {
            self.request(CLOSE, handle).await?.expect(STATUS)?;
        }
        result
    }

    pub(super) async fn list(&mut self, path: &str) -> Result<Value> {
        check_path(path)?;
        let handle = self
            .request(OPENDIR, string(path.as_bytes()))
            .await?
            .handle()?;
        let result = self.entries(&handle).await;
        self.finish(handle, result).await
    }

    async fn entries(&mut self, handle: &[u8]) -> Result<Value> {
        let mut entries = Vec::new();
        let mut scanned = 0;
        let limited = 'scan: loop {
            let reply = self.request(READDIR, handle.to_vec()).await?;
            if reply.eof() {
                break false;
            }
            let mut fields = reply.expect(NAME)?;
            let count = fields.number()?;
            if count == 0 {
                break false;
            }
            for _ in 0..count {
                let (name, attrs) = fields.name()?;
                // Include at most two extra records for "." and "..", even
                // when the peer sends nothing but invalid names.
                if scanned == MAX_ENTRIES + 2 {
                    break 'scan true;
                }
                scanned += 1;
                if let Ok(name) = std::str::from_utf8(name) {
                    if valid_name(name) && matches!(attrs.kind, FILE | DIRECTORY) {
                        if entries.len() == MAX_ENTRIES {
                            break 'scan true;
                        }
                        entries.push((attrs.kind == FILE, name.to_owned(), attrs.modified));
                    }
                }
            }
        };
        entries.sort_unstable();
        let items: Vec<_> = entries
            .into_iter()
            .map(|(file, name, modified)| {
                let mut item = json!({"name":name,"directory":!file});
                if let Some(seconds) = modified {
                    item["modifiedAt"] = json!(u64::from(seconds) * 1000);
                }
                item
            })
            .collect();
        Ok(json!({"items":items,"limited":limited}))
    }

    pub(super) async fn read(&mut self, path: &str) -> Result<Vec<u8>> {
        Ok(self.read_part(path, None).await?.0)
    }

    // Only the explicit direct-session operation may preview large logs.
    // Keep normal downloads all-or-error, including their EOF check.
    pub(super) async fn read_window(&mut self, path: &str, tail: bool) -> Result<(Vec<u8>, bool)> {
        self.read_part(path, Some(tail)).await
    }

    async fn read_part(&mut self, path: &str, window: Option<bool>) -> Result<(Vec<u8>, bool)> {
        check_path(path)?;
        let mut args = string(path.as_bytes());
        let attrs = self
            .request(LSTAT, args.clone())
            .await?
            .expect(ATTRS)?
            .attrs()?;
        if attrs.kind != FILE {
            return Err(FAILED.into());
        }
        args.extend(1u32.to_be_bytes()); // SSH_FXF_READ
        args.extend(0u32.to_be_bytes()); // no attributes
        let handle = self.request(OPEN, args).await?.handle()?;
        let result = self.read_file(&handle, window).await;
        self.finish(handle, result).await
    }

    async fn read_file(&mut self, handle: &[u8], window: Option<bool>) -> Result<(Vec<u8>, bool)> {
        let attrs = self
            .request(FSTAT, handle.to_vec())
            .await?
            .expect(ATTRS)?
            .attrs()?;
        if attrs.kind != FILE {
            return Err(FAILED.into());
        }
        let total = attrs.size.ok_or(FAILED)?;
        let length = match window {
            Some(true) => total.min(2_000_000),
            Some(false) => total.min(65536),
            None if total > MAX_FILE as u64 => return Err(TOO_LARGE.into()),
            None => total,
        };
        let start = if window == Some(true) {
            total - length
        } else {
            0
        };
        let size = length as usize;
        let request = |offset: usize, count: usize| {
            let mut args = handle.to_vec();
            args.extend((start + offset as u64).to_be_bytes());
            args.extend((count as u32).to_be_bytes());
            args
        };
        let mut data = Vec::with_capacity(size);
        while data.len() < size {
            let requests = (data.len()..size)
                .step_by(BLOCK)
                .take(WINDOW)
                .map(|offset| request(offset, BLOCK.min(size - offset)))
                .collect();
            for mut reply in self.batch(READ, requests).await? {
                let end = (data.len() + BLOCK).min(size);
                loop {
                    let bytes = reply.expect(DATA)?.string()?;
                    if bytes.is_empty() || bytes.len() > end - data.len() {
                        return Err(BROKEN.into());
                    }
                    data.extend(bytes);
                    if data.len() == end {
                        break;
                    }
                    // A short read is legal. Complete it before the next offset.
                    reply = self
                        .request(READ, request(data.len(), end - data.len()))
                        .await?;
                }
            }
        }
        if window.is_some() {
            return Ok((data, total > length));
        }
        // Detect growth or inconsistent size metadata instead of returning a
        // silently truncated download.
        let tail = self.request(READ, request(size, 1)).await?;
        if !tail.eof() {
            tail.expect(DATA)?;
            return Err(if size == MAX_FILE { TOO_LARGE } else { FAILED }.into());
        }
        Ok((data, false))
    }

    pub(super) async fn upload(&mut self, path: &str, bytes: &[u8]) -> Result<()> {
        check_path(path)?;
        if bytes.len() > MAX_FILE {
            return Err(TOO_LARGE.into());
        }
        let mut args = string(path.as_bytes());
        // SSH_FXF_WRITE | SSH_FXF_CREAT | SSH_FXF_EXCL. No truncation, retry,
        // or deletion of a possibly partial file after a connection failure.
        args.extend(0x2au32.to_be_bytes());
        args.extend(4u32.to_be_bytes()); // SSH_FILEXFER_ATTR_PERMISSIONS
        args.extend(0o600u32.to_be_bytes());
        let handle = match self.request(OPEN, args).await?.handle() {
            Ok(handle) => handle,
            // v3 generally reports EEXIST as SSH_FX_FAILURE. Check only for a
            // more useful error, never as the no-overwrite enforcement.
            Err(reason) if reason == FAILED => {
                let reply = self.request(LSTAT, string(path.as_bytes())).await?;
                return match reply.expect(ATTRS) {
                    Ok(_) => Err(EXISTS.into()),
                    Err(err) if err == BROKEN => Err(err),
                    _ => Err(reason),
                };
            }
            Err(reason) => return Err(reason),
        };
        let result = self.write_file(&handle, bytes).await;
        self.finish(handle, result).await
    }

    async fn write_file(&mut self, handle: &[u8], bytes: &[u8]) -> Result<()> {
        let mut offset = 0u64;
        for batch in bytes.chunks(BLOCK * WINDOW) {
            let requests = batch
                .chunks(BLOCK)
                .map(|chunk| {
                    let mut args = handle.to_vec();
                    args.extend(offset.to_be_bytes());
                    args.extend(string(chunk));
                    offset += chunk.len() as u64;
                    args
                })
                .collect();
            for reply in self.batch(WRITE, requests).await? {
                reply.expect(STATUS)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_absolute_and_unambiguous() {
        for invalid in [
            "", "a", "a/b", "//b", "/a/", "/./a", "/../x", "/a\\b", "/a\0b", "/x\ny",
        ] {
            assert!(check_path(invalid).is_err());
        }
        for valid in ["/", "/.config/app", "/空 格/quote ' $;", "/C:/Users"] {
            check_path(valid).unwrap();
        }
    }

    #[test]
    fn truncated_fields_and_invalid_flags_are_fatal() {
        assert_eq!(Fields(&[0xff; 4]).string().unwrap_err(), BROKEN);
        for flags in [0x10u32, 1, 2, 4, 8, 0x8000_0000] {
            assert!(matches!(Fields(&flags.to_be_bytes()).attrs(), Err(err) if err == BROKEN));
        }
        let mut bytes = 0x8000_0005u32.to_be_bytes().to_vec();
        bytes.extend(987u64.to_be_bytes());
        bytes.extend((FILE | 0o644).to_be_bytes());
        bytes.extend(1u32.to_be_bytes());
        bytes.extend(string(b"extension"));
        bytes.extend(string(b"value"));
        for i in 0..bytes.len() {
            assert!(Fields(&bytes[..i]).attrs().is_err());
        }
        let attrs = Fields(&bytes).attrs().unwrap();
        assert_eq!(attrs.kind, FILE);
        assert_eq!(attrs.size, Some(987));
    }

    #[test]
    fn unexpected_packet_kinds_and_status_text_are_never_file_data() {
        for (code, expected) in [
            (0u32, BROKEN),
            (2, "ssh-sftp-missing"),
            (3, "ssh-sftp-denied"),
            (4, FAILED),
            (7, BROKEN),
        ] {
            let mut bytes = code.to_be_bytes().to_vec();
            bytes.extend(string(b"server-provided message"));
            let reply = Reply {
                kind: STATUS,
                id: 5,
                bytes,
            };
            assert!(matches!(reply.expect(DATA), Err(err) if err == expected));
        }
        let reply = Reply {
            kind: DATA,
            id: 5,
            bytes: string(b"untrusted"),
        };
        assert!(matches!(reply.expect(HANDLE), Err(err) if err == BROKEN));
    }

    #[test]
    fn pipelined_responses_are_associated_exactly_once() {
        let packet = |id| Reply {
            kind: DATA,
            id,
            bytes: vec![],
        };
        let mut batch = [packet(1), packet(u32::MAX), packet(0)];
        Reply::order(&mut batch, u32::MAX).unwrap();
        assert_eq!(batch.map(|reply| reply.id), [u32::MAX, 0, 1]);
        for wrong in [4, 5, 7] {
            assert_eq!(
                Reply::order(&mut [packet(wrong), packet(5)], 5).unwrap_err(),
                BROKEN
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "requires the local OpenSSH sftp-server executable"]
    async fn openssh_subsystem_transfers_and_exclusive_creation() {
        use std::{fs, path::Path, process::Stdio};
        let exe = [
            "/usr/libexec/sftp-server",
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/openssh/sftp-server",
        ]
        .into_iter()
        .find(|path| Path::new(path).is_file())
        .expect("sftp-server required");
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("kp-sftp-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("folder")).unwrap();
        fs::write(root.join(".hidden"), b"hidden").unwrap();
        std::os::unix::fs::symlink(".hidden", root.join("link")).unwrap();
        let mut child = tokio::process::Command::new(exe)
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut client = Sftp::connect(child.stdin.take().unwrap(), child.stdout.take().unwrap())
            .await
            .unwrap();
        let home = root.to_str().unwrap();
        assert_eq!(client.home(), home);
        let mut listing = client.list(home).await.unwrap();
        for item in listing["items"].as_array_mut().unwrap() {
            assert!(item
                .as_object_mut()
                .unwrap()
                .remove("modifiedAt")
                .unwrap()
                .is_u64());
        }
        assert_eq!(
            listing,
            json!({
                "items": [
                    {"name":"folder", "directory":true},
                    {"name":".hidden", "directory":false}
                ],
                "limited":false
            })
        );
        assert_eq!(
            client.read(&format!("{home}/link")).await.unwrap_err(),
            FAILED
        );
        assert_eq!(
            client.read(&format!("{home}/missing")).await.unwrap_err(),
            "ssh-sftp-missing"
        );
        let name = format!("{home}/data x;'$文");
        let bytes: Vec<u8> = (0..(WINDOW * BLOCK + 11))
            .map(|i| (i % 251) as u8)
            .collect();
        client.upload(&name, &bytes).await.unwrap();
        assert_eq!(
            client.upload(&name, b"replacement").await.unwrap_err(),
            EXISTS
        );
        assert_eq!(client.read(&name).await.unwrap(), bytes);
        fs::File::create(&name)
            .unwrap()
            .set_len((MAX_FILE + 1) as u64)
            .unwrap();
        assert_eq!(client.read(&name).await.unwrap_err(), TOO_LARGE);
        fs::write(&name, [vec![1; MAX_FILE], vec![2; 32]].concat()).unwrap();
        let (head, clipped) = client.read_window(&name, false).await.unwrap();
        assert!(clipped);
        assert_eq!(head, vec![1; 65536]);
        let (tail, clipped) = client.read_window(&name, true).await.unwrap();
        assert!(clipped);
        assert_eq!(tail.len(), 2_000_000);
        assert_eq!(&tail[tail.len() - 32..], &[2; 32]);
        assert!(client
            .read_window(&format!("{home}/link"), false)
            .await
            .is_err());
        let empty = format!("{home}/empty");
        client.upload(&empty, b"").await.unwrap();
        assert!(client.read(&empty).await.unwrap().is_empty());
        drop(client);
        assert!(child.wait().await.unwrap().success());
        fs::remove_dir_all(root).unwrap();
    }
}
