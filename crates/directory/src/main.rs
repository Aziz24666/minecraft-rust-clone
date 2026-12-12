use std::{collections::HashMap, sync::Arc, time::Duration};

use rustcraft_core::ServerInfo;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
    time::Instant,
};

type Registry = Arc<Mutex<HashMap<String, (ServerInfo, Instant)>>>;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let bind = argument_value("--bind").unwrap_or_else(|| "0.0.0.0:27600".to_owned());
    let listener = TcpListener::bind(&bind).await?;
    let registry: Registry = Arc::new(Mutex::new(HashMap::new()));
    println!("Rustcraft server directory listening on {}", listener.local_addr()?);
    loop {
        let (stream, _) = listener.accept().await?;
        let registry = Arc::clone(&registry);
        tokio::spawn(async move {
            let _ = handle_client(stream, registry).await;
        });
    }
}

fn argument_value(flag: &str) -> Option<String> {
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == flag {
            return arguments.next();
        }
    }
    None
}

async fn handle_client(mut stream: TcpStream, registry: Registry) -> std::io::Result<()> {
    let mut bytes = vec![0u8; 8_192];
    let length = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut bytes)).await??;
    if length == 0 {
        return Ok(());
    }
    bytes.truncate(length);
    let Some(header_end) = find_bytes(&bytes, b"\r\n\r\n") else {
        return respond(&mut stream, 400, "Bad Request", b"{}").await;
    };
    let headers = String::from_utf8_lossy(&bytes[..header_end]);
    let mut lines = headers.lines();
    let request = lines.next().unwrap_or_default().to_owned();
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let content_length = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    drop(lines);
    drop(headers);
    if content_length > 4_096 {
        return respond(&mut stream, 413, "Payload Too Large", b"{}").await;
    }
    let body_start = header_end + 4;
    while bytes.len().saturating_sub(body_start) < content_length {
        let mut extra = [0u8; 4_096];
        let read = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut extra)).await??;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&extra[..read]);
    }
    let body_end = (body_start + content_length).min(bytes.len());
    let body = &bytes[body_start..body_end];

    match (method.as_str(), path.as_str()) {
        ("GET", "/servers") => {
            let listing = {
                let mut servers = registry.lock().await;
                servers.retain(|_, (_, seen)| seen.elapsed() < Duration::from_secs(45));
                servers.values().map(|(info, _)| info.clone()).collect::<Vec<_>>()
            };
            let json = serde_json::to_vec(&listing).unwrap_or_else(|_| b"[]".to_vec());
            respond(&mut stream, 200, "OK", &json).await
        }
        ("POST", "/register") => {
            let Ok(mut info) = serde_json::from_slice::<ServerInfo>(body) else {
                return respond(&mut stream, 400, "Bad Request", b"{\"error\":\"invalid server info\"}").await;
            };
            info.name = info.name.chars().filter(|c| !c.is_control()).take(48).collect();
            info.address = info.address.chars().filter(|c| !c.is_whitespace() && !c.is_control()).take(128).collect();
            if info.name.is_empty() || !info.address.contains(':') || info.max_players == 0 || info.max_players > 64 {
                return respond(&mut stream, 400, "Bad Request", b"{\"error\":\"invalid server address or capacity\"}").await;
            }
            info.players = info.players.min(info.max_players);
            registry.lock().await.insert(info.address.clone(), (info, Instant::now()));
            respond(&mut stream, 200, "OK", b"{\"registered\":true}").await
        }
        _ => respond(&mut stream, 404, "Not Found", b"{}").await,
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

async fn respond(stream: &mut TcpStream, status: u16, reason: &str, body: &[u8]) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}
