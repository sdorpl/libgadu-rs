//! Komunikaty protobuf protokołu GG 11 w postaci z klienta GG na Androida 4.39.16 (kod
//! własny). Komunikaty
//! klienta mają `encode()` (treść pakietu), serwera – `decode()` (`None` – zły format).
//!
//! Dane z serwera są obce: brak wymaganego pola – `None`, teksty z błędnym UTF-8 –
//! ze znakiem zastępczym, listy z limitami.

use crate::packet::UserId;
use crate::proto::{self, Message, Value, Writer};

/// Najwięcej elementów list w komunikatach serwera (uczestnicy, numery, załączniki…).
pub const MAX_LIST: usize = 4096;

fn user(m: &Message<'_>, field: u32) -> Option<UserId> {
    m.bytes(field).and_then(UserId::decode)
}

fn u32_(m: &Message<'_>, field: u32) -> Option<u32> {
    m.int(field).map(|v| v as u32)
}

/// Wszystkie wystąpienia pola bajtowego (pola powtarzane).
fn repeated(buf: &[u8], field: u32) -> Option<Vec<&[u8]>> {
    let mut out = Vec::new();
    for (f, v) in proto::fields(buf)? {
        if let (true, Value::Bytes(b)) = (f == field, v)
            && out.len() < MAX_LIST
        {
            out.push(b);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------
// Wspólne komponenty
// ---------------------------------------------------------------------------------------

/// Rodzaj rozmówcy (`Interlocutor.type`).
pub mod interlocutor {
    pub const USER: u32 = 1;
    pub const CONFERENCE: u32 = 2;
}

/// Rozmówca: osoba, konferencja albo numer telefonu (SMS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interlocutor {
    pub kind: u32,
    pub user: Option<UserId>,
    pub conference: Option<u64>,
    pub phone: Option<String>,
}

impl Interlocutor {
    pub fn user(uin: u32) -> Self {
        Self {
            kind: interlocutor::USER,
            user: Some(UserId::Uin(uin)),
            conference: None,
            phone: None,
        }
    }

    pub fn conference(id: u64) -> Self {
        Self {
            kind: interlocutor::CONFERENCE,
            user: None,
            conference: Some(id),
            phone: None,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.varint(1, u64::from(self.kind));
        if let Some(u) = &self.user {
            w.bytes(2, &u.encode());
        }
        if let Some(c) = self.conference {
            w.fixed64(3, c);
        }
        if let Some(p) = &self.phone {
            w.string(4, p);
        }
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            kind: u32_(&m, 1)?,
            user: user(&m, 2),
            conference: m.int(3),
            phone: m.string(4),
        })
    }
}

/// Załącznik wiadomości (podgląd odnośnika, plik z Dysku GG): identyfikator i JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: u64,
    pub content: String,
}

fn attachments(buf: &[u8], field: u32) -> Vec<Attachment> {
    repeated(buf, field)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|b| {
            let m = Message::parse(b)?;
            Some(Attachment {
                id: m.int(1)?,
                content: m.string(2).unwrap_or_default(),
            })
        })
        .collect()
}

/// Stan z opisem (`StatusDescription`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusDescription {
    pub status: u32,
    pub description: Option<String>,
}

impl StatusDescription {
    fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.fixed32(1, self.status);
        if let Some(d) = &self.description {
            w.string(2, d);
        }
        w.0
    }
}

/// Ustawienia powiadomień push (`PushSettings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushSettings {
    pub push_id: String,
    /// Klient GG: 2 – włączone.
    pub state: u32,
    pub environment: Option<String>,
    pub platform: Option<String>,
}

impl PushSettings {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.string(1, &self.push_id).varint(2, u64::from(self.state));
        if let Some(e) = &self.environment {
            w.string(3, e);
        }
        if let Some(p) = &self.platform {
            w.string(4, p);
        }
        w.0
    }
}

// ---------------------------------------------------------------------------------------
// Klient → serwer
// ---------------------------------------------------------------------------------------

/// Rodzaje potwierdzeń `CliAck`.
pub mod ack {
    pub const TEXT: u32 = 1;
    pub const CONFERENCE_TEXT: u32 = 2;
    pub const CONFERENCE_MEMBERSHIP: u32 = 3;
    pub const USER_APP: u32 = 4;
    pub const ERROR: u32 = 5;
    pub const EVENT: u32 = 6;
    pub const SMS: u32 = 8;
    pub const MEDIA: u32 = 9;
    pub const DELETE: u32 = 10;
}

/// `CliAck` (0x86): rodzaj, numer, „zrozumiane”.
pub fn cli_ack(kind: u32, seq: u32, understood: bool) -> Vec<u8> {
    let mut w = Writer::default();
    w.varint(1, u64::from(kind))
        .varint(2, u64::from(seq))
        .varint(3, u64::from(understood));
    w.0
}

/// `CliLogin` (0x83) – logowanie klienta GG na Androida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliLogin {
    /// Strefa – klient GG: „pl”.
    pub zone: String,
    pub user: UserId,
    /// Klient GG: 5 – hasło jawnym tekstem w polu `password` (tylko przez TLS).
    pub hash_algorithm: Option<u32>,
    pub user_agent: String,
    pub status: u32,
    pub description: Option<String>,
    pub login_token: Option<String>,
    pub magic_response: Option<u32>,
    pub version64: Option<u64>,
    pub capabilities64: Option<u64>,
    pub last_known_msg_id: Option<u64>,
    pub installation_id: Option<String>,
    pub push_settings: Option<PushSettings>,
    pub language: Option<String>,
    pub uid: Option<String>,
    pub password: Option<String>,
}

impl CliLogin {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.string(1, &self.zone).bytes(2, &self.user.encode());
        if let Some(h) = self.hash_algorithm {
            w.varint(4, u64::from(h));
        }
        w.string(7, &self.user_agent).fixed32(8, self.status);
        if let Some(d) = &self.description {
            w.string(9, d);
        }
        if let Some(t) = &self.login_token {
            w.string(18, t);
        }
        if let Some(m) = self.magic_response {
            w.varint(21, u64::from(m));
        }
        if let Some(v) = self.version64 {
            w.fixed64(26, v);
        }
        if let Some(c) = self.capabilities64 {
            w.fixed64(27, c);
        }
        if let Some(l) = self.last_known_msg_id {
            w.fixed64(28, l);
        }
        if let Some(i) = &self.installation_id {
            w.string(29, i);
        }
        if let Some(p) = &self.push_settings {
            w.bytes(31, &p.encode());
        }
        if let Some(l) = &self.language {
            w.string(33, l);
        }
        if let Some(u) = &self.uid {
            w.string(34, u);
        }
        if let Some(p) = &self.password {
            w.string(35, p);
        }
        w.0
    }
}

/// `CliNotify` (0xa2) – kontakty, których stany chcemy dostawać: (numer, grupa).
/// Rodzaj kontaktu w liście powiadomień (`CliNotify`, `ADD_NOTIFY`, `REMOVE_NOTIFY`) – bity
/// jak w kliencie GG: kontakt z listy, przyjaciel, ignorowany, zawsze ustawiony bit 0x08
/// i bit 0x40 (znaczenie nieustalone; klient dopisuje go i zdejmuje osobnymi pakietami).
pub mod notify_type {
    pub const CONTACT: u8 = 0x01;
    pub const FRIEND: u8 = 0x02;
    pub const IGNORED: u8 = 0x04;
    pub const BASE: u8 = 0x08;
    pub const FLAG_40: u8 = 0x40;

    /// Rodzaj kontaktu tak, jak składa go klient GG.
    pub fn of(contact: bool, friend: bool, ignored: bool, flag_40: bool) -> u8 {
        let mut t = BASE;
        if contact {
            t |= CONTACT;
        }
        if friend {
            t |= FRIEND;
        }
        if ignored {
            t |= IGNORED;
        }
        if flag_40 {
            t |= FLAG_40;
        }
        t
    }
}

/// `ADD_NOTIFY` / `REMOVE_NOTIFY`: numer (LE) i rodzaj.
pub fn cli_notify_change(uin: u32, kind: u8) -> Vec<u8> {
    let mut b = uin.to_le_bytes().to_vec();
    b.push(kind);
    b
}

pub fn cli_notify(contacts: &[(UserId, u32)]) -> Vec<u8> {
    let mut w = Writer::default();
    w.varint(1, 0);
    for (u, group) in contacts {
        let mut c = Writer::default();
        c.bytes(1, &u.encode()).varint(2, u64::from(*group));
        w.bytes(2, &c.0);
    }
    w.0
}

/// `CliStatusChange` (0xa7): stan z opisem, możliwości, flagi wylogowania.
pub fn cli_status_change(
    status: u32,
    description: Option<&str>,
    capabilities: u64,
    logout_flags: u64,
) -> Vec<u8> {
    let sd = StatusDescription {
        status,
        description: description.map(str::to_owned),
    };
    let mut w = Writer::default();
    w.bytes(1, &sd.encode())
        .fixed64(2, capabilities)
        .fixed64(4, logout_flags);
    w.0
}

/// Flagi klasy wiadomości wysyłanej przez klienta GG: 0x08, a przy numerze 0 – 0x28.
pub fn text_class_flags(seq: u32) -> u32 {
    if seq == 0 { 0x28 } else { 0x08 }
}

/// `CliText` (0x7d): adresat, flagi, numer, tekst, identyfikator klienta.
pub fn cli_text(to: &UserId, seq: u32, text: &str, uid: u64) -> Vec<u8> {
    let mut w = Writer::default();
    w.bytes(1, &to.encode())
        .varint(2, u64::from(text_class_flags(seq)))
        .varint(3, u64::from(seq))
        .string(5, text)
        .varint(14, uid);
    w.0
}

/// Treść z formatowaniem albo obrazkami: tekst (pusty – spacja nierozdzielająca, by
/// wiadomość nie była pusta), XHTML (pole 6) dla klientów na komputer i blok 2 (pole 7).
pub struct Rich<'a> {
    pub text: &'a str,
    pub formats: &'a [crate::richtext::Format],
    pub images: &'a [crate::richtext::ImageRef],
}

impl Rich<'_> {
    fn write(&self, w: &mut Writer) {
        let text = if self.text.is_empty() {
            "\u{a0}"
        } else {
            self.text
        };
        w.string(5, text).string(
            6,
            &crate::richtext::xhtml(self.text, self.formats, self.images),
        );
        if let Some(rich) = crate::richtext::attributes(self.formats, self.images) {
            w.bytes(7, &rich);
        }
    }
}

/// `CliText` z formatowaniem albo obrazkami.
pub fn cli_text_rich(to: &UserId, seq: u32, rich: &Rich<'_>, uid: u64) -> Vec<u8> {
    let mut w = Writer::default();
    w.bytes(1, &to.encode())
        .varint(2, u64::from(text_class_flags(seq)))
        .varint(3, u64::from(seq));
    rich.write(&mut w);
    w.varint(14, uid);
    w.0
}

/// `CliConferenceText` z formatowaniem albo obrazkami.
pub fn cli_conference_text_rich(conference: u64, seq: u32, rich: &Rich<'_>, uid: u64) -> Vec<u8> {
    let mut w = Writer::default();
    w.varint(2, u64::from(text_class_flags(seq)))
        .varint(3, u64::from(seq));
    rich.write(&mut w);
    w.fixed64(10, conference).varint(14, uid);
    w.0
}

/// `CliConferenceText` (0x8d).
pub fn cli_conference_text(conference: u64, seq: u32, text: &str, uid: u64) -> Vec<u8> {
    let mut w = Writer::default();
    w.varint(2, u64::from(text_class_flags(seq)))
        .varint(3, u64::from(seq))
        .string(5, text)
        .fixed64(10, conference)
        .varint(14, uid);
    w.0
}

/// `CliTextDelete` (0xb1).
pub fn cli_text_delete(to: &UserId, seq: u32, cid: u64, mid: u64) -> Vec<u8> {
    let mut w = Writer::default();
    w.bytes(1, &to.encode())
        .varint(3, u64::from(seq))
        .fixed64(6, cid)
        .fixed64(7, mid);
    w.0
}

/// `CliConferenceTextDelete` (0xb2).
pub fn cli_conference_text_delete(conference: u64, seq: u32, cid: u64, mid: u64) -> Vec<u8> {
    let mut w = Writer::default();
    w.fixed64(2, conference)
        .varint(3, u64::from(seq))
        .fixed64(6, cid)
        .fixed64(7, mid);
    w.0
}

/// Rodzaje `CliMessageRead`: osoba, konferencja, wszystkie (klient GG: 6 – bez rozmówcy).
pub mod read {
    pub const USER: u32 = 1;
    pub const CONFERENCE: u32 = 2;
    pub const ALL: u32 = 6;
}

/// `CliMessageRead` (0x99): przeczytano do `mid` włącznie.
pub fn cli_message_read(kind: u32, mid: u64, who: Option<&Interlocutor>) -> Vec<u8> {
    let mut w = Writer::default();
    w.varint(1, u64::from(kind)).fixed64(2, mid);
    if let Some(i) = who {
        w.bytes(5, &i.encode());
    }
    w.0
}

/// `CliUserApp` (0x7f) – dane aplikacji (np. JSON rozmowy wideo) do osoby.
pub fn cli_user_app(to: &UserId, flags: u32, seq: u32, data: &[u8]) -> Vec<u8> {
    let mut w = Writer::default();
    w.bytes(1, &to.encode())
        .varint(3, u64::from(flags))
        .varint(4, u64::from(seq))
        .bytes(5, data);
    w.0
}

/// `CliConferenceUserApp` (0x8b).
pub fn cli_conference_user_app(conference: u64, flags: u32, seq: u32, data: &[u8]) -> Vec<u8> {
    let mut w = Writer::default();
    w.fixed64(2, conference)
        .varint(3, u64::from(flags))
        .varint(4, u64::from(seq))
        .bytes(5, data);
    w.0
}

/// Uprawnienia w `CliConferenceCreateInvite` (klient GG: właściwość 4, uczestnik 30).
pub const PROPERTY_PRIVILEGES: u32 = 4;
pub const MEMBER_PRIVILEGES: u32 = 30;

/// `CliConferenceCreateInvite` (0xb0): nowa konferencja od razu z właściwościami
/// (nazwa, wartość) i uczestnikami.
pub fn cli_conference_create_invite(
    seq: u32,
    properties: &[(&str, &str)],
    members: &[u32],
) -> Vec<u8> {
    let mut w = Writer::default();
    w.varint(1, u64::from(seq));
    for (name, value) in properties {
        let mut p = Writer::default();
        p.string(1, name)
            .string(2, value)
            .varint(3, u64::from(PROPERTY_PRIVILEGES));
        w.bytes(2, &p.0);
    }
    for uin in members {
        let mut m = Writer::default();
        m.varint(1, u64::from(*uin))
            .varint(2, u64::from(MEMBER_PRIVILEGES));
        w.bytes(3, &m.0);
    }
    w.0
}

/// `CliPushSettings` (0xaf).
pub fn cli_push_settings(p: &PushSettings) -> Vec<u8> {
    let mut w = Writer::default();
    w.bytes(1, &p.encode());
    w.0
}

// ---------------------------------------------------------------------------------------
// Serwer → klient
// ---------------------------------------------------------------------------------------

/// `SrvWelcome` (0x9c): ziarno i opcjonalny klucz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SrvWelcome {
    pub seed: u32,
    pub magic_key: Option<u32>,
}

/// Stała odpowiedzi na klucz: `klucz ^ ziarno ^ 0xfb15dead` (klient GG: `^ -82452819`).
pub const MAGIC_XOR: u32 = 0xfb15_dead;

impl SrvWelcome {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            seed: u32_(&m, 1)?,
            magic_key: u32_(&m, 2),
        })
    }

    pub fn magic_response(&self) -> Option<u32> {
        self.magic_key.map(|k| k ^ self.seed ^ MAGIC_XOR)
    }
}

/// `SrvLoginOkGeneric` (0x9d).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvLoginOk {
    pub server_capabilities: u32,
    pub profile_encryption_key: Option<Vec<u8>>,
    pub uin: Option<u32>,
    pub time: Option<u32>,
}

impl SrvLoginOk {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            server_capabilities: u32_(&m, 1).unwrap_or(0),
            profile_encryption_key: m.bytes(2).map(<[u8]>::to_vec),
            uin: u32_(&m, 3).filter(|u| *u != 0),
            time: u32_(&m, 4),
        })
    }
}

/// `SrvLoginFailedGeneric` (0xb2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvLoginFailed {
    pub reason: i32,
    pub uin: Option<u32>,
    pub additional_data: Option<String>,
}

impl SrvLoginFailed {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            reason: m.int(1)? as i32,
            uin: u32_(&m, 2),
            additional_data: m.string(3),
        })
    }
}

/// Wiadomość tekstowa: `SrvText` (0x7e), `SrvForwardedText` (0x82, wysłana z innej sesji
/// tego numeru – pole 1 to odbiorca), `SrvConferenceText` (0x88),
/// `SrvConferenceForwardedText` (0x8e, bez pola 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvText {
    /// Nadawca albo (wiadomości z innej sesji) odbiorca.
    pub user: Option<UserId>,
    pub class_flags: u32,
    pub seq: u32,
    pub time: u32,
    pub text: Option<String>,
    /// Pole 6 – XHTML (wysyłają go klienty GG na komputer; klient na Androida go nie czyta).
    pub xhtml: Option<String>,
    /// Stary format: formatowanie i obrazki ([`crate::richtext`]).
    pub rich_text: Option<Vec<u8>>,
    pub mid: u64,
    pub conference: Option<u64>,
    pub cid: u64,
    pub attachments: Vec<Attachment>,
}

/// Flaga klasy: wiadomość usunięta (klient GG pokazuje „Message deleted”).
pub const CLASS_DELETED: u32 = 0x0800_0000;

impl SrvText {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            user: user(&m, 1),
            class_flags: u32_(&m, 2)?,
            seq: u32_(&m, 3)?,
            time: u32_(&m, 4).unwrap_or(0),
            text: m.string(5),
            xhtml: m.string(6),
            rich_text: m.bytes(7).map(<[u8]>::to_vec),
            mid: m.int(9).unwrap_or(0),
            conference: m.int(10),
            cid: m.int(11).unwrap_or(0),
            attachments: attachments(b, 12),
        })
    }

    pub fn deleted(&self) -> bool {
        self.class_flags & CLASS_DELETED != 0
    }
}

/// `SrvAck` (0x87) – potwierdzenie wysłanej wiadomości.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvAck {
    pub kind: u32,
    pub seq: u32,
    pub time: u32,
    pub mid: u64,
    pub cid: u64,
    pub attachments: Vec<Attachment>,
}

impl SrvAck {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            kind: u32_(&m, 1)?,
            seq: u32_(&m, 2)?,
            time: u32_(&m, 3).unwrap_or(0),
            mid: m.int(4).unwrap_or(0),
            cid: m.int(5).unwrap_or(0),
            attachments: attachments(b, 6),
        })
    }
}

/// `SrvEvent` (0x84): rodzaj (2 – JSON), numer, dane, typ tekstowy, identyfikator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvEvent {
    pub kind: u32,
    pub seq: u32,
    pub data: String,
    pub generic_type: Option<String>,
    pub event_id: Option<u64>,
}

impl SrvEvent {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            kind: u32_(&m, 1)?,
            seq: u32_(&m, 2)?,
            data: m.string(3)?,
            generic_type: m.string(4),
            event_id: m.int(5),
        })
    }
}

/// `SrvAccessToken` (0x8c) – token usług HTTP.
pub fn srv_access_token(b: &[u8]) -> Option<String> {
    Message::parse(b)?.string(1)
}

/// `SrvAccountSettings` (0x9b): ustawienia (nazwa, wartość, zmienione).
pub fn srv_account_settings(b: &[u8]) -> Option<Vec<(String, String, bool)>> {
    let mut out = Vec::new();
    for s in repeated(b, 1)? {
        let m = Message::parse(s)?;
        out.push((
            m.string(1).unwrap_or_default(),
            m.string(2).unwrap_or_default(),
            m.int(3).unwrap_or(0) != 0,
        ));
    }
    Some(out)
}

/// `SrvConferenceMembership` (0x9e).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvConferenceMembership {
    pub user: Option<UserId>,
    pub initiator: Option<UserId>,
    pub change_type: u32,
    pub time: u32,
    pub privilege: u32,
    pub version: u32,
    pub seq: u32,
    pub mid: u64,
    pub conference: u64,
    pub cid: u64,
}

/// Rodzaje zmiany składu (libgadu): wszedł, wyszedł.
pub mod membership {
    pub const ENTERED: u32 = 0x01;
    pub const EXITED: u32 = 0x03;
}

impl SrvConferenceMembership {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            user: user(&m, 1),
            initiator: user(&m, 2),
            change_type: u32_(&m, 3)?,
            time: u32_(&m, 4).unwrap_or(0),
            privilege: u32_(&m, 5).unwrap_or(0),
            version: u32_(&m, 6).unwrap_or(0),
            seq: u32_(&m, 7).unwrap_or(0),
            mid: m.int(9).unwrap_or(0),
            conference: m.int(10)?,
            cid: m.int(11).unwrap_or(0),
        })
    }
}

/// `SrvError` (0x9f) – błąd pakietu wysłanego przez klienta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvError {
    pub error_type: u32,
    pub seq: u32,
    pub msg_type: u32,
    pub msg_seq: u32,
    pub users: Vec<u32>,
    pub data: Vec<u8>,
}

impl SrvError {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            error_type: u32_(&m, 1)?,
            seq: u32_(&m, 2)?,
            msg_type: u32_(&m, 3).unwrap_or(0),
            msg_seq: u32_(&m, 4).unwrap_or(0),
            users: repeated(b, 5)?
                .into_iter()
                .filter_map(|u| UserId::decode(u)?.uin())
                .collect(),
            data: m.bytes(6).unwrap_or_default().to_vec(),
        })
    }
}

/// `SrvSms` (0xa3) i `SrvForwardedSms` (0xa5): nadawca/odbiorca (osoba albo telefon).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvSms {
    pub peer: Interlocutor,
    pub class_flags: u32,
    pub seq: u32,
    pub time: u32,
    pub text: String,
    pub mid: u64,
    pub cid: u64,
    pub attachments: Vec<Attachment>,
    pub signature: Option<String>,
}

impl SrvSms {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            peer: Interlocutor::decode(m.bytes(1)?)?,
            class_flags: u32_(&m, 2).unwrap_or(0),
            seq: u32_(&m, 3)?,
            time: u32_(&m, 4).unwrap_or(0),
            text: m.string(5).unwrap_or_default(),
            mid: m.int(9).unwrap_or(0),
            cid: m.int(11).unwrap_or(0),
            attachments: attachments(b, 12),
            signature: m.string(13),
        })
    }
}

/// `SrvMedia` (0xa9) i `SrvForwardedMedia` (0xaa) – plik z Dysku GG (głosówka).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvMedia {
    pub user: Option<UserId>,
    pub class_flags: u32,
    pub seq: u32,
    pub time: u32,
    pub file_id: String,
    pub content_type: String,
    pub file_size: u64,
    pub duration: Option<u64>,
    pub mid: u64,
    pub cid: u64,
}

impl SrvMedia {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            user: user(&m, 1),
            class_flags: u32_(&m, 2).unwrap_or(0),
            seq: u32_(&m, 3)?,
            time: u32_(&m, 4).unwrap_or(0),
            file_id: m.string(5)?,
            content_type: m.string(6).unwrap_or_default(),
            file_size: m.int(7).unwrap_or(0),
            duration: m.int(8),
            mid: m.int(9).unwrap_or(0),
            cid: m.int(11).unwrap_or(0),
        })
    }
}

/// `SrvMessageRead` (0xb1) i `SrvForwardedMessageRead` (0x9a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvMessageRead {
    pub mid: u64,
    pub interlocutor: Option<Interlocutor>,
    /// Kto przeczytał (tylko 0xb1).
    pub reader: Option<UserId>,
}

impl SrvMessageRead {
    /// `forwarded` – 0x9a (rozmówca w polu 5), inaczej 0xb1 (pola 3 i 4).
    pub fn decode(b: &[u8], forwarded: bool) -> Option<Self> {
        let m = Message::parse(b)?;
        let field = if forwarded { 5 } else { 3 };
        Some(Self {
            mid: m.int(2)?,
            interlocutor: m.bytes(field).and_then(Interlocutor::decode),
            reader: if forwarded { None } else { user(&m, 4) },
        })
    }
}

/// Usunięcie wiadomości: `SrvTextDelete` (0xb3), `SrvForwardedTextDelete` (0xb4),
/// `SrvConferenceTextDelete` (0xb5), `SrvConferenceForwardedTextDelete` (0xb6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvTextDelete {
    pub user: Option<UserId>,
    pub conference: Option<u64>,
    pub seq: u32,
    pub time: u32,
    pub cid: u64,
    pub mid: u64,
}

impl SrvTextDelete {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let m = Message::parse(b)?;
        Some(Self {
            user: user(&m, 1),
            conference: m.int(2),
            seq: u32_(&m, 3)?,
            time: u32_(&m, 4).unwrap_or(0),
            cid: m.int(6).unwrap_or(0),
            mid: m.int(7)?,
        })
    }
}

/// Dane aplikacji: `SrvUserApp` (0x80), `SrvForwardedUserApp` (0x81),
/// `SrvConferenceUserApp` (0x89), `SrvConferenceForwardedUserApp` (0x8a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SrvUserApp {
    pub user: Option<UserId>,
    pub conference: Option<u64>,
    pub flags: u32,
    pub seq: u32,
    pub data: Vec<u8>,
}

impl SrvUserApp {
    /// Numery pól różnią się między pakietami – podaje je `layout`.
    pub fn decode(b: &[u8], kind: u32) -> Option<Self> {
        use crate::packet::server as s;
        let m = Message::parse(b)?;
        // (pole użytkownika, pole konferencji, flagi, numer, dane)
        let (u, c, f, q, d) = match kind {
            s::USER_APP => (Some(1), Some(6), 2, 3, 4),
            s::FORWARDED_USER_APP => (Some(1), Some(2), 3, 4, 5),
            s::CONFERENCE_USER_APP => (Some(1), Some(6), 2, 3, 4),
            _ => (None, Some(2), 3, 4, 5),
        };
        Some(Self {
            user: u.and_then(|f| user(&m, f)),
            conference: c.and_then(|f| m.int(f)),
            flags: u32_(&m, f).unwrap_or(0),
            seq: u32_(&m, q)?,
            data: m.bytes(d).unwrap_or_default().to_vec(),
        })
    }
}

/// `SrvEndpointControl` (0xad).
pub fn srv_endpoint_control(b: &[u8]) -> Option<(Option<bool>, Option<bool>)> {
    let m = Message::parse(b)?;
    Some((m.int(1).map(|v| v != 0), m.int(2).map(|v| v != 0)))
}

/// `PONG110` (0xa1): czas serwera.
pub fn srv_pong(b: &[u8]) -> Option<u32> {
    Message::parse(b)?.int(1).map(|t| t as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::proto_uin;

    #[test]
    fn login_layout() {
        let l = CliLogin {
            zone: "pl".into(),
            user: UserId::Uin(123),
            hash_algorithm: Some(5),
            user_agent: "UA".into(),
            status: 0x2423,
            description: None,
            login_token: None,
            magic_response: Some(1),
            version64: Some(2),
            capabilities64: Some(3),
            last_known_msg_id: None,
            installation_id: Some("i".into()),
            push_settings: None,
            language: Some("pl".into()),
            uid: Some("u".into()),
            password: Some("p".into()),
        };
        let b = l.encode();
        let m = Message::parse(&b).unwrap();
        assert_eq!(m.string(1).as_deref(), Some("pl"));
        assert_eq!(m.bytes(2), Some(&proto_uin(123)[..]));
        assert_eq!(m.int(4), Some(5));
        assert_eq!(m.int(8), Some(0x2423));
        assert_eq!(m.int(21), Some(1));
        assert_eq!(m.int(26), Some(2));
        assert_eq!(m.string(35).as_deref(), Some("p"));
        // pole 8 to fixed32: klucz 0x45
        assert!(b.windows(5).any(|w| w == [0x45, 0x23, 0x24, 0, 0]));
    }

    #[test]
    fn text_round() {
        let mut w = Writer::default();
        w.bytes(1, &proto_uin(5))
            .varint(2, 0x0800_0008)
            .varint(3, 7)
            .fixed32(4, 100)
            .string(5, "hej")
            .fixed64(9, 9)
            .fixed64(11, 11);
        let mut a = Writer::default();
        a.fixed64(1, 1).string(2, "{}");
        w.bytes(12, &a.0);
        let t = SrvText::decode(&w.0).unwrap();
        assert_eq!(t.user, Some(UserId::Uin(5)));
        assert!(t.deleted());
        assert_eq!((t.seq, t.time, t.mid, t.cid), (7, 100, 9, 11));
        assert_eq!(
            t.attachments,
            vec![Attachment {
                id: 1,
                content: "{}".into()
            }]
        );
        assert!(SrvText::decode(&[0x0a, 0x05]).is_none());
    }

    #[test]
    fn welcome_and_notify() {
        let mut w = Writer::default();
        w.varint(1, 0x1234_5678)
            .varint(2, u64::from(0x1234_5678 ^ MAGIC_XOR ^ 1));
        assert_eq!(SrvWelcome::decode(&w.0).unwrap().magic_response(), Some(1));
        let n = cli_notify(&[(UserId::Uin(7), 3)]);
        assert_eq!(n, vec![0x08, 0, 0x12, 7, 0x0a, 3, 0, 1, b'7', 0x10, 3]);
        assert_eq!(cli_ack(6, 2, true), vec![8, 6, 16, 2, 24, 1]);
    }
}
