//! Ramki pakietów GG: nagłówek 8 bajtów (typ i długość, `u32` LE) i treść. Numery typów
//! pakietów (wzór: klient GG na Androida 4.39.16), numery GG
//! w polach protobuf i pomocnicze odczyty liczb.

/// Największy przyjmowany pakiet. Klient GG nie ma limitu; tu – obrona przed obcymi danymi
/// (lista kontaktów `USERLIST100` jest skompresowana, wiadomości są małe).
pub const MAX_PACKET: usize = 10 * 1024 * 1024;

/// Typy pakietów serwer → klient.
pub mod server {
    pub const WELCOME: u32 = 0x01;
    pub const PONG: u32 = 0x07;
    pub const LOGIN_FAILED: u32 = 0x09;
    pub const DISCONNECTING: u32 = 0x0b;
    pub const DISCONNECT_ACK: u32 = 0x0d;
    pub const PUBDIR50_REPLY: u32 = 0x0e;
    pub const DCC7_NEW: u32 = 0x20;
    pub const STATUS80: u32 = 0x36;
    pub const NOTIFY_REPLY80: u32 = 0x37;
    pub const USERLIST100_REPLY: u32 = 0x41;
    pub const LOGIN80_FAILED: u32 = 0x43;
    pub const USER_DATA: u32 = 0x44;
    pub const CHAT_CREATED: u32 = 0x45;
    /// Liczba 4 B – znaczenie nieopisane (klient GG przekazuje ją dalej).
    pub const UNKNOWN_46: u32 = 0x46;
    pub const CHAT_INVITE_RESULT: u32 = 0x47;
    pub const TYPING_NOTIFICATION: u32 = 0x59;
    pub const MULTILOGON_INFO: u32 = 0x5b;
    pub const USERLIST100_VERSION: u32 = 0x5c;
    pub const CHAT_LEFT: u32 = 0x66;
    pub const UIN_INFO: u32 = 0x7a;
    pub const TEXT: u32 = 0x7e;
    pub const USER_APP: u32 = 0x80;
    pub const FORWARDED_USER_APP: u32 = 0x81;
    pub const FORWARDED_TEXT: u32 = 0x82;
    pub const EVENT: u32 = 0x84;
    pub const ACK: u32 = 0x87;
    pub const CONFERENCE_TEXT: u32 = 0x88;
    pub const CONFERENCE_USER_APP: u32 = 0x89;
    pub const CONFERENCE_FORWARDED_USER_APP: u32 = 0x8a;
    pub const ACCESS_TOKEN: u32 = 0x8c;
    pub const CONFERENCE_FORWARDED_TEXT: u32 = 0x8e;
    pub const CONFERENCE_INFO: u32 = 0x93;
    pub const FORWARDED_MESSAGE_READ: u32 = 0x9a;
    pub const ACCOUNT_SETTINGS: u32 = 0x9b;
    pub const WELCOME_PROTO: u32 = 0x9c;
    pub const LOGIN_OK: u32 = 0x9d;
    pub const CONFERENCE_MEMBERSHIP: u32 = 0x9e;
    pub const ERROR: u32 = 0x9f;
    pub const PONG110: u32 = 0xa1;
    pub const SMS: u32 = 0xa3;
    pub const FORWARDED_SMS: u32 = 0xa5;
    pub const MEDIA: u32 = 0xa9;
    pub const FORWARDED_MEDIA: u32 = 0xaa;
    pub const ENDPOINT_CONTROL: u32 = 0xad;
    pub const MESSAGE_READ: u32 = 0xb1;
    pub const LOGIN_FAILED_PROTO: u32 = 0xb2;
    pub const TEXT_DELETE: u32 = 0xb3;
    pub const FORWARDED_TEXT_DELETE: u32 = 0xb4;
    pub const CONFERENCE_TEXT_DELETE: u32 = 0xb5;
    pub const CONFERENCE_FORWARDED_TEXT_DELETE: u32 = 0xb6;

    /// Typy nazwane w kliencie GG, ale bez obsługi (zgłaszane jako nieznane z nazwą).
    pub fn unhandled_name(kind: u32) -> Option<&'static str> {
        Some(match kind {
            0x32 => "SRV_ALIAS_INFO",
            0x35 => "SRV_LOGIN_OK_CAPS",
            0x52 => "SRV_CONFERENCE_KICKED",
            0x53 => "SRV_CONFERENCE_CLOSED",
            0x54 => "SRV_CONFERENCE_PROPERTIES_CHANGED",
            0x94 => "SRV_CONFERENCE_MEMBERSHIP_CHANGED",
            0x95 => "SRV_CONFERENCE_FORWARDED_INVITE",
            _ => return None,
        })
    }
}

/// Typy pakietów klient → serwer.
pub mod client {
    pub const PING: u32 = 0x08;
    /// Dopisanie bitów rodzaju kontaktu w liście powiadomień: numer (4 B) i rodzaj (1 B).
    pub const ADD_NOTIFY: u32 = 0x0d;
    /// Zdjęcie bitów rodzaju kontaktu (treść jak [`ADD_NOTIFY`]).
    pub const REMOVE_NOTIFY: u32 = 0x0e;
    /// Stary pakiet wiadomości – w GG 11 tylko dane obrazka (odpowiedź na prośbę).
    pub const SEND_MSG: u32 = 0x0b;
    pub const DCC7_REJECT: u32 = 0x22;
    pub const CONFERENCE_JOIN: u32 = 0x48;
    pub const CONFERENCE_LEAVE: u32 = 0x52;
    pub const CONFERENCE_REMOVE: u32 = 0x53;
    pub const TYPING_NOTIFICATION: u32 = 0x59;
    pub const TEXT: u32 = 0x7d;
    pub const USER_APP: u32 = 0x7f;
    pub const LOGIN: u32 = 0x83;
    pub const ACK: u32 = 0x86;
    pub const CONFERENCE_USER_APP: u32 = 0x8b;
    pub const CONFERENCE_TEXT: u32 = 0x8d;
    pub const CONFERENCE_INVITE: u32 = 0x90;
    pub const MESSAGE_READ: u32 = 0x99;
    pub const NOTIFY: u32 = 0xa2;
    pub const STATUS_CHANGE: u32 = 0xa7;
    pub const USER_ACTION: u32 = 0xac;
    pub const PUSH_SETTINGS: u32 = 0xaf;
    pub const CONFERENCE_CREATE_INVITE: u32 = 0xb0;
    pub const TEXT_DELETE: u32 = 0xb1;
    pub const CONFERENCE_TEXT_DELETE: u32 = 0xb2;
}

/// Pakiet: typ i treść.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub kind: u32,
    pub body: Vec<u8>,
}

/// Ramka do wysłania.
pub fn encode(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    out
}

/// Pakiet dłuższy niż [`MAX_PACKET`] – połączenie trzeba zerwać.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooLarge(pub usize);

/// Składanie pakietów z kawałków danych z gniazda (klient GG czyta na zmianę nagłówek
/// i treść o długości z nagłówka).
#[derive(Debug, Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }

    /// Następny pełny pakiet, jeśli już jest.
    pub fn next_packet(&mut self) -> Result<Option<Packet>, TooLarge> {
        if self.buf.len() < 8 {
            return Ok(None);
        }
        let kind = u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]);
        let len = u32::from_le_bytes([self.buf[4], self.buf[5], self.buf[6], self.buf[7]]) as usize;
        if len > MAX_PACKET {
            return Err(TooLarge(len));
        }
        if self.buf.len() < 8 + len {
            return Ok(None);
        }
        let body = self.buf[8..8 + len].to_vec();
        self.buf.drain(..8 + len);
        Ok(Some(Packet { kind, body }))
    }
}

pub(crate) fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

pub(crate) fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

pub(crate) fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Użytkownik w polach protobuf („UnifiedUserId”): bajt rodzaju (0 – numer GG, inny – tekst,
/// np. telefon), długość (1 bajt) i znaki UTF-8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserId {
    Uin(u32),
    Other { kind: u8, id: String },
}

impl UserId {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Uin(uin) => proto_uin(*uin),
            Self::Other { kind, id } => {
                let b = clip(id.as_bytes(), 255);
                let mut out = vec![*kind, b.len() as u8];
                out.extend_from_slice(b);
                out
            }
        }
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let kind = *b.first()?;
        let len = usize::from(*b.get(1)?);
        let s = std::str::from_utf8(b.get(2..2 + len)?).ok()?;
        if kind == 0 {
            parse_uin(s).map(Self::Uin)
        } else {
            Some(Self::Other {
                kind,
                id: s.to_owned(),
            })
        }
    }

    pub fn uin(&self) -> Option<u32> {
        match self {
            Self::Uin(u) => Some(*u),
            Self::Other { .. } => None,
        }
    }
}

fn clip(b: &[u8], max: usize) -> &[u8] {
    &b[..b.len().min(max)]
}

/// Numer GG w polu protobuf: bajt 0, długość, cyfry (jak klient GG).
pub fn proto_uin(uin: u32) -> Vec<u8> {
    let digits = uin.to_string();
    let mut out = vec![0x00, digits.len() as u8];
    out.extend_from_slice(digits.as_bytes());
    out
}

/// Numer GG z pola protobuf (rodzaj 0; libgadu wysyła też 1 – przyjmowany).
pub fn read_proto_uin(b: &[u8]) -> Option<u32> {
    let len = usize::from(*b.get(1)?);
    if b.len() != len + 2 || *b.first()? > 1 {
        return None;
    }
    parse_uin(std::str::from_utf8(&b[2..]).ok()?)
}

/// Numer GG z tekstu: same cyfry, 1–4294967295.
pub fn parse_uin(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 10 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok().filter(|u| *u != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames() {
        let mut d = Decoder::default();
        let f = encode(0x7e, b"abc");
        d.push(&f[..5]);
        assert_eq!(d.next_packet(), Ok(None));
        d.push(&f[5..]);
        d.push(&encode(0x07, &[]));
        assert_eq!(d.next_packet().unwrap().unwrap().body, b"abc");
        assert_eq!(d.next_packet().unwrap().unwrap().kind, 0x07);
        assert_eq!(d.next_packet(), Ok(None));
        d.push(&[1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
        assert!(d.next_packet().is_err());
    }

    #[test]
    fn user_ids() {
        assert_eq!(proto_uin(123), vec![0, 3, b'1', b'2', b'3']);
        assert_eq!(read_proto_uin(&proto_uin(123)), Some(123));
        assert_eq!(read_proto_uin(&[1, 1, b'7']), Some(7));
        assert_eq!(read_proto_uin(&[0, 2, b'7']), None);
        assert_eq!(read_proto_uin(&[0, 1, b'0']), None);
        let other = UserId::Other {
            kind: 1,
            id: "+48123".into(),
        };
        assert_eq!(UserId::decode(&other.encode()), Some(other));
        assert_eq!(parse_uin("4294967295"), Some(u32::MAX));
        assert_eq!(parse_uin("4294967296"), None);
    }
}
