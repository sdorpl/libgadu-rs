//! Warstwa tokio z lokalnym serwerem GG (bez TLS i bez hubu – serwer w ustawieniach).
#![cfg(feature = "tokio")]

use gadu::net::Client;
use gadu::packet::{Decoder, client, proto_uin, server};
use gadu::proto::{Message, Writer};
use gadu::{Config, Event, status};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

async fn next_packet(s: &mut tokio::net::TcpStream, d: &mut Decoder) -> gadu::packet::Packet {
    let mut buf = [0u8; 4096];
    loop {
        if let Some(p) = d.next_packet().unwrap() {
            return p;
        }
        let n = s.read(&mut buf).await.unwrap();
        assert!(n > 0, "klient zamknął połączenie");
        d.push(&buf[..n]);
    }
}

#[tokio::test]
async fn login_and_message_over_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server_task = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut d = Decoder::default();
        s.write_all(&gadu::session::frame(server::WELCOME, &7u32.to_le_bytes()))
            .await
            .unwrap();
        let login = next_packet(&mut s, &mut d).await;
        assert_eq!(login.kind, client::LOGIN);
        assert_eq!(
            Message::parse(&login.body).unwrap().string(35).as_deref(),
            Some("hasło")
        );
        let mut ok = Writer::default();
        ok.varint(1, 0).varint(3, 42).fixed32(4, 1);
        s.write_all(&gadu::session::frame(server::LOGIN_OK, &ok.0))
            .await
            .unwrap();
        let mut t = Writer::default();
        t.bytes(1, &proto_uin(9))
            .varint(2, 8)
            .varint(3, 1)
            .string(5, "cześć");
        s.write_all(&gadu::session::frame(server::TEXT, &t.0))
            .await
            .unwrap();
        let ack = next_packet(&mut s, &mut d).await;
        assert_eq!(ack.kind, client::ACK);
        let text = next_packet(&mut s, &mut d).await;
        assert_eq!(text.kind, client::TEXT);
        assert_eq!(
            Message::parse(&text.body).unwrap().string(5).as_deref(),
            Some("odp")
        );
    });

    let mut cfg = Config::new(42, "hasło");
    cfg.server = Some(("127.0.0.1".into(), port, false));
    let (c, mut events) = Client::start(cfg);
    c.with(|s, now| s.set_status(u32::from(status::AVAIL), "", false, 0, now));
    loop {
        match tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            Event::Message(m) => {
                assert_eq!(m.text.as_deref(), Some("cześć"));
                c.with(|s, _| {
                    s.send_text(9, "odp");
                });
                break;
            }
            Event::Disconnected { .. } => panic!("rozłączono"),
            _ => {}
        }
    }
    tokio::time::timeout(std::time::Duration::from_secs(5), server_task)
        .await
        .unwrap()
        .unwrap();
}

/// Jedno żądanie HTTP z gniazda: nagłówki (małe litery nazw) i treść (`Content-Length`).
async fn read_request(
    s: &mut tokio::net::TcpStream,
    buf: &mut Vec<u8>,
) -> Option<(String, Vec<(String, String)>, Vec<u8>)> {
    let mut tmp = [0u8; 8192];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        let n = s.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8(buf[..end].to_vec()).unwrap();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap().to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let len: usize = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .map_or(0, |(_, v)| v.parse().unwrap());
    buf.drain(..end + 4);
    while buf.len() < len {
        let n = s.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body: Vec<u8> = buf.drain(..len).collect();
    Some((first, headers, body))
}

fn agents(h: &[(String, String)]) -> Vec<&str> {
    h.iter()
        .filter(|(n, _)| n == "user-agent")
        .map(|(_, v)| v.as_str())
        .collect()
}

/// Dwa żądania jednym połączeniem (keep-alive); własny `User-Agent` bez domyślnego, bez
/// własnego – domyślny; treść wysyłana z czytnika i pobierana strumieniowo ponad `MAX_REPLY`.
#[tokio::test]
async fn http_keep_alive_agent_and_streaming() {
    use gadu::net::{DEFAULT_AGENT, Http};
    use gadu::services::{HttpRequest, MAX_REPLY};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let big = MAX_REPLY + 100_000;
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut buf = Vec::new();
        let mut seen = Vec::new();
        for i in 0..4 {
            let (first, headers, body) = read_request(&mut s, &mut buf).await.unwrap();
            let reply: Vec<u8> = if i == 3 {
                vec![b'z'; big]
            } else {
                b"ok".to_vec()
            };
            s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-N: {i}\r\n\r\n",
                    reply.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
            s.write_all(&reply).await.unwrap();
            seen.push((first, headers, body));
        }
        seen
    });
    let http = Http::new();
    let base = format!("http://127.0.0.1:{port}");
    let r = http
        .request(&HttpRequest::new("GET", format!("{base}/a")).header("User-Agent", "GG-Android/1"))
        .await
        .unwrap();
    assert_eq!((r.status, r.body.as_slice()), (200, &b"ok"[..]));
    let r = http
        .request(&HttpRequest::new("PUT", format!("{base}/b")).bytes("text/plain", b"abc".to_vec()))
        .await
        .unwrap();
    assert_eq!(r.header("x-n"), Some("1"));
    let data = vec![5u8; 300_000];
    let r = http
        .send_reader(
            &HttpRequest::new("PUT", format!("{base}/c")),
            "image/jpeg",
            std::io::Cursor::new(data.clone()),
            data.len() as u64,
        )
        .await
        .unwrap();
    assert!(r.ok());
    // Ponad MAX_REPLY: zwykłe żądanie by odmówiło, strumieniowe – do limitu.
    let mut out = Vec::new();
    let st = http
        .download_to(
            &HttpRequest::new("GET", format!("{base}/d")),
            &mut out,
            10 * 1024 * 1024,
        )
        .await
        .unwrap();
    assert_eq!((st.status, st.written, out.len()), (200, big as u64, big));
    let seen = server.await.unwrap();
    assert_eq!(agents(&seen[0].1), vec!["GG-Android/1"]);
    assert_eq!(agents(&seen[1].1), vec![DEFAULT_AGENT]);
    assert_eq!(seen[1].2, b"abc");
    assert!(
        seen[2]
            .1
            .contains(&("content-type".into(), "image/jpeg".into()))
    );
    assert_eq!(seen[2].2, data);
}

/// Limit pobierania: `Content-Length` ponad limit – błąd, plik `.part` usunięty.
#[tokio::test]
async fn download_over_limit_leaves_no_file() {
    use gadu::net::Http;
    use gadu::services::HttpRequest;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                while read_request(&mut s, &mut buf).await.is_some() {
                    let body = vec![1u8; 2000];
                    let _ = s
                        .write_all(
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len())
                                .as_bytes(),
                        )
                        .await;
                    let _ = s.write_all(&body).await;
                }
            });
        }
    });
    let dir = std::env::temp_dir().join(format!("gadu-dl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.bin");
    let req = HttpRequest::new("GET", format!("http://127.0.0.1:{port}/x"));
    let http = Http::new();
    assert!(http.download_file(&req, &path, 1000).await.is_err());
    assert!(!path.exists() && !dir.join("a.bin.part").exists());
    let st = http.download_file(&req, &path, 5000).await.unwrap();
    assert_eq!(st.written, 2000);
    assert_eq!(std::fs::read(&path).unwrap().len(), 2000);
    std::fs::remove_dir_all(&dir).unwrap();
}
