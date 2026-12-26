//! Bounded, offline IP conversation summaries. No interfaces, drivers or capture privileges.
use super::{Flow, Frame, MAX_BODY, MAX_EVENTS, MAX_ROWS, har};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv6Addr, SocketAddr},
};

#[derive(Clone, Copy)]
struct Endian(bool);

impl Endian {
    fn short(self, b: &[u8]) -> u16 {
        let bytes = [b[0], b[1]];
        if self.0 {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    }
    fn word(self, b: &[u8]) -> u32 {
        let bytes = [b[0], b[1], b[2], b[3]];
        if self.0 {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    }
}
const NET: Endian = Endian(false);

type Key = (u8, SocketAddr, SocketAddr);

#[derive(Default)]
struct Stream {
    data: Vec<u8>,
    next: Option<u32>,
    incomplete: bool,
}

impl Stream {
    fn observe(&mut self, seq: u32, data: &[u8]) {
        if self.incomplete || data.is_empty() {
            return;
        }
        if let Some(expected) = self.next
            && expected != seq
        {
            if expected.wrapping_sub(seq) as usize <= self.data.len() {
                return;
            }
            self.incomplete = true;
            return;
        }
        let bytes = data.len().min(MAX_BODY + 8192 - self.data.len());
        self.data.extend_from_slice(&data[..bytes]);
        self.incomplete = bytes < data.len();
        self.next = Some(seq.wrapping_add(bytes as u32));
    }
}

#[derive(Default)]
struct Conversation {
    start: u64,
    end: u64,
    bytes: u64,
    packets: u64,
    streams: [Stream; 2],
    timeline: Vec<Frame>,
    first_endpoint: Option<SocketAddr>,
}

#[derive(Default)]
struct Capture {
    flows: BTreeMap<Key, Conversation>,
    count: usize,
}

impl Capture {
    fn put(&mut self, link: u16, stamp: u64, frame: &[u8]) -> Result<()> {
        self.count += 1;
        ensure!(self.count <= 40_000, "每次最多分析 40000 帧");
        let Some((proto, src, dst, payload, seq)) = transport(link, frame) else {
            return Ok(());
        };
        let key = (proto, src.min(dst), src.max(dst));
        let flow = self.flows.entry(key).or_insert_with(|| Conversation {
            start: stamp,
            first_endpoint: Some(src),
            ..Default::default()
        });
        flow.start = flow.start.min(stamp);
        flow.end = flow.end.max(stamp);
        flow.packets += 1;
        flow.bytes += frame.len() as u64;
        if flow.timeline.len() < MAX_EVENTS {
            flow.timeline.push(Frame {
                frame: self.count as u64,
                offset_ms: stamp.saturating_sub(flow.start) as f64,
                direction: if flow.first_endpoint == Some(src) {
                    "→"
                } else {
                    "←"
                },
                bytes: frame.len() as u64,
            });
        }
        if let Some(seq) = seq {
            flow.streams[usize::from(src > dst)].observe(seq, payload);
        }
        ensure!(
            self.flows.len() <= MAX_ROWS,
            "文件超过 250 条 IP 会话，请先缩小范围"
        );
        Ok(())
    }

    fn finish(self, source: &'static str) -> Vec<Flow> {
        let mut rows = Vec::new();
        for ((protocol, left, right), flow) in self.flows {
            let (first, second) = if flow.first_endpoint == Some(left) {
                (left, right)
            } else {
                (right, left)
            };
            let net = Flow {
                source,
                protocol: if protocol == 6 { "TCP" } else { "UDP" }.into(),
                target: format!("{first} ↔ {second}"),
                timestamp: flow.start,
                packets: flow.packets,
                elapsed_ms: flow.end.saturating_sub(flow.start),
                bytes: flow.bytes,
                note: "仅含连接元数据。".into(),
                ..Default::default()
            };
            let [forward, reverse] = &flow.streams;
            let record = extract_http(&net, forward, reverse)
                .or_else(|| extract_http(&net, reverse, forward));
            let mut record = record.unwrap_or(net);
            record.timeline = flow.timeline;
            rows.push(record);
        }
        rows.sort_by_key(|row| row.timestamp);
        rows
    }
}

type Packet<'a> = (u8, SocketAddr, SocketAddr, &'a [u8], Option<u32>);

fn transport(link: u16, frame: &[u8]) -> Option<Packet<'_>> {
    let ip = match link {
        1 => {
            let mut at = 14;
            let mut kind = NET.short(frame.get(12..14)?);
            for _ in 0..2 {
                if !matches!(kind, 0x8100 | 0x88a8) {
                    break;
                }
                kind = NET.short(frame.get(at + 2..at + 4)?);
                at += 4;
            }
            if !matches!(kind, 0x0800 | 0x86dd) {
                return None;
            }
            frame.get(at..)?
        }
        0 | 108 => frame.get(4..)?,
        101 | 228 | 229 => frame,
        113 => frame.get(16..)?,
        276 => frame.get(20..)?,
        _ => return None,
    };
    let (proto, src, dst, segment): (u8, IpAddr, IpAddr, &[u8]) = match ip.first()? >> 4 {
        4 if ip.len() >= 20 && NET.short(&ip[6..]) & 0x3fff == 0 => {
            let header = (ip[0] & 15) as usize * 4;
            if header < 20 {
                return None;
            }
            let end = (NET.short(&ip[2..]) as usize).min(ip.len());
            (
                ip[9],
                [ip[12], ip[13], ip[14], ip[15]].into(),
                [ip[16], ip[17], ip[18], ip[19]].into(),
                ip.get(header..end)?,
            )
        }
        6 if ip.len() >= 40 => {
            let addr = |at| {
                IpAddr::V6(Ipv6Addr::from(
                    <[u8; 16]>::try_from(&ip[at..at + 16]).unwrap(),
                ))
            };
            let end = (40 + NET.short(&ip[4..]) as usize).min(ip.len());
            (ip[6], addr(8), addr(24), ip.get(40..end)?)
        }
        _ => return None,
    };
    let (offset, seq) = match proto {
        6 if segment.len() >= 20 && segment[12] >> 4 >= 5 => (
            (segment[12] >> 4) as usize * 4,
            Some(NET.word(&segment[4..])),
        ),
        17 if segment.len() >= 8 => (8, None),
        _ => return None,
    };
    Some((
        proto,
        SocketAddr::new(src, NET.short(segment)),
        SocketAddr::new(dst, NET.short(&segment[2..])),
        segment.get(offset..)?,
        seq,
    ))
}

fn parse_message(
    stream: &Stream,
    head: usize,
    headers: &[httparse::Header<'_>],
) -> Option<har::Message> {
    let mut msg = har::Message::default();
    for header in headers {
        let key = header.name.to_ascii_lowercase();
        if msg
            .headers
            .insert(key, std::str::from_utf8(header.value).ok()?.into())
            .is_some()
        {
            return None;
        }
    }
    let data = stream.data.get(head..)?;
    let expected = match msg.headers.get("content-length") {
        Some(text) => text.parse::<usize>().ok()?,
        None => 0,
    };
    msg.incomplete = msg.headers.contains_key("transfer-encoding")
        || expected > data.len()
        || (stream.incomplete && expected == 0 && !data.is_empty());
    if !msg.incomplete {
        msg.body.extend_from_slice(&data[..expected]);
    }
    Some(msg)
}

fn extract_http(net: &Flow, sender: &Stream, receiver: &Stream) -> Option<Flow> {
    let mut slots = [httparse::EMPTY_HEADER; 64];
    let mut req = httparse::Request::new(&mut slots);
    let httparse::Status::Complete(n) = req.parse(&sender.data).ok()? else {
        return None;
    };
    let input = parse_message(sender, n, req.headers)?;
    let path = req.path?;
    let url = if path.starts_with('/') {
        format!("http://{}{path}", input.headers.get("host")?)
    } else {
        path.into()
    };
    let mut response = har::Message::default();
    let mut response_headers = [httparse::EMPTY_HEADER; 64];
    let mut res = httparse::Response::new(&mut response_headers);
    let mut flow = Flow {
        timestamp: net.timestamp,
        source: net.source,
        bytes: net.bytes,
        packets: net.packets,
        elapsed_ms: net.elapsed_ms,
        note: format!("{} · 首个可识别的明文 HTTP 请求。", net.target),
        ..Default::default()
    };
    if let Ok(httparse::Status::Complete(n)) = res.parse(&receiver.data) {
        flow.status = res.code;
        response = parse_message(receiver, n, res.headers).unwrap_or_default();
    }
    har::http(flow, req.method?, &url, input, response).ok()
}

pub(super) fn parse(data: &[u8]) -> Result<Vec<Flow>> {
    ensure!(data.len() >= 24, "抓包文件头不完整");
    let mut cap = Capture::default();
    if data[..4] == [0x0a, 0x0d, 0x0d, 0x0a] {
        parse_ng(data, &mut cap)?;
        return Ok(cap.finish("pcapng"));
    }
    let (order, divisor) = match data[..4] {
        [0xd4, 0xc3, 0xb2, 0xa1] => (Endian(true), 1_000),
        [0xa1, 0xb2, 0xc3, 0xd4] => (NET, 1_000),
        [0x4d, 0x3c, 0xb2, 0xa1] => (Endian(true), 1_000_000),
        [0xa1, 0xb2, 0x3c, 0x4d] => (NET, 1_000_000),
        _ => bail!("无效的 pcap 或 pcapng 标识"),
    };
    let link = order.word(&data[20..]) as u16;
    let mut input = &data[24..];
    while !input.is_empty() {
        ensure!(input.len() >= 16, "pcap 帧头不完整");
        let stamp = order.word(input) as u64 * 1_000 + (order.word(&input[4..]) / divisor) as u64;
        let bytes = order.word(&input[8..]) as usize;
        input = &input[16..];
        ensure!(bytes <= input.len(), "pcap 帧内容不完整");
        cap.put(link, stamp, &input[..bytes])?;
        input = &input[bytes..];
    }
    Ok(cap.finish("pcap"))
}

fn parse_ng(mut input: &[u8], cap: &mut Capture) -> Result<()> {
    let mut order = NET;
    let mut interfaces = Vec::new();
    while !input.is_empty() {
        ensure!(input.len() >= 12, "pcapng 块头不完整");
        if input[..4] == [0x0a, 0x0d, 0x0d, 0x0a] {
            order = match input[8..12] {
                [0x4d, 0x3c, 0x2b, 0x1a] => Endian(true),
                [0x1a, 0x2b, 0x3c, 0x4d] => NET,
                _ => bail!("pcapng 字节序无效"),
            };
            interfaces.clear();
        }
        let len = order.word(&input[4..]) as usize;
        ensure!(
            len >= 12
                && len.is_multiple_of(4)
                && len <= input.len()
                && order.word(&input[len - 4..]) as usize == len,
            "pcapng 块长度无效"
        );
        let data = &input[8..len - 4];
        match order.word(input) {
            0x0a0d0d0a => ensure!(len >= 28, "pcapng 节头不完整"),
            1 => {
                ensure!(
                    data.len() >= 8 && interfaces.len() < 256,
                    "pcapng 接口无效或超限"
                );
                let mut options = &data[8..];
                let mut ticks = 1_000_000_u64;
                while options.len() >= 4 {
                    let key = order.short(options);
                    let size = order.short(&options[2..]) as usize;
                    if key == 0 {
                        break;
                    }
                    let next = 4 + size.next_multiple_of(4);
                    ensure!(options.len() >= next, "pcapng 接口参数损坏");
                    if key == 9 && size == 1 {
                        let resolution = options[4];
                        let base = if resolution < 128 { 10u64 } else { 2 };
                        ticks = base
                            .checked_pow((resolution & 127) as u32)
                            .context("pcapng 时间精度超限")?;
                    }
                    options = &options[next..];
                }
                interfaces.push((order.short(data), ticks));
            }
            6 => {
                ensure!(data.len() >= 20, "pcapng 数据包头不完整");
                let &(link, ticks) = interfaces
                    .get(order.word(data) as usize)
                    .context("无效的 pcapng 接口引用")?;
                let stamp = (order.word(&data[4..]) as u128) << 32 | order.word(&data[8..]) as u128;
                let bytes = order.word(&data[12..]) as usize;
                ensure!(bytes <= data.len() - 20, "pcapng 数据包长度无效");
                cap.put(
                    link,
                    (stamp * 1000 / u128::from(ticks)) as u64,
                    &data[20..20 + bytes],
                )?;
            }
            3 => {
                let &(link, _) = interfaces.first().context("缺少 pcapng 接口")?;
                ensure!(data.len() >= 4, "pcapng 简单数据包头不完整");
                let bytes = (order.word(data) as usize).min(data.len() - 4);
                cap.put(link, 0, &data[4..4 + bytes])?;
            }
            _ => {}
        }
        input = &input[len..];
    }
    Ok(())
}
