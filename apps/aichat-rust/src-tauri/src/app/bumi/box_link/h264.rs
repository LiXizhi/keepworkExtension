use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::HTTP_PORT;

const MAX_HEADER: usize = 16 * 1024;
const MAX_AU: usize = 4 * 1024 * 1024;

/// The box sends one Annex-B access unit in each HTTP chunk. Reqwest may join
/// adjacent chunks, so the AU boundary has to be read from the wire here.
pub(super) struct Stream {
    socket: TcpStream,
    buffered: Vec<u8>,
}

pub(super) async fn open(ip: Ipv4Addr, key: &str) -> Result<Stream, String> {
    let mut socket = timeout(Duration::from_secs(3), TcpStream::connect((ip, HTTP_PORT)))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| format!("无法打开盒子摄像头 {ip}:{HTTP_PORT}。"))?;
    let auth = if key.is_empty() {
        String::new()
    } else {
        format!("X-Box-Key: {key}\r\n")
    };
    let request = format!(
        "GET /api/stream.h264?fps=25&bps=2000000 HTTP/1.1\r\nHost: {ip}:{HTTP_PORT}\r\n{auth}Accept: video/h264\r\nConnection: close\r\n\r\n"
    );
    timeout(Duration::from_secs(3), socket.write_all(request.as_bytes()))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or("无法请求盒子的 H.264 视频。")?;
    let mut stream = Stream {
        socket,
        buffered: Vec::new(),
    };
    let mut header = Vec::new();
    loop {
        if header.len() >= MAX_HEADER {
            return Err("盒子摄像头响应头超出大小限制。".into());
        }
        let byte = timeout(Duration::from_secs(5), stream.socket.read_u8())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or("盒子的 H.264 摄像头握手失败。")?;
        header.push(byte);
        if header.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let text = std::str::from_utf8(&header).map_err(|_| "盒子摄像头响应头无效。")?;
    let mut lines = text.split("\r\n");
    let status = lines.next().unwrap_or_default();
    let code = status
        .strip_prefix("HTTP/1.1 ")
        .or_else(|| status.strip_prefix("HTTP/1.0 "))
        .and_then(|status| status.get(..3))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("盒子的 H.264 摄像头握手失败。")?;
    match code {
        200 => {}
        401 | 403 => return Err("盒子需要正确的配对码。".into()),
        code => return Err(format!("盒子摄像头返回 HTTP {code}。")),
    }
    let chunked = lines.any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.eq_ignore_ascii_case("transfer-encoding")
                && value.trim().eq_ignore_ascii_case("chunked")
        })
    });
    if !chunked {
        return Err("盒子的 H.264 视频没有使用 chunked 传输。".into());
    }
    Ok(stream)
}

impl Stream {
    async fn fill(&mut self) -> Result<bool, String> {
        let mut buffer = [0; 16 * 1024];
        let count = self
            .socket
            .read(&mut buffer)
            .await
            .map_err(|_| "盒子的 H.264 视频传输中断。")?;
        if count == 0 {
            return Ok(false);
        }
        self.buffered.extend_from_slice(&buffer[..count]);
        Ok(true)
    }

    async fn line(&mut self) -> Result<Option<String>, String> {
        loop {
            if let Some(end) = self.buffered.windows(2).position(|pair| pair == b"\r\n") {
                if end > 64 {
                    return Err("盒子的 H.264 分块头无效。".into());
                }
                let line = self.buffered.drain(..end + 2).collect::<Vec<_>>();
                return String::from_utf8(line[..line.len() - 2].to_vec())
                    .map(Some)
                    .map_err(|_| "盒子的 H.264 分块头无效。".into());
            }
            if self.buffered.len() > 66 || !self.fill().await? {
                return Ok(None);
            }
        }
    }

    async fn exact(&mut self, size: usize) -> Result<Option<Vec<u8>>, String> {
        while self.buffered.len() < size {
            if !self.fill().await? {
                return Ok(None);
            }
        }
        Ok(Some(self.buffered.drain(..size).collect()))
    }

    pub(super) async fn next(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(line) = self.line().await? else {
            return Err("盒子的 H.264 视频分块不完整。".into());
        };
        let size = usize::from_str_radix(line.split(';').next().unwrap_or_default().trim(), 16)
            .map_err(|_| "盒子的 H.264 分块大小无效。")?;
        if size == 0 {
            // Consume optional trailers before reporting an orderly EOF.
            while self.line().await?.is_some_and(|line| !line.is_empty()) {}
            return Ok(None);
        }
        if size > MAX_AU {
            return Err("盒子的 H.264 视频帧超出大小限制。".into());
        }
        let au = self
            .exact(size)
            .await?
            .ok_or("盒子的 H.264 视频帧不完整。")?;
        if self.exact(2).await?.as_deref() != Some(b"\r\n") {
            return Err("盒子的 H.264 分块边界无效。".into());
        }
        Ok(Some(au))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn coalesced_chunks_still_produce_complete_access_units() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = socket.read(&mut request).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n\x00\x00\x00\x01\x09\r\n3;fixture=1\r\nabc\r\n0\r\n\r\n")
                .await
                .unwrap();
        });
        let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        socket
            .write_all(b"GET /api/stream.h264 HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        let mut buffered = Vec::new();
        while !buffered.ends_with(b"\r\n\r\n") {
            buffered.push(socket.read_u8().await.unwrap());
        }
        let mut stream = Stream {
            socket,
            buffered: Vec::new(),
        };
        assert_eq!(stream.next().await.unwrap(), Some(vec![0, 0, 0, 1, 9]));
        assert_eq!(stream.next().await.unwrap(), Some(b"abc".to_vec()));
        assert_eq!(stream.next().await.unwrap(), None);
        server.await.unwrap();
    }
}
