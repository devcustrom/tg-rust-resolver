//! Минимальный DNS-сервер (UDP + TCP) — режим `serve`.
//!
//! Нужен, когда `/etc/hosts` не дотягивается до клиентов (например, до
//! контейнеров Docker). Для наших доменов отдаём заведомо живой IP,
//! всё остальное форвардим апстриму без изменений.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, RwLock};
use std::time::Duration;

const TYPE_A: u16 = 1;
const TYPE_AAAA: u16 = 28;

/// Прочитанное DNS-имя и смещение за ним в исходном сообщении.
fn read_name(msg: &[u8], start: usize) -> Result<(String, usize), String> {
    let mut offset = start;
    let mut labels: Vec<String> = Vec::new();
    let mut end_offset: Option<usize> = None;
    let mut hops = 0;

    loop {
        if offset >= msg.len() {
            return Err("обрезанное имя".to_string());
        }
        let len = msg[offset];
        if len & 0xC0 == 0xC0 {
            if offset + 1 >= msg.len() {
                return Err("битый указатель сжатия".to_string());
            }
            let ptr = (((len & 0x3F) as usize) << 8) | msg[offset + 1] as usize;
            hops += 1;
            if hops > 16 {
                return Err("цикл сжатия".to_string());
            }
            if end_offset.is_none() {
                end_offset = Some(offset + 2);
            }
            if ptr >= msg.len() {
                return Err("указатель сжатия за пределами сообщения".to_string());
            }
            offset = ptr;
            continue;
        }
        let next = offset + 1;
        if len == 0 {
            if end_offset.is_none() {
                end_offset = Some(next);
            }
            break;
        }
        let stop = next + len as usize;
        if stop > msg.len() {
            return Err("обрезанная метка".to_string());
        }
        labels.push(String::from_utf8_lossy(&msg[next..stop]).to_string());
        offset = stop;
    }

    Ok((
        labels.join(".").to_ascii_lowercase(),
        end_offset.unwrap_or(offset),
    ))
}

pub struct Question {
    pub name: String,
    pub qtype: u16,
    /// Смещение за пределами вопроса (имя + тип + класс).
    pub end: usize,
}

pub fn parse_question(msg: &[u8]) -> Result<Question, String> {
    if msg.len() < 12 {
        return Err("короткое сообщение".to_string());
    }
    let (name, after_name) = read_name(msg, 12)?;
    if after_name + 4 > msg.len() {
        return Err("обрезанный вопрос".to_string());
    }
    let qtype = u16::from_be_bytes([msg[after_name], msg[after_name + 1]]);
    Ok(Question {
        name,
        qtype,
        end: after_name + 4,
    })
}

/// Собирает ответ: та же секция вопроса + A-записи.
/// Пустой `ips` даёт NODATA (для AAAA-запросов — «адресов нет»).
pub fn build_response(query: &[u8], ips: &[Ipv4Addr], ttl: u32) -> Result<Vec<u8>, String> {
    let question = parse_question(query)?;

    let mut out: Vec<u8> = Vec::with_capacity(query.len() + 32 + ips.len() * 16);
    out.extend_from_slice(&query[0..2]); // transaction id

    let flags_in = u16::from_be_bytes([query[2], query[3]]);
    let opcode = flags_in & 0x7800;
    let rd = flags_in & 0x0100;
    // QR=1, AA=1, RD копируем, RA=1, RCODE=0
    let flags_out: u16 = 0x8000 | opcode | 0x0400 | rd | 0x0080;
    out.extend_from_slice(&flags_out.to_be_bytes());

    out.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    out.extend_from_slice(&(ips.len() as u16).to_be_bytes()); // ANCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    out.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT

    // Секция вопроса — байт в байт из запроса.
    out.extend_from_slice(&query[12..question.end]);

    for ip in ips {
        out.extend_from_slice(&[0xC0, 0x0C]); // указатель на имя вопроса (offset 12)
        out.extend_from_slice(&TYPE_A.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes()); // IN
        out.extend_from_slice(&ttl.to_be_bytes());
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&ip.octets());
    }

    Ok(out)
}

fn is_truncated(response: &[u8]) -> bool {
    response.len() >= 4 && (u16::from_be_bytes([response[2], response[3]]) & 0x0200) != 0
}

fn forward_udp(query: &[u8], upstream: SocketAddr, timeout: Duration) -> Option<Vec<u8>> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_read_timeout(Some(timeout)).ok()?;
    socket.set_write_timeout(Some(timeout)).ok()?;
    socket.send_to(query, upstream).ok()?;
    let mut buf = vec![0u8; 4096];
    let (len, _) = socket.recv_from(&mut buf).ok()?;
    buf.truncate(len);
    Some(buf)
}

fn forward_tcp(query: &[u8], upstream: SocketAddr, timeout: Duration) -> Option<Vec<u8>> {
    let mut stream = TcpStream::connect_timeout(&upstream, timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    let len = query.len() as u16;
    stream.write_all(&len.to_be_bytes()).ok()?;
    stream.write_all(query).ok()?;
    stream.flush().ok()?;

    let mut len_buf = [0u8; 2];
    stream.read_exact(&mut len_buf).ok()?;
    let resp_len = u16::from_be_bytes(len_buf) as usize;
    let mut body = vec![0u8; resp_len];
    stream.read_exact(&mut body).ok()?;
    Some(body)
}

/// Форвардинг запроса апстримам: UDP, при обрезке — повтор по TCP.
pub fn forward(query: &[u8], upstreams: &[SocketAddr], timeout: Duration) -> Option<Vec<u8>> {
    for upstream in upstreams {
        if let Some(response) = forward_udp(query, *upstream, timeout) {
            if is_truncated(&response) {
                if let Some(full) = forward_tcp(query, *upstream, timeout) {
                    return Some(full);
                }
            }
            return Some(response);
        }
    }
    None
}

/// Собирает ответ на запрос: свои домены — из карты, остальное — апстрим.
pub fn answer(
    query: &[u8],
    overrides: &HashMap<String, Vec<Ipv4Addr>>,
    upstreams: &[SocketAddr],
    ttl: u32,
    timeout: Duration,
) -> Option<Vec<u8>> {
    if let Ok(question) = parse_question(query) {
        if let Some(ips) = overrides.get(&question.name) {
            match question.qtype {
                TYPE_A => return build_response(query, ips, ttl).ok(),
                TYPE_AAAA => {
                    // IPv6 на хосте не работает — отвечаем «адресов нет»,
                    // чтобы клиент не тратил время на мёртвый v6.
                    return build_response(query, &[], ttl).ok();
                }
                _ => {}
            }
        }
    }
    forward(query, upstreams, timeout)
}

/// Запускает DNS-сервер: UDP и TCP на каждом из адресов.
///
/// Один адрес (127.0.0.1) — для хостовых процессов, второй (например,
/// 172.18.0.1 — адрес docker_gwbridge) — для контейнеров: изнутри контейнера
/// имя резолвится через DNS-сервер хоста.
pub fn serve(
    listen: &[SocketAddr],
    overrides: Arc<RwLock<HashMap<String, Vec<Ipv4Addr>>>>,
    upstreams: Vec<SocketAddr>,
    ttl: u32,
    timeout: Duration,
) -> Result<(), String> {
    let mut handles = Vec::new();

    for addr in listen {
        let udp = UdpSocket::bind(*addr).map_err(|e| format!("не удалось занять {addr}: {e}"))?;
        let tcp = TcpListener::bind(*addr).map_err(|e| format!("не удалось занять {addr}: {e}"))?;
        println!("tg-resolver: DNS слушает {addr}");

        let udp_overrides = Arc::clone(&overrides);
        let udp_upstreams = upstreams.clone();
        handles.push(std::thread::spawn(move || {
            let mut buf = vec![0u8; 4096];
            loop {
                let (len, peer) = match udp.recv_from(&mut buf) {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("tg-resolver: udp read error: {e}");
                        continue;
                    }
                };
                let query = buf[..len].to_vec();
                let overrides = Arc::clone(&udp_overrides);
                let upstreams = udp_upstreams.clone();
                let socket = udp.try_clone().ok();
                std::thread::spawn(move || {
                    let map = overrides.read().map(|m| m.clone()).unwrap_or_default();
                    if let Some(response) = answer(&query, &map, &upstreams, ttl, timeout) {
                        if let Some(socket) = socket {
                            let _ = socket.send_to(&response, peer);
                        }
                    }
                });
            }
        }));

        let tcp_overrides = Arc::clone(&overrides);
        let tcp_upstreams = upstreams.clone();
        handles.push(std::thread::spawn(move || {
            for stream in tcp.incoming() {
                let stream = match stream {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("tg-resolver: tcp accept error: {e}");
                        continue;
                    }
                };
                let overrides = Arc::clone(&tcp_overrides);
                let upstreams = tcp_upstreams.clone();
                std::thread::spawn(move || {
                    let _ = handle_tcp(stream, &overrides, &upstreams, ttl, timeout);
                });
            }
        }));
    }

    println!("tg-resolver: апстримы: {upstreams:?}");
    for handle in handles {
        let _ = handle.join();
    }
    Ok(())
}

fn handle_tcp(
    mut stream: TcpStream,
    overrides: &Arc<RwLock<HashMap<String, Vec<Ipv4Addr>>>>,
    upstreams: &[SocketAddr],
    ttl: u32,
    timeout: Duration,
) -> Option<Vec<u8>> {
    stream.set_read_timeout(Some(timeout)).ok()?;
    let mut len_buf = [0u8; 2];
    stream.read_exact(&mut len_buf).ok()?;
    let len = u16::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 65535 {
        return None;
    }
    let mut query = vec![0u8; len];
    stream.read_exact(&mut query).ok()?;

    let map = overrides.read().map(|m| m.clone()).unwrap_or_default();
    let response = answer(&query, &map, upstreams, ttl, timeout)?;

    let mut framed = Vec::with_capacity(response.len() + 2);
    framed.extend_from_slice(&(response.len() as u16).to_be_bytes());
    framed.extend_from_slice(&response);
    stream.write_all(&framed).ok()?;
    stream.flush().ok()?;
    Some(response)
}
