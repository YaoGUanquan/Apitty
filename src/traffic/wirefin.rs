//! Read-only bridge to Wirefin's GUI HTTP MCP. Never start capture or request raw data.
use super::{Flow, Frame, MAX_EVENTS, check_origin, now, state, web_url};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Read, net::SocketAddr, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Options {
    port: Option<u16>,
    token: Option<String>,
    query: Option<String>,
}

#[derive(Copy, Clone, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) struct Remote {
    id: u64,
    port: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Timeline {
    id: u64,
    token: Option<String>,
}

fn parse_line(line: &str, port: u16) -> Option<Flow> {
    // Wirefin list_flows: #id [proto] service title | server | ms | pkts | flag=...
    // Service, title, process and flags may contain private data. Only keep typed fields.
    let (id, text) = line.strip_prefix('#')?.split_once(" [")?;
    let id: u64 = id.parse().ok()?;
    let (protocol, rest) = text.split_once("] ")?;
    if protocol.len() > 20
        || !protocol
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"./_-".contains(&c))
    {
        return None;
    }
    let (summary, _) = rest.split_once(" | flag=")?;
    let mut parts = summary.rsplit(" | ");
    let packets = parts.next()?.strip_suffix(" pkts")?.parse().ok()?;
    let ms: f64 = parts.next()?.strip_suffix("ms")?.parse().ok()?;
    let address = parts.next()?;
    let endpoint = address.parse::<SocketAddr>().ok().or_else(|| {
        let (host, port) = address.rsplit_once(':')?;
        Some(SocketAddr::new(host.parse().ok()?, port.parse().ok()?))
    })?;
    Some(Flow {
        source: "wirefin",
        remote: Some(Remote { id, port }),
        protocol: protocol.into(),
        timestamp: now(),
        elapsed_ms: ms.round() as u64,
        target: endpoint.to_string(),
        packets,
        note: format!("Wirefin #{id} · 会话元数据"),
        ..Flow::default()
    })
}

fn rpc(
    port: u16,
    token: Option<String>,
    name: &str,
    arguments: Value,
    allowed: &[String],
) -> Result<String> {
    let token = token.unwrap_or_default();
    ensure!(port > 0 && token.len() <= 4096, "Wirefin 参数超出范围");
    let url = web_url(&format!("http://127.0.0.1:{port}/mcp"))?;
    check_origin(&url.origin().ascii_serialization(), allowed)?;
    let mut request = crate::http::client()?
        .post(url)
        .timeout(Duration::from_secs(4))
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}}));
    if !token.is_empty() {
        request = request.bearer_auth(token);
    }
    let response = request
        .send()
        .map_err(|_| anyhow::anyhow!("无法连接本机 Wirefin HTTP MCP，请检查是否已启动"))?;
    ensure!(
        response.status().is_success(),
        "Wirefin HTTP {}，请检查端口和认证",
        response.status().as_u16()
    );
    let mut data = Vec::new();
    response
        .take(256 * 1024 + 1)
        .read_to_end(&mut data)
        .context("Wirefin 响应读取失败")?;
    ensure!(
        data.len() <= 256 * 1024,
        "Wirefin 返回内容过大，请缩小筛选范围"
    );
    let result: Value = serde_json::from_slice(&data).context("Wirefin 未返回有效 JSON")?;
    ensure!(
        result["id"] == 1 && result["result"]["isError"] != true,
        "Wirefin 无法读取会话，请检查已打开的流量来源"
    );
    Ok(result["result"]["content"][0]["text"]
        .as_str()
        .context("Wirefin 响应格式不兼容")?
        .to_owned())
}

pub(super) fn sync(options: Options, allowed: &[String]) -> Result<Value> {
    let port = options.port.unwrap_or(17890);
    let query = options.query.unwrap_or_default();
    ensure!(query.len() <= 256, "Wirefin 查询词最多 256 字节");
    let text = rpc(
        port,
        options.token,
        "list_flows",
        json!({"limit":100,"query":query}),
        allowed,
    )?;
    let mut flows: BTreeMap<_, _> = text
        .lines()
        .filter_map(|line| parse_line(line, port))
        .take(100)
        .map(|flow| ((flow.remote, flow.target.clone()), flow))
        .collect();
    ensure!(
        !flows.is_empty() || text.starts_with("No flows match"),
        "Wirefin 会话格式不兼容"
    );
    let mut log = state()?;
    let count = flows.len();
    for (_, old) in &mut log.rows {
        if old.remote.is_some()
            && let Some(flow) = flows.remove(&(old.remote, old.target.clone()))
        {
            old.elapsed_ms = flow.elapsed_ms;
            old.packets = flow.packets;
            old.timestamp = flow.timestamp;
            old.protocol = flow.protocol;
        }
    }
    for flow in flows.into_values() {
        log.insert(flow);
    }
    Ok(json!({"updated":count,"stored":log.rows.len()}))
}

fn parse_event(line: &str) -> Option<Frame> {
    // Never return summary text, even if Wirefin labels a stream as decrypted.
    let mut parts = line
        .trim_start()
        .strip_prefix('#')?
        .split_ascii_whitespace();
    let frame = parts.next()?.parse().ok()?;
    let mut time = parts.next()?.strip_prefix('+')?;
    if time.is_empty() {
        time = parts.next()?;
    }
    let offset_ms: f64 = time.strip_suffix("ms")?.parse().ok()?;
    if !offset_ms.is_finite() || offset_ms < 0.0 {
        return None;
    }
    let direction = match parts.next()? {
        "→" => "→",
        "←" => "←",
        "↻" => "↻",
        "✕" => "✕",
        _ => return None,
    };
    let bytes = line.rsplit_once(" (")?.1.split_once("B)")?.0.parse().ok()?;
    Some(Frame {
        frame,
        offset_ms,
        direction,
        bytes,
    })
}

pub(super) fn timeline(options: Timeline, allowed: &[String]) -> Result<Value> {
    let (remote, count) = {
        let log = state()?;
        let flow = log.get(options.id)?;
        if !flow.timeline.is_empty() {
            return Ok(
                json!({"events":flow.timeline,"packets":flow.packets,"truncated":flow.packets>flow.timeline.len() as u64}),
            );
        }
        (
            flow.remote.context("仅支持离线抓包和 Wirefin 会话时间线")?,
            flow.packets,
        )
    };
    let text = rpc(
        remote.port,
        options.token,
        "get_flow_timeline",
        json!({"flow_id":remote.id,"max_packets":MAX_EVENTS,"hide_pure_ack":false}),
        allowed,
    )?;
    let events: Vec<_> = text
        .lines()
        .filter_map(parse_event)
        .take(MAX_EVENTS)
        .collect();
    ensure!(
        !events.is_empty() || count == 0,
        "Wirefin 时间线不可用，请重新读取会话"
    );
    Ok(json!({"events":events,"packets":count,"truncated":count>events.len() as u64}))
}
