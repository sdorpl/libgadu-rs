//! Archiwum rozmów GG (`aolUrl`) – historia rozmowy na żądanie, od najnowszej wstecz:
//!
//! 1. [`init_view`] – raz na sesję, przed pierwszym odczytem (wynik bez znaczenia);
//! 2. [`last_messages`] – najnowsze wiadomości albo starsze od wskazanej ([`MessageId`]);
//! 3. [`parse`] – odpowiedź: wiadomości od najstarszej ([`Page`]) z załącznikami.
//!
//! Żądania pozostałych czynności archiwum (rozmowy, wyszukiwanie, usuwanie) – [`super::misc`].
//! Dane z sieci są obce: wpisy bez numeru, czasu albo nadawcy są pomijane, liczby wiadomości,
//! załączników i długości tekstów mają granice.

use serde_json::Value;

use super::{HttpRequest, Token, Urls, clean, misc, number};
use crate::text;

/// Najwięcej wiadomości w jednym żądaniu ([`last_messages`]).
pub const MAX_COUNT: u32 = 100;
/// Najwięcej wiadomości czytanych z odpowiedzi.
pub const MAX_MESSAGES: usize = 1000;
/// Najwięcej załączników czytanych z odpowiedzi.
pub const MAX_ATTACHMENTS: usize = 1000;
/// Najdłuższa treść wiadomości (znaki, przed rozwinięciem encji).
pub const MAX_CONTENT: usize = 64 * 1024;

/// Druga strona rozmowy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Peer {
    User(u32),
    Conference(u64),
}

impl Peer {
    /// Rodzaj i identyfikator w żądaniach archiwum (numer dziesiętnie, konferencja
    /// szesnastkowo).
    pub fn interlocutor(self) -> (misc::InterlocutorType, String) {
        match self {
            Self::User(uin) => (1, uin.to_string()),
            Self::Conference(id) => (2, format!("{id:x}")),
        }
    }
}

/// Wskazanie wiadomości: rozmowa (`cid`) i wiadomość (`mid`) – te same co w sesji
/// ([`crate::session::TextMessage`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MessageId {
    pub cid: u64,
    pub mid: u64,
}

/// Przygotowanie archiwum do odczytu (raz na sesję).
pub fn init_view(urls: &Urls, token: &Token, own: u32) -> Option<HttpRequest> {
    misc::archive_init_view(urls, token, own)
}

/// Do `count` (najwyżej [`MAX_COUNT`]) wiadomości rozmowy starszych od `before`
/// (`None` – najnowsze), bez znaczników HTML, z załącznikami.
pub fn last_messages(
    urls: &Urls,
    token: &Token,
    own: u32,
    peer: Peer,
    before: Option<MessageId>,
    count: u32,
) -> Option<HttpRequest> {
    let (kind, id) = peer.interlocutor();
    let count = count.clamp(1, MAX_COUNT);
    let reference = before.map(|b| (format!("{:x}", b.cid), format!("{:x}", b.mid)));
    misc::archive_last_messages(
        urls,
        token,
        own,
        kind,
        &id,
        reference.as_ref().map(|(c, m)| (c.as_str(), m.as_str())),
        count,
        count,
        true,
        true,
    )
}

/// Nadawca wiadomości z archiwum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    Uin(u32),
    /// Inny identyfikator (np. numer telefonu albo skrót).
    Other(String),
}

/// Rodzaj wpisu archiwum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// Plik (nazwa); odnośnik – w załącznikach.
    File(String),
    /// Zmiana składu konferencji (`change` – [`crate::messages::membership`]).
    Membership {
        user: Option<u32>,
        change: u32,
    },
}

/// Załącznik wiadomości z archiwum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub link: String,
    pub name: Option<String>,
    /// Rozmiar do wyświetlenia (tekst z serwera).
    pub size: Option<String>,
    pub direct_download_link: Option<String>,
    pub voice_message: bool,
}

/// Wiadomość z archiwum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    /// Czas wysłania (sekundy od 1970).
    pub time: u64,
    pub sender: Sender,
    /// Zwykły tekst (encje rozwinięte).
    pub text: String,
    pub kind: Kind,
    /// Usunięta u nadawcy – klient nie pokazuje treści.
    pub deleted: bool,
    pub attachments: Vec<Attachment>,
}

/// Strona archiwum, wiadomości od najstarszej.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub messages: Vec<Message>,
}

fn hex(v: Option<&Value>) -> Option<u64> {
    let s = v?.as_str()?.trim();
    let ok = !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| u64::from_str_radix(s, 16).ok()).flatten()
}

fn field(v: &Value, name: &str, max: usize) -> Option<String> {
    Some(clean(v.get(name), max, false)).filter(|s| !s.is_empty())
}

fn uin(v: Option<&Value>) -> Option<u32> {
    v.and_then(number)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n != 0)
}

fn message(v: &Value, cid: u64) -> Option<Message> {
    let num = |k: &str| v.get(k).and_then(number);
    let sender = match uin(v.get("senderID")) {
        Some(u) if num("senderType").unwrap_or(1) == 1 => Sender::Uin(u),
        _ => Sender::Other(match v.get("senderID")? {
            Value::Number(n) => n.to_string(),
            id => Some(clean(Some(id), 128, false)).filter(|s| !s.is_empty())?,
        }),
    };
    let kind = match num("messageType") {
        Some(6) => Kind::File(field(v, "fileName", 256).unwrap_or_default()),
        Some(7) => Kind::Membership {
            user: uin(v.get("affectedUser")),
            change: num("membershipChange")
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0),
        },
        _ => Kind::Text,
    };
    Some(Message {
        id: MessageId {
            cid,
            mid: hex(v.get("ggMessageID"))?,
        },
        time: num("sentTime")?,
        sender,
        text: text::unescape(&clean(v.get("content"), MAX_CONTENT, true)),
        kind,
        deleted: num("deleteTime").is_some_and(|t| t != 0),
        attachments: Vec::new(),
    })
}

/// Odpowiedź na [`last_messages`]; `None` – nie JSON archiwum albo status błędu w treści.
pub fn parse(body: &[u8]) -> Option<Page> {
    let v = super::json(body)?;
    let r = v.get("result")?;
    if r.get("status").and_then(number).unwrap_or(0) != 0 {
        return None;
    }
    let list = |k: &str| r.get(k).and_then(Value::as_array).into_iter().flatten();
    let mut messages: Vec<Message> = Vec::new();
    for c in list("conversations") {
        let Some(cid) = hex(c.get("conversationID")) else {
            continue;
        };
        let entries = c.get("messages").and_then(Value::as_array);
        let mut part: Vec<Message> = entries
            .into_iter()
            .flatten()
            .take(MAX_MESSAGES - messages.len())
            .filter_map(|m| message(m, cid))
            .collect();
        // Od najnowszej – odwrócenie, żeby wiadomości z tej samej sekundy zachowały kolejność.
        if part.first().map(|m| m.time) > part.last().map(|m| m.time) {
            part.reverse();
        }
        messages.append(&mut part);
    }
    messages.sort_by_key(|m| m.time);
    let mut seen = std::collections::HashSet::new();
    messages.retain(|m| seen.insert(m.id));
    for a in list("attachments").take(MAX_ATTACHMENTS) {
        let (Some(mid), Some(link)) = (hex(a.get("ggMessageID")), field(a, "content", 2048)) else {
            continue;
        };
        if let Some(m) = messages.iter_mut().find(|m| m.id.mid == mid) {
            m.attachments.push(Attachment {
                link,
                name: field(a, "fileName", 256).or_else(|| field(a, "title", 256)),
                size: field(a, "fileSize", 32),
                direct_download_link: field(a, "directDownloadLink", 2048),
                voice_message: a
                    .get("isVoiceMessage")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
    }
    Some(Page { messages })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests() {
        let (u, t) = (Urls::default(), Token::new("t").unwrap());
        assert_eq!(
            init_view(&u, &t, 5).unwrap().url,
            "https://aol.mpa.gg.pl/initView/user,5"
        );
        assert_eq!(
            last_messages(&u, &t, 5, Peer::User(77), None, 20)
                .unwrap()
                .url,
            "https://aol.mpa.gg.pl/lastMessages/user,5?interlocutorType=1&interlocutorID=77&minCount=20&maxCount=20&stripHtml=true&getAttachments=true"
        );
        let before = MessageId {
            cid: 0xAB,
            mid: 0xF1,
        };
        let r = last_messages(&u, &t, 5, Peer::Conference(0xC0DE), Some(before), 9999).unwrap();
        assert!(r.url.contains("interlocutorType=2&interlocutorID=c0de&referenceConversationID=ab&referenceGgMessageID=f1&minCount=100&"));
    }

    #[test]
    fn page() {
        let body = br#"{"result":{"status":0,"conversations":[
            {"conversationID":"b","messages":[
                {"ggMessageID":"3","messageType":1,"sentTime":"30","senderType":1,"senderID":"77","content":"a &lt;b&gt; &amp;\nc"},
                {"ggMessageID":"4","messageType":6,"sentTime":31,"senderType":1,"senderID":5,"fileName":"x.zip"}]},
            {"conversationID":"a","messages":[
                {"ggMessageID":"2","messageType":1,"sentTime":20,"senderType":3,"senderID":"ab12","content":"y","deleteTime":25},
                {"ggMessageID":"1","messageType":7,"sentTime":10,"senderType":1,"senderID":"77","affectedUser":"88","membershipChange":1},
                {"ggMessageID":"zz","sentTime":10,"senderID":"77"},
                {"ggMessageID":"9","senderID":"77"}, 5]},
            {"conversationID":7}],
            "attachments":[{"ggMessageID":"4","content":"https://www.gg.pl/dysk/a/x.zip","fileSize":"1 kB","isVoiceMessage":false},
                {"ggMessageID":"44","content":"https://x"}, null]}}"#;
        let p = parse(body).unwrap().messages;
        assert_eq!(
            p.iter().map(|m| (m.id.cid, m.id.mid)).collect::<Vec<_>>(),
            [(10, 1), (10, 2), (11, 3), (11, 4)]
        );
        assert_eq!(
            p[0].kind,
            Kind::Membership {
                user: Some(88),
                change: 1
            }
        );
        assert!(p[1].deleted && p[1].sender == Sender::Other("ab12".into()));
        assert_eq!(p[2].text, "a <b> &\nc");
        assert_eq!(p[3].kind, Kind::File("x.zip".into()));
        assert_eq!(p[3].sender, Sender::Uin(5));
        assert_eq!(p[3].attachments[0].size.as_deref(), Some("1 kB"));
    }

    #[test]
    fn bad_replies() {
        assert_eq!(parse(b"<html>"), None);
        assert_eq!(parse(br#"{"result":{"status":3}}"#), None);
        assert_eq!(parse(br#"{"x":1}"#), None);
        assert_eq!(parse(br#"{"result":{}}"#), Some(Page::default()));
        // Kolejność w tej samej sekundzie przy odpowiedzi od najnowszej.
        let body = br#"{"result":{"conversations":[{"conversationID":"1","messages":[
            {"ggMessageID":"3","sentTime":2,"senderID":"7"},
            {"ggMessageID":"2","sentTime":1,"senderID":"7"},
            {"ggMessageID":"1","sentTime":1,"senderID":"7"},
            {"ggMessageID":"1","sentTime":1,"senderID":"7"}]}]}}"#;
        let mids: Vec<u64> = parse(body)
            .unwrap()
            .messages
            .iter()
            .map(|m| m.id.mid)
            .collect();
        assert_eq!(mids, [1, 2, 3]);
    }
}
