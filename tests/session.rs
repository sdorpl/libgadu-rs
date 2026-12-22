//! Sesja z serwerem w pamięci: przebieg jak w kliencie GG na Androida.

use gadu::messages::{self as msg, MAGIC_XOR};
use gadu::packet::{Decoder, Packet, client, proto_uin, server};
use gadu::proto::{Message, Writer};
use gadu::session::{ConnectionError, PING_WATCHDOG_MS, Phase, RECONNECT_FIRST_MS};
use gadu::{Action, Config, Event, Session, status};

fn frame(kind: u32, body: &[u8]) -> Vec<u8> {
    gadu::session::frame(kind, body)
}

/// Pakiety wysłane przez sesję od ostatniego wywołania (pozostałe akcje – osobno).
fn drain(s: &mut Session) -> (Vec<Packet>, Vec<Action>) {
    let mut d = Decoder::default();
    let mut other = Vec::new();
    while let Some(a) = s.poll_action() {
        match a {
            Action::Send(b) => d.push(&b),
            a => other.push(a),
        }
    }
    let mut out = Vec::new();
    while let Some(p) = d.next_packet().unwrap() {
        out.push(p);
    }
    (out, other)
}

fn events(s: &mut Session) -> Vec<Event> {
    std::iter::from_fn(|| s.poll_event()).collect()
}

fn logged_in(contacts: Vec<(u32, u32)>) -> Session {
    let mut cfg = Config::new(1234, "tajne");
    cfg.installation_id = Some("inst".into());
    cfg.uid = Some("dev".into());
    cfg.contacts = contacts;
    let mut s = Session::new(cfg);
    s.set_status(u32::from(status::AVAIL), "opis", false, 0, 0);
    let (_, a) = drain(&mut s);
    let Action::HubRequest { url } = &a[0] else {
        panic!("{a:?}")
    };
    assert!(
        url.contains("&tls2=1&version=GG-Android%2F4.39.16%20%28OS%3B"),
        "{url}"
    );
    assert!(url.ends_with("&fmnumber=1234"), "{url}");
    s.hub_reply(Ok("0 1 127.0.0.1:443 127.0.0.1"), 0);
    let (_, a) = drain(&mut s);
    assert_eq!(
        a,
        vec![Action::Connect {
            host: "127.0.0.1".into(),
            port: 443,
            tls: true
        }]
    );
    s.connected();
    let mut w = Writer::default();
    w.varint(1, 0x1234_5678)
        .varint(2, u64::from(0x1234_5678 ^ MAGIC_XOR ^ 7));
    s.receive(&frame(server::WELCOME_PROTO, &w.0), 1);
    let (p, _) = drain(&mut s);
    assert_eq!(p[0].kind, client::LOGIN);
    let m = Message::parse(&p[0].body).unwrap();
    assert_eq!(m.bytes(2), Some(&proto_uin(1234)[..]));
    assert_eq!(m.int(4), Some(5));
    assert_eq!(
        m.string(7).as_deref(),
        Some(gadu::session::detected_user_agent().as_str())
    );
    assert_eq!(m.int(8), Some(0x4004)); // dostępny z opisem + flaga opisu
    assert_eq!(m.string(9).as_deref(), Some("opis"));
    assert_eq!(m.int(21), Some(7));
    assert_eq!(m.int(26), Some(431_234_510_420 | 0x20_0000)); // TLS
    assert_eq!(m.int(27), Some(262_160));
    assert_eq!(m.string(29).as_deref(), Some("inst"));
    assert_eq!(m.string(34).as_deref(), Some("dev"));
    assert_eq!(m.string(35).as_deref(), Some("tajne"));
    let mut w = Writer::default();
    w.varint(1, 0).varint(3, 1234).fixed32(4, 1000);
    s.receive(&frame(server::LOGIN_OK, &w.0), 2);
    assert!(s.is_online());
    s
}

#[test]
fn login_notify_and_messages() {
    let mut s = logged_in(vec![(77, 3)]);
    let (p, _) = drain(&mut s);
    assert_eq!(p[0].kind, client::NOTIFY);
    assert_eq!(
        p[0].body,
        msg::cli_notify(&[(gadu::packet::UserId::Uin(77), 3)])
    );
    let ev = events(&mut s);
    assert!(ev.contains(&Event::LoggedIn {
        uin: 1234,
        server_time_ms: 1_000_000
    }));

    // wiadomość – zdarzenie i potwierdzenie rodzaju 1 z „zrozumiane”
    let mut w = Writer::default();
    w.bytes(1, &proto_uin(77))
        .varint(2, 8)
        .varint(3, 5)
        .fixed32(4, 50)
        .string(5, " hej ")
        .fixed64(9, 900);
    s.receive(&frame(server::TEXT, &w.0), 3);
    let (p, _) = drain(&mut s);
    assert_eq!(p[0].kind, client::ACK);
    assert_eq!(p[0].body, msg::cli_ack(1, 5, true));
    let Event::Message(t) = &events(&mut s)[0] else {
        panic!()
    };
    assert_eq!(t.text.as_deref(), Some("hej"));
    assert_eq!((t.mid, t.time_ms, t.own), (900, 50_000, false));
    assert_eq!(s.config().last_known_msg_id, 900);

    // pusta wiadomość – potwierdzenie z 0, bez zdarzenia
    let mut w = Writer::default();
    w.bytes(1, &proto_uin(77)).varint(2, 8).varint(3, 6);
    s.receive(&frame(server::TEXT, &w.0), 3);
    assert_eq!(drain(&mut s).0[0].body, msg::cli_ack(1, 6, false));
    assert!(events(&mut s).is_empty());

    // wysyłanie: numer 1 → flagi 0x08
    let seq = s.send_text(77, "cześć").unwrap();
    let (p, _) = drain(&mut s);
    assert_eq!(p[0].kind, client::TEXT);
    let m = Message::parse(&p[0].body).unwrap();
    assert_eq!(
        (m.int(2), m.int(3), m.string(5).as_deref()),
        (Some(8), Some(u64::from(seq)), Some("cześć"))
    );
}

#[test]
fn acks_for_server_items() {
    let mut s = logged_in(vec![]);
    drain(&mut s);
    events(&mut s);
    let mut w = Writer::default();
    w.varint(1, 2)
        .varint(2, 9)
        .string(3, "{}")
        .string(4, "vegas/roulette_result");
    s.receive(&frame(server::EVENT, &w.0), 3);
    let mut w = Writer::default();
    w.varint(1, 2).varint(2, 11).varint(3, 0x7d).varint(4, 1);
    s.receive(&frame(server::ERROR, &w.0), 3);
    let mut w = Writer::default();
    w.bytes(1, &proto_uin(5)).varint(3, 12).fixed64(7, 1);
    s.receive(&frame(server::TEXT_DELETE, &w.0), 3);
    let mut w = Writer::default();
    w.bytes(1, &proto_uin(5))
        .varint(3, 13)
        .string(5, "f")
        .varint(7, 10);
    s.receive(&frame(server::MEDIA, &w.0), 3);
    let acks: Vec<Vec<u8>> = drain(&mut s).0.into_iter().map(|p| p.body).collect();
    assert_eq!(
        acks,
        vec![
            msg::cli_ack(6, 9, true),
            msg::cli_ack(5, 11, true),
            msg::cli_ack(10, 12, true),
            msg::cli_ack(9, 13, false)
        ]
    );
    let ev = events(&mut s);
    assert_eq!(ev.len(), 4);
}

#[test]
fn dcc7_is_rejected_and_unknown_named() {
    let mut s = logged_in(vec![]);
    drain(&mut s);
    let mut body = 0x1122u64.to_le_bytes().to_vec();
    body.extend_from_slice(&55u32.to_le_bytes());
    body.extend_from_slice(&[0; 20]);
    s.receive(&frame(server::DCC7_NEW, &body), 3);
    let p = &drain(&mut s).0[0];
    assert_eq!(p.kind, client::DCC7_REJECT);
    assert_eq!(&p.body[..4], &55u32.to_le_bytes());
    assert_eq!(&p.body[4..12], &0x1122u64.to_le_bytes());
    assert_eq!(&p.body[12..], &6u32.to_le_bytes());
    events(&mut s);
    s.receive(&frame(0x53, &[]), 3);
    assert_eq!(
        events(&mut s),
        vec![Event::Unknown {
            kind: 0x53,
            name: Some("SRV_CONFERENCE_CLOSED")
        }]
    );
}

#[test]
fn ping_watchdog_and_reconnect() {
    let mut s = logged_in(vec![]);
    drain(&mut s);
    events(&mut s);
    s.ping(10_000);
    assert_eq!(drain(&mut s).0[0].kind, client::PING);
    s.tick(10_000 + PING_WATCHDOG_MS - 1);
    assert!(drain(&mut s).1.is_empty());
    s.tick(10_000 + PING_WATCHDOG_MS);
    assert_eq!(drain(&mut s).1, vec![Action::Disconnect]);
    s.disconnected(Some("zamknięte".into()), 60_000);
    assert_eq!(s.phase(), Phase::Offline);
    let ev = events(&mut s);
    assert_eq!(
        ev,
        vec![Event::Disconnected {
            error: Some(ConnectionError::Connection("zamknięte".into())),
            reconnect_in_ms: Some(RECONNECT_FIRST_MS)
        }]
    );
    // Po 5 s – ponownie, z zapamiętanym serwerem i stanem „bez zmiany”.
    s.tick(60_000 + RECONNECT_FIRST_MS);
    assert!(matches!(drain(&mut s).1[0], Action::Connect { .. }));
    s.connected();
    s.receive(&frame(server::WELCOME, &1u32.to_le_bytes()), 70_000);
    let m = drain(&mut s).0.remove(0);
    let login = Message::parse(&m.body).unwrap();
    assert_eq!(login.int(8), Some(0x2404)); // KEEP_FLAGS | dostępny z opisem (stan docelowy)
    assert_eq!(login.int(9), None);
    assert_eq!(login.int(21), None);
    // Powitanie zeruje odstęp (5 s); zerwanie przed powitaniem – odstęp podwojony.
    s.disconnected(None, 80_000);
    let ev = events(&mut s);
    assert!(ev.contains(&Event::Disconnected {
        error: None,
        reconnect_in_ms: Some(RECONNECT_FIRST_MS)
    }));
    s.tick(80_000 + RECONNECT_FIRST_MS);
    drain(&mut s);
    s.disconnected(Some("x".into()), 90_000);
    let ev = events(&mut s);
    assert!(matches!(
        ev.last(),
        Some(Event::Disconnected {
            reconnect_in_ms: Some(10_000),
            ..
        })
    ));
}

#[test]
fn logout_and_login_failure() {
    let mut s = logged_in(vec![]);
    drain(&mut s);
    s.set_status(u32::from(status::NOT_AVAIL), "pa", false, 0, 100);
    let (p, a) = drain(&mut s);
    assert_eq!(p[0].kind, client::STATUS_CHANGE);
    assert!(a.is_empty());
    s.tick(100 + gadu::session::LOGOUT_DELAY_MS);
    assert_eq!(drain(&mut s).1, vec![Action::Disconnect]);
    s.disconnected(None, 2000);
    assert!(events(&mut s).iter().any(|e| matches!(
        e,
        Event::Disconnected {
            reconnect_in_ms: None,
            ..
        }
    )));

    // Odmowa logowania – bez ponawiania.
    let mut cfg = Config::new(1, "x");
    cfg.server = Some(("h".into(), 1, false));
    let mut s = Session::new(cfg);
    s.set_status(u32::from(status::AVAIL), "", false, 0, 0);
    drain(&mut s);
    s.connected();
    s.receive(&frame(server::WELCOME, &[1, 0, 0, 0]), 0);
    drain(&mut s);
    let mut w = Writer::default();
    w.varint(1, 3);
    s.receive(&frame(server::LOGIN_FAILED_PROTO, &w.0), 0);
    assert_eq!(drain(&mut s).1, vec![Action::Disconnect]);
    s.disconnected(None, 0);
    let ev = events(&mut s);
    assert!(ev.contains(&Event::LoginFailed { reason: 3 }));
    assert!(ev.contains(&Event::Disconnected {
        error: None,
        reconnect_in_ms: None
    }));
}

#[test]
fn hub_errors_schedule_retry() {
    let mut s = Session::new(Config::new(9, "x"));
    s.set_status(u32::from(status::AVAIL), "", false, 0, 0);
    drain(&mut s);
    s.hub_reply(Ok("notoperating"), 0);
    assert_eq!(
        events(&mut s),
        vec![Event::Disconnected {
            error: Some(ConnectionError::HubNotOperating),
            reconnect_in_ms: Some(5000)
        }]
    );
    s.tick(5000);
    assert!(matches!(drain(&mut s).1[0], Action::HubRequest { .. }));
}

#[test]
fn send_image_then_answer_request() {
    let mut s = logged_in(vec![]);
    drain(&mut s);
    let data = b"GIF89a-obrazek".to_vec();
    let (_, key) = s.send_image(55, "Ala", "a.gif", data.clone()).unwrap();
    assert_eq!(key, gadu::richtext::ImageKey::of(&data));
    let (p, _) = drain(&mut s);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].kind, client::TEXT);
    let m = Message::parse(&p[0].body).unwrap();
    assert_eq!(m.bytes(1), Some(&proto_uin(55)[..]));
    assert_eq!(m.string(5).as_deref(), Some("Ala"));
    assert_eq!(
        m.string(6),
        Some(format!("Ala<img name=\"{}\">", key.name()))
    );
    let rich = gadu::richtext::parse(m.bytes(7).unwrap());
    assert_eq!(
        rich.images,
        vec![gadu::richtext::ImageRef { position: 3, key }]
    );

    // Odbiorca prosi o obrazek (blok 4) – dane idą raz, porcjami starego pakietu.
    let mut req = vec![gadu::richtext::BLOCK_IMAGE_REQUEST];
    req.extend_from_slice(&key.size.to_le_bytes());
    req.extend_from_slice(&key.crc.to_le_bytes());
    let mut w = Writer::default();
    w.bytes(1, &proto_uin(55))
        .varint(2, 8)
        .varint(3, 9)
        .bytes(7, &req)
        .fixed64(9, 77);
    s.receive(&frame(server::TEXT, &w.0), 3);
    let (p, _) = drain(&mut s);
    assert!(p.iter().any(|p| p.kind == client::SEND_MSG));
    assert!(
        events(&mut s)
            .iter()
            .any(|e| matches!(e, Event::ImageSent { to: 55, .. }))
    );
    s.receive(&frame(server::TEXT, &w.0), 4);
    let (p, _) = drain(&mut s);
    assert!(!p.iter().any(|p| p.kind == client::SEND_MSG));

    // Pusty tekst – spacja nierozdzielająca (w XHTML sam obrazek), obrazek na pozycji 0; zbyt
    // duży – odmowa.
    let (_, k2) = s.send_image(55, "", "b.gif", b"GIF89a-b".to_vec()).unwrap();
    let (p, _) = drain(&mut s);
    let m = Message::parse(&p[0].body).unwrap();
    assert_eq!(m.string(5).as_deref(), Some("\u{a0}"));
    assert_eq!(m.string(6), Some(format!("<img name=\"{}\">", k2.name())));
    assert_eq!(
        gadu::richtext::parse(m.bytes(7).unwrap()).images[0].position,
        0
    );
    assert_eq!(k2, gadu::richtext::ImageKey::of(b"GIF89a-b"));
    let big = vec![0; gadu::richtext::MAX_IMAGE as usize + 1];
    assert!(s.send_image(55, "", "c", big).is_none());
    assert!(s.send_image(0, "", "c", b"x".to_vec()).is_none());
}

/// Prośby o kilka dużych obrazków naraz – porcje kolejką, najwyżej `IMAGE_BURST` pakietów co
/// `IMAGE_SLOT_MS`; ping przechodzi między nimi.
#[test]
fn image_parts_are_rate_limited() {
    use gadu::session::{IMAGE_BURST, IMAGE_SLOT_MS};
    let mut s = logged_in(vec![]);
    drain(&mut s);
    let images: Vec<(String, Vec<u8>)> = (0..10u8)
        .map(|n| {
            let mut d = b"GIF89a".to_vec();
            d.extend(std::iter::repeat_n(n, 200_000));
            (format!("{n}.gif"), d)
        })
        .collect();
    // Więcej niż MAX_SEND_IMAGES w jednej wiadomości – nic; po 4 w wiadomości.
    assert!(s.send_images(Some(55), None, "", images.clone()).is_none());
    let mut keys = Vec::new();
    for part in images.chunks(gadu::richtext::MAX_SEND_IMAGES) {
        keys.extend(s.send_images(Some(55), None, "", part.to_vec()).unwrap().1);
    }
    drain(&mut s);
    let parts_per_image = 200_006usize.div_ceil(gadu::richtext::CHUNK) + 1;
    let mut now = 10;
    for key in &keys {
        let mut req = vec![gadu::richtext::BLOCK_IMAGE_REQUEST];
        req.extend_from_slice(&key.size.to_le_bytes());
        req.extend_from_slice(&key.crc.to_le_bytes());
        let mut w = Writer::default();
        w.bytes(1, &proto_uin(55))
            .varint(2, 8)
            .varint(3, 9)
            .bytes(7, &req)
            .fixed64(9, 77);
        s.receive(&frame(server::TEXT, &w.0), now);
    }
    let (p, _) = drain(&mut s);
    assert_eq!(
        p.iter().filter(|p| p.kind == client::SEND_MSG).count(),
        IMAGE_BURST
    );
    assert!(s.queued_image_packets() > 1000);
    assert_eq!(s.next_timeout(), Some(now + IMAGE_SLOT_MS));
    // Zegar: każda chwila – kolejna paczka, nigdy więcej niż IMAGE_BURST; ping nie czeka.
    let mut total = IMAGE_BURST;
    let mut pinged = false;
    while s.queued_image_packets() > 0 {
        now = s.next_timeout().unwrap();
        s.tick(now);
        if !pinged {
            s.ping(now);
            pinged = true;
        }
        let (p, _) = drain(&mut s);
        let parts = p.iter().filter(|p| p.kind == client::SEND_MSG).count();
        assert!(parts <= IMAGE_BURST, "{parts}");
        if pinged && total == IMAGE_BURST {
            assert!(p.iter().any(|p| p.kind == client::PING));
        }
        total += parts;
    }
    assert!(total >= 10 * (parts_per_image - 1), "{total}");
    // Kolejka pusta – zegar porcji wygasa.
    s.receive(&frame(server::PONG, &[]), now);
    now = s.next_timeout().unwrap_or(now);
    s.tick(now);
    assert_eq!(s.next_timeout(), None);
    assert!(
        events(&mut s)
            .iter()
            .filter(|e| matches!(e, Event::ImageSent { to: 55, .. }))
            .count()
            == 10
    );
}

fn ask_image(s: &mut Session, from: u32, key: gadu::richtext::ImageKey, now: u64) {
    let mut req = vec![gadu::richtext::BLOCK_IMAGE_REQUEST];
    req.extend_from_slice(&key.size.to_le_bytes());
    req.extend_from_slice(&key.crc.to_le_bytes());
    let mut w = Writer::default();
    w.bytes(1, &proto_uin(from))
        .varint(2, 8)
        .varint(3, 9)
        .bytes(7, &req)
        .fixed64(9, 77);
    s.receive(&frame(server::TEXT, &w.0), now);
}

/// Prośba przy pełnej kolejce porcji – obrazek zostaje, kolejna prośba po opróżnieniu kolejki
/// go dostaje.
#[test]
fn image_kept_when_queue_is_full() {
    let mut s = logged_in(vec![]);
    drain(&mut s);
    let mut keys = Vec::new();
    for n in 0..9u8 {
        let mut d = b"GIF89a".to_vec();
        d.extend(std::iter::repeat_n(
            n,
            gadu::richtext::MAX_IMAGE as usize - 6,
        ));
        keys.push(s.send_image(55, "", &format!("{n}.gif"), d).unwrap().1);
    }
    drain(&mut s);
    for key in &keys {
        ask_image(&mut s, 55, *key, 10);
    }
    let sent = |s: &mut Session| {
        events(s)
            .into_iter()
            .filter(|e| matches!(e, Event::ImageSent { .. }))
            .count()
    };
    let first = sent(&mut s);
    assert!(first < 9, "{first}");
    // Kolejka opróżniona – obrazek bez miejsca wciąż czeka na prośbę.
    let mut now = 10;
    while s.queued_image_packets() > 0 {
        now = s.next_timeout().unwrap();
        s.tick(now);
        drain(&mut s);
    }
    ask_image(&mut s, 55, keys[8], now);
    assert_eq!(sent(&mut s), 1);
}

#[test]
fn formatted_and_conference_image() {
    use gadu::richtext::{Format, ImageKey, flag, parse};
    let mut s = logged_in(vec![]);
    drain(&mut s);
    let f = [Format {
        position: 0,
        flags: flag::BOLD,
        color: None,
    }];
    s.send_formatted(55, "hej", &f).unwrap();
    let (p, _) = drain(&mut s);
    let m = Message::parse(&p[0].body).unwrap();
    assert_eq!(
        m.string(6).as_deref(),
        Some("<span style=\"font-weight:bold;\">hej</span>")
    );
    assert_eq!(parse(m.bytes(7).unwrap()).formats[0].flags, flag::BOLD);
    // pozycja za tekstem – odmowa
    let bad = [Format {
        position: 9,
        flags: 0,
        color: None,
    }];
    assert!(s.send_formatted(55, "hej", &bad).is_none());

    let (_, key) = s
        .send_conference_image(0xabc, "", "k.gif", b"GIF89a-k".to_vec())
        .unwrap();
    assert_eq!(key, ImageKey::of(b"GIF89a-k"));
    let (p, _) = drain(&mut s);
    assert_eq!(p[0].kind, client::CONFERENCE_TEXT);
    let m = Message::parse(&p[0].body).unwrap();
    assert_eq!(m.int(10), Some(0xabc));
    assert_eq!(parse(m.bytes(7).unwrap()).images[0].key, key);
    // dwóch uczestników prosi – każdy dostaje dane raz
    let mut req = vec![gadu::richtext::BLOCK_IMAGE_REQUEST];
    req.extend_from_slice(&key.size.to_le_bytes());
    req.extend_from_slice(&key.crc.to_le_bytes());
    for (n, (who, sent)) in [(61, true), (62, true), (61, false)]
        .into_iter()
        .enumerate()
    {
        // Porcje idą kolejką – każda prośba w nowej chwili zegara porcji.
        let now = 5 + n as u64 * gadu::session::IMAGE_SLOT_MS;
        s.tick(now);
        let mut w = Writer::default();
        w.bytes(1, &proto_uin(who))
            .varint(2, 8)
            .varint(3, 9)
            .bytes(7, &req)
            .fixed64(9, 78);
        s.receive(&frame(server::TEXT, &w.0), now);
        let (p, _) = drain(&mut s);
        assert_eq!(p.iter().any(|p| p.kind == client::SEND_MSG), sent);
    }
}

/// Style odebranej wiadomości: z atrybutów (treść z obciętym początkiem) i z samego XHTML.
#[test]
fn received_message_spans() {
    use gadu::richtext::{Span, attributes, formats};
    let mut s = logged_in(vec![]);
    drain(&mut s);
    let bold = Span {
        start: 3,
        end: 5,
        bold: true,
        ..Span::default()
    };
    let mut spans = Vec::new();
    for (rich, html) in [
        (attributes(&formats(&[bold], 8), &[]), None),
        (None, Some("<span> a<b>bc</b>def </span>")),
    ] {
        let mut w = Writer::default();
        w.bytes(1, &proto_uin(61)).varint(2, 8).varint(3, 9);
        // W atrybutach pozycje liczą się z dwiema spacjami na początku.
        w.string(
            5,
            if html.is_some() {
                " abcdef"
            } else {
                "  abcdef"
            },
        );
        if let Some(h) = html {
            w.string(6, h);
        }
        if let Some(r) = &rich {
            w.bytes(7, r);
        }
        s.receive(&frame(server::TEXT, &w.0), 5);
        for e in events(&mut s) {
            if let Event::Message(m) = e {
                assert_eq!(m.text.as_deref(), Some("abcdef"));
                spans.push(m.spans());
            }
        }
    }
    let want = vec![Span {
        start: 1,
        end: 3,
        ..bold
    }];
    assert_eq!(spans, [want.clone(), want]);
}

#[test]
fn user_agent_names_system() {
    use gadu::session::user_agent_for;
    assert_eq!(
        user_agent_for("linux"),
        "GG-Android/4.39.16 (OS;Linux;0) (HWD;PC;Linux;0)"
    );
    assert_eq!(
        user_agent_for("windows"),
        "GG-Android/4.39.16 (OS;Windows;0) (HWD;PC;Windows;0)"
    );
    assert!(user_agent_for("plan9").contains("(OS;Unknown;0)"));
    assert_eq!(
        gadu::session::user_agent_with("Linux", "Hejka (IM); x"),
        "GG-Android/4.39.16 (OS;Linux;0) (HWD;Hejka IM x;Linux;0)"
    );
}

#[test]
fn ignore_in_session() {
    let mut s = logged_in(vec![(77, 0x0b)]);
    drain(&mut s);
    s.set_ignored(77, true).unwrap();
    s.add_notify(88, msg::notify_type::IGNORED).unwrap();
    let (p, _) = drain(&mut s);
    assert_eq!(p[0].kind, client::ADD_NOTIFY);
    assert_eq!(p[0].body, [77, 0, 0, 0, 0x04]);
    assert_eq!(p[1].body, [88, 0, 0, 0, 0x04]);
    assert_eq!(s.config().contacts, vec![(77, 0x0f), (88, 0x04)]);
    s.set_ignored(77, false).unwrap();
    s.remove_notify(88, msg::notify_type::IGNORED).unwrap();
    let (p, _) = drain(&mut s);
    assert_eq!(p[0].kind, client::REMOVE_NOTIFY);
    assert_eq!(p[1].body, [88, 0, 0, 0, 0x04]);
    assert_eq!(s.config().contacts, vec![(77, 0x0b)]);
}

#[test]
fn login_with_email() {
    let mut cfg = Config::with_login(" ala@example.com ", "tajne");
    cfg.server = Some(("127.0.0.1".into(), 443, true));
    let mut s = Session::new(cfg);
    s.set_status(u32::from(status::AVAIL), "", false, 0, 0);
    drain(&mut s);
    s.connected();
    let mut w = Writer::default();
    w.varint(1, 1).varint(2, u64::from(1 ^ MAGIC_XOR ^ 7));
    s.receive(&frame(server::WELCOME_PROTO, &w.0), 1);
    let (p, _) = drain(&mut s);
    let m = Message::parse(&p[0].body).unwrap();
    let mut id = vec![1, 15];
    id.extend_from_slice(b"ala@example.com");
    assert_eq!(m.bytes(2), Some(&id[..]));
    let mut w = Writer::default();
    w.varint(1, 0).varint(3, 4321).fixed32(4, 1000);
    s.receive(&frame(server::LOGIN_OK, &w.0), 2);
    assert!(s.is_online());
    assert_eq!(s.config().uin, 4321);
    assert_eq!(s.config().login_id(), gadu::packet::UserId::Uin(4321));
}

#[test]
fn send_images_album_one_message() {
    use gadu::richtext::{BLOCK_IMAGE_REQUEST, ImageKey, parse};
    let mut s = logged_in(vec![]);
    drain(&mut s);
    let a = b"GIF89a-album-a".to_vec();
    let b = b"GIF89a-album-b".to_vec();
    let (_, keys) = s
        .send_images(
            Some(55),
            None,
            "",
            vec![("a.gif".into(), a.clone()), ("b.gif".into(), b.clone())],
        )
        .unwrap();
    assert_eq!(keys, vec![ImageKey::of(&a), ImageKey::of(&b)]);
    let (p, _) = drain(&mut s);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].kind, client::TEXT);
    let m = Message::parse(&p[0].body).unwrap();
    assert_eq!(
        m.string(6),
        Some(format!(
            "<img name=\"{}\"><img name=\"{}\">",
            keys[0].name(),
            keys[1].name()
        ))
    );
    let rich = parse(m.bytes(7).unwrap());
    assert_eq!(rich.images.iter().map(|i| i.key).collect::<Vec<_>>(), keys);
    // Odbiorca prosi o każdy obrazek – dane obu idą (kolejką: każda prośba w nowej chwili).
    for (n, key) in keys.iter().enumerate() {
        let now = 3 + n as u64 * gadu::session::IMAGE_SLOT_MS;
        s.tick(now);
        let mut req = vec![BLOCK_IMAGE_REQUEST];
        req.extend_from_slice(&key.size.to_le_bytes());
        req.extend_from_slice(&key.crc.to_le_bytes());
        let mut w = Writer::default();
        w.bytes(1, &proto_uin(55))
            .varint(2, 8)
            .varint(3, 9)
            .bytes(7, &req)
            .fixed64(9, 79);
        s.receive(&frame(server::TEXT, &w.0), now);
        let (p, _) = drain(&mut s);
        assert!(p.iter().any(|p| p.kind == client::SEND_MSG));
    }
    // Konferencja – jeden pakiet z oboma zapowiedziami.
    let (_, ck) = s
        .send_images(
            None,
            Some(0xabc),
            "x",
            vec![("a.gif".into(), a.clone()), ("b.gif".into(), b.clone())],
        )
        .unwrap();
    let (p, _) = drain(&mut s);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].kind, client::CONFERENCE_TEXT);
    let m = Message::parse(&p[0].body).unwrap();
    assert_eq!(parse(m.bytes(7).unwrap()).images.len(), 2);
    assert_eq!(ck.len(), 2);
    // Jeden zły obrazek – nic nie idzie; bez odbiorcy – odmowa.
    let big = vec![0; gadu::richtext::MAX_IMAGE as usize + 1];
    assert!(
        s.send_images(
            Some(55),
            None,
            "",
            vec![("a".into(), a.clone()), ("c".into(), big)]
        )
        .is_none()
    );
    assert!(
        s.send_images(None, None, "", vec![("a".into(), a)])
            .is_none()
    );
    assert!(drain(&mut s).0.is_empty());
}
