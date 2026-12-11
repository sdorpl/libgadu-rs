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
