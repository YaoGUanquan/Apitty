//! Explicit forward proxy: loopback only, one authorized upstream, no TLS interception.
use super::{Flow, MAX_INPUT, STANDARD, check_origin, har, now, state, web_url};
use crate::model::Variables;
use anyhow::{Context, Result, ensure};
use base64::Engine;
use reqwest::{Method, blocking::Client};
use serde_json::{Value, json};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

const TTL: Duration = Duration::from_secs(900);
const HEADER_LIMIT: usize = 32 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Proxy {
    address: SocketAddr,
    expires_ms: u64,
    session: Arc<Session>,
    listener: thread::JoinHandle<()>,
}

struct Session {
    origin: String,
    auth: String,
    client: Client,
    active: AtomicUsize,
    closed: AtomicBool,
    expires: Instant,
}

impl Session {
    fn running(&self) -> bool {
        Instant::now() < self.expires && !self.closed.load(Ordering::Acquire)
    }
}

impl Proxy {
    pub fn status(&self) -> Value {
        json!({"address":self.address,"origin":self.session.origin,"expires_ms":self.expires_ms,
            "active":self.session.active.load(Ordering::Relaxed)})
    }
}

pub(super) fn start(origin: &str, allowed: &[String]) -> Result<Value> {
    let url = web_url(origin)?;
    ensure!(
        url.path() == "/" && url.query().is_none(),
        "目标仅填写协议、主机和端口"
    );
    let origin = url.origin().ascii_serialization();
    check_origin(&origin, allowed)?;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("无法生成临时凭据"))?;
    let password = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let session = Arc::new(Session {
        auth: format!("Basic {}", STANDARD.encode(format!("apitty:{password}"))),
        origin,
        client: crate::http::client()?,
        active: AtomicUsize::new(0),
        closed: AtomicBool::new(false),
        expires: Instant::now() + TTL,
    });
    let mut log = state()?;
    ensure!(log.proxy.is_none(), "调试代理已启动，请先停止");
    let worker = session.clone();
    let listener = thread::Builder::new()
        .name("apitty-proxy".into())
        .spawn(move || listen(listener, worker))?;
    let proxy = Proxy {
        address,
        expires_ms: now() + TTL.as_millis() as u64,
        session,
        listener,
    };
    let result =
        json!({"proxy":proxy.status(), "proxy_url":format!("http://apitty:{password}@{address}")});
    log.proxy = Some(proxy);
    Ok(result)
}

pub(super) fn stop() -> Result<Value> {
    let proxy = state()?.proxy.take();
    let stopped = proxy.is_some();
    if let Some(proxy) = proxy {
        proxy.session.closed.store(true, Ordering::Release);
        // Release the state lock before joining: expiration also removes the listener.
        proxy.listener.thread().unpark();
        let _ = proxy.listener.join();
    }
    Ok(json!({"stopped":stopped}))
}

fn listen(listener: TcpListener, session: Arc<Session>) {
    // A rapid stop/start cannot exceed the global worker cap while old I/O drains.
    static WORKERS: AtomicUsize = AtomicUsize::new(0);
    while session.running() {
        match listener.accept() {
            Ok((mut socket, peer))
                if peer.ip().is_loopback()
                    && WORKERS
                        .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |n| {
                            (n < 4).then_some(n + 1)
                        })
                        .is_ok() =>
            {
                let worker = session.clone();
                session.active.fetch_add(1, Ordering::Relaxed);
                let result = thread::Builder::new()
                    .name("apitty-relay".into())
                    .spawn(move || {
                        let started = Instant::now();
                        let stamp = now();
                        match handle(&mut socket, &worker) {
                            Ok(Some(mut flow)) if worker.running() => {
                                flow.timestamp = stamp;
                                flow.elapsed_ms = started.elapsed().as_millis() as u64;
                                if let Ok(mut log) = state() {
                                    log.insert(flow);
                                }
                            }
                            Err(_) => {
                                let _ = reject(&mut socket, 502);
                            }
                            _ => {}
                        }
                        worker.active.fetch_sub(1, Ordering::Relaxed);
                        WORKERS.fetch_sub(1, Ordering::Relaxed);
                    });
                if result.is_err() {
                    session.active.fetch_sub(1, Ordering::Relaxed);
                    WORKERS.fetch_sub(1, Ordering::Relaxed);
                }
            }
            Ok((mut socket, _)) => {
                let _ = reject(&mut socket, 503);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                thread::park_timeout(Duration::from_millis(30))
            }
            Err(_) => break,
        }
    }
    if let Ok(mut log) = state()
        && log
            .proxy
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(&p.session, &session))
    {
        log.proxy = None;
    }
}

fn reject(socket: &mut TcpStream, status: u16) -> Result<Option<Flow>> {
    let challenge = if status == 407 {
        "Proxy-Authenticate: Basic realm=\"Apitty\"\r\n"
    } else {
        ""
    };
    write!(
        socket,
        "HTTP/1.1 {status} Rejected\r\n{challenge}Connection: close\r\nContent-Length: 0\r\n\r\n"
    )?;
    Ok(None)
}

fn handle(socket: &mut TcpStream, session: &Session) -> Result<Option<Flow>> {
    socket.set_read_timeout(Some(IO_TIMEOUT))?;
    socket.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut buffer = [0u8; HEADER_LIMIT];
    let mut count = 0;
    let deadline = Instant::now() + IO_TIMEOUT;
    let head = loop {
        if count == buffer.len() || Instant::now() >= deadline || !session.running() {
            return reject(socket, 400);
        }
        let n = socket.read(&mut buffer[count..])?;
        if n == 0 {
            return Ok(None);
        }
        let scan = count.saturating_sub(3);
        count += n;
        if let Some(end) = buffer[scan..count]
            .windows(4)
            .position(|slice| slice == b"\r\n\r\n")
        {
            break end + scan + 4;
        }
    };
    let mut slots = [httparse::EMPTY_HEADER; 96];
    let mut incoming = httparse::Request::new(&mut slots);
    if !matches!(incoming.parse(&buffer[..head]),Ok(httparse::Status::Complete(n)) if n==head) {
        return reject(socket, 400);
    }
    let mut headers = Variables::new();
    for item in incoming.headers.iter() {
        let value = std::str::from_utf8(item.value)?;
        if headers
            .insert(item.name.to_ascii_lowercase(), value.into())
            .is_some()
        {
            return reject(socket, 400);
        }
    }
    if headers.remove("proxy-authorization").as_ref() != Some(&session.auth) {
        return reject(socket, 407);
    }
    let method = incoming.method.context("缺少请求方法")?;
    let target = incoming.path.context("缺少目标")?;
    if method == "CONNECT" {
        if target.contains(['/', '?', '#', '@']) || count != head || !target.contains(':') {
            return reject(socket, 400);
        }
        let remote = web_url(&format!("https://{target}"))?;
        if remote.origin().ascii_serialization() != session.origin {
            return reject(socket, 403);
        }
        return tunnel(socket, remote, session).map(Some);
    }
    if !matches!(
        method,
        "GET" | "POST" | "PUT" | "DELETE" | "PATCH" | "OPTIONS" | "HEAD"
    ) {
        return reject(socket, 405);
    }
    let url = web_url(target)?;
    if url.scheme() != "http" || url.origin().ascii_serialization() != session.origin {
        return reject(socket, 403);
    }
    if headers.contains_key("transfer-encoding")
        || headers.contains_key("upgrade")
        || headers.contains_key("expect")
    {
        return reject(socket, 501);
    }
    let length = headers
        .remove("content-length")
        .map(|s| s.parse::<usize>())
        .transpose()?
        .unwrap_or(0);
    if length > MAX_INPUT / 4 {
        return reject(socket, 413);
    }
    if count - head > length {
        return reject(socket, 400);
    }
    let mut body = vec![0u8; length];
    body[..count - head].copy_from_slice(&buffer[head..count]);
    let mut filled = count - head;
    while filled < length {
        if !session.running() || Instant::now() >= deadline {
            return reject(socket, 408);
        }
        let n = socket.read(&mut body[filled..])?;
        if n == 0 {
            return reject(socket, 400);
        }
        filled += n;
    }
    strip_hop_headers(&mut headers);
    headers.remove("host");
    headers.remove("accept-encoding");
    let mut request = session
        .client
        .request(Method::from_bytes(method.as_bytes())?, url)
        .timeout(Duration::from_secs(15))
        .header("accept-encoding", "identity");
    for (name, value) in &headers {
        request = request.header(name, value);
    }
    if !session.running() {
        return Ok(None);
    }
    let input = har::Message {
        headers,
        body,
        ..Default::default()
    };
    let response = request.body(input.body.clone()).send();
    let mut flow = Flow {
        source: "proxy",
        ..Default::default()
    };
    let Ok(response) = response else {
        reject(socket, 502)?;
        flow.status = Some(502);
        flow.note = "上游请求失败。".into();
        return Ok(har::http(flow, method, target, input, har::Message::default()).ok());
    };
    let status = response.status();
    let response_headers = response.headers().clone();
    let mut output = har::Message::default();
    for (name, value) in &response_headers {
        if let Ok(value) = value.to_str() {
            output.headers.insert(name.to_string(), value.into());
        }
    }
    response
        .take(MAX_INPUT as u64 + 1)
        .read_to_end(&mut output.body)?;
    if output.body.len() > MAX_INPUT {
        reject(socket, 502)?;
        output.incomplete = true;
        flow.note = "上游响应超过 1 MiB，已拒绝转发。".into();
        flow.status = Some(502);
    } else {
        let mut forward = output.headers.clone();
        strip_hop_headers(&mut forward);
        let len = if method == "HEAD" {
            forward
                .get("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        } else {
            output.body.len()
        };
        forward.remove("content-length");
        let mut reply =
            format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {len}\r\n");
        for (key, value) in &response_headers {
            if forward.contains_key(key.as_str())
                && let Ok(value) = value.to_str()
            {
                reply.push_str(&format!("{key}: {value}\r\n"));
            }
        }
        reply.push_str("\r\n");
        socket.write_all(reply.as_bytes())?;
        socket.write_all(&output.body)?;
        flow.status = Some(status.as_u16());
    }
    flow.bytes = (input.body.len() + output.body.len()) as u64;
    Ok(har::http(flow, method, target, input, output).ok())
}

fn strip_hop_headers(headers: &mut Variables) {
    if let Some(connection) = headers.remove("connection") {
        for name in connection.split(',') {
            headers.remove(&name.trim().to_ascii_lowercase());
        }
    }
    for name in [
        "proxy-connection",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
        "keep-alive",
    ] {
        headers.remove(name);
    }
}

fn tunnel(client: &mut TcpStream, remote: Url, session: &Session) -> Result<Flow> {
    let host = remote
        .host_str()
        .context("缺少主机")?
        .trim_matches(['[', ']']);
    let address = (host, remote.port_or_known_default().context("缺少端口")?)
        .to_socket_addrs()?
        .next()
        .context("找不到目标")?;
    ensure!(session.running(), "代理已停止");
    let upstream = TcpStream::connect_timeout(&address, IO_TIMEOUT)?;
    upstream.set_write_timeout(Some(IO_TIMEOUT))?;
    for stream in [&*client, &upstream] {
        stream.set_read_timeout(Some(Duration::from_millis(300)))?;
    }
    client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    let until = Instant::now() + Duration::from_secs(120);
    let pipe = |mut source: &TcpStream, mut destination: &TcpStream| {
        let mut block = [0u8; 8192];
        let mut bytes = 0;
        while session.running() && Instant::now() < until && bytes < 8 * MAX_INPUT {
            let remaining = (8 * MAX_INPUT - bytes).min(block.len());
            match source.read(&mut block[..remaining]) {
                Ok(0) => break,
                Ok(n) => {
                    if destination.write_all(&block[..n]).is_err() {
                        break;
                    }
                    bytes += n;
                }
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    continue;
                }
                Err(_) => break,
            }
        }
        let _ = destination.shutdown(Shutdown::Write);
        bytes
    };
    let bytes = thread::scope(|scope| {
        let inbound = scope.spawn(|| pipe(&upstream, client));
        pipe(client, &upstream) + inbound.join().unwrap_or(0)
    });
    Ok(Flow {
        source: "proxy",
        protocol: "CONNECT".into(),
        target: session.origin.clone(),
        status: Some(200),
        bytes: bytes as u64,
        note: "仅记录隧道元数据，不解密 TLS。".into(),
        ..Default::default()
    })
}
