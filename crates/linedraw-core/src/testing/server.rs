//! 本機 TCP 假伺服器：把 `FakeLine` 包成真的 HTTP/1.1 伺服器（支援 keep-alive）。
//! 用於「真的 reqwest 打真的 socket」的端對端測試，以及 `tauri dev` 的 mock 模式。

use super::fake_line::{FakeLine, Req, Wire};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

pub struct FakeServer {
    pub addr: SocketAddr,
    pub fake: Arc<FakeLine>,
    stop: CancellationToken,
}

impl FakeServer {
    pub async fn start(fake: Arc<FakeLine>) -> std::io::Result<FakeServer> {
        Self::start_on(fake, "127.0.0.1:0").await
    }

    pub async fn start_on(fake: Arc<FakeLine>, bind: &str) -> std::io::Result<FakeServer> {
        let listener = TcpListener::bind(bind).await?;
        let addr = listener.local_addr()?;
        fake.set_base(&format!("http://{addr}"));
        let stop = CancellationToken::new();
        let (f, s) = (fake.clone(), stop.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = s.cancelled() => break,
                    r = listener.accept() => {
                        let Ok((sock, _)) = r else { continue };
                        let (f, s) = (f.clone(), s.clone());
                        tokio::spawn(async move { let _ = serve_conn(sock, f, s).await; });
                    }
                }
            }
        });
        Ok(FakeServer { addr, fake, stop })
    }

    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn read_request(sock: &mut TcpStream, buf: &mut Vec<u8>) -> Option<Req> {
    // 讀到標頭結束
    let header_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        let mut tmp = [0u8; 4096];
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > 1_000_000 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = Vec::new();
    let mut content_length: Option<usize> = None;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
            if k == "content-length" {
                content_length = v.parse().ok();
            }
            headers.push((k, v));
        }
    }
    let body_start = header_end + 4;
    let need = content_length.unwrap_or(0);
    while buf.len() < body_start + need {
        let mut tmp = [0u8; 4096];
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body = buf[body_start..body_start + need].to_vec();
    buf.drain(..body_start + need);
    let (path, raw_query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.clone(), String::new()),
    };
    let query = url::form_urlencoded::parse(raw_query.as_bytes()).into_owned().collect();
    Some(Req { method, path, query, raw_query, headers, body, has_content_length: content_length.is_some() })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        301 => "Moved Permanently",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        411 => "Length Required",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

async fn serve_conn(mut sock: TcpStream, fake: Arc<FakeLine>, stop: CancellationToken) -> std::io::Result<()> {
    let mut buf = Vec::new();
    loop {
        let Some(req) = (tokio::select! { r = read_request(&mut sock, &mut buf) => r, _ = stop.cancelled() => None }) else { return Ok(()) };
        let mut wire = fake.handle(&req);
        loop {
            match wire {
                Wire::Delay(d, inner) => {
                    tokio::time::sleep(d).await;
                    wire = *inner;
                }
                Wire::Hang => {
                    stop.cancelled().await;
                    return Ok(());
                }
                Wire::Drop => {
                    let _ = sock.shutdown().await;
                    return Ok(());
                }
                Wire::Respond(rep) => {
                    let mut out = format!("HTTP/1.1 {} {}\r\n", rep.status, reason(rep.status));
                    for (k, v) in &rep.headers {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str(&format!("Date: {}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n", fake.date_header(), rep.body.len()));
                    sock.write_all(out.as_bytes()).await?;
                    sock.write_all(&rep.body).await?;
                    break;
                }
            }
        }
    }
}
