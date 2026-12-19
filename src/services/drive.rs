//! Dysk GG (`ediscUrl`, nagłówek `x-gged-api-version: 8`) – tak klient GG na Androida
//! wysyła pliki i głosówki:
//!
//! 1. `PUT /me/sfpfile/OUTBOX/<nazwa>` z treścią pliku i nagłówkami `X-Gged-Metadata`
//!    (JSON zakodowany w adresie: `{"node_type":"file"}`, dla głosówek z
//!    `"is_voice_message":true`), `X-Gged-Local-Revision: 0`, `X-Gged-Upload-Id` (liczba losowa);
//!    odpowiedź 200/201 z nagłówkiem `X-Gged-Target-Path`, 507 – brak miejsca;
//! 2. `PUT /me/publink` z `X-Gged-Source-Uri` = zakodowane `/me/file/<ścieżka>` → nagłówek
//!    `X-Gged-Publink-Managed-Link` (publiczny odnośnik);
//! 3. odnośnik idzie zwykłą wiadomością tekstową (serwer dokleja podgląd – załącznik).
//!
//! Tak samo idą zdjęcia. Kilka plików naraz (limit równoległości, kolejność, ponowienia) –
//! [`super::outbox::Outbox`]; jeden plik krok po kroku – [`Share`].
//!
//! Dysk GG sprawdza nagłówek `User-Agent` (inny niż klienta GG – HTTP 400 „invalid user
//! agent”); klient GG wysyła `GG-Android/<wersja> (OS;Android;<SDK>) (HWD;<producent>;<model>;
//! <wersja systemu>)` – sprawdzone na prawdziwym serwerze 2026-12-12 z tym formatem i innym
//! systemem. Ścieżka w `X-Gged-Target-Path` jest zakodowana jak w adresie ([`read_upload`]).

use super::{HttpRequest, Reply, Token, Urls, encode, key};

pub const API_VERSION: &str = "8";

pub fn upload(
    urls: &Urls,
    token: &Token,
    name: &str,
    content_type: &str,
    data: Vec<u8>,
    voice: bool,
    upload_id: u32,
) -> Option<HttpRequest> {
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let meta = if voice {
        r#"{"node_type":"file","is_voice_message":true}"#
    } else {
        r#"{"node_type":"file"}"#
    };
    Some(
        HttpRequest::new(
            "PUT",
            urls.url(key::EDISC, &format!("/me/sfpfile/OUTBOX/{}", encode(name)))?,
        )
        .token(token)
        .header("x-gged-api-version", API_VERSION)
        .header("X-Gged-Metadata", encode(meta))
        .header("X-Gged-Local-Revision", "0")
        .header("X-Gged-Upload-Id", upload_id.to_string())
        .bytes(content_type, data),
    )
}

/// Ścieżka pliku po wysłaniu; `Err(true)` – brak miejsca (507).
pub fn read_upload(r: &Reply) -> Result<String, bool> {
    if r.status == 507 {
        return Err(true);
    }
    // Serwer podaje ścieżkę zakodowaną jak w adresie; klient GG ją dekoduje
    // i obcina początkowy `/` – inaczej odnośnik dostałby ścieżkę zakodowaną drugi raz.
    match (r.ok(), r.header("X-Gged-Target-Path")) {
        (true, Some(p)) if !p.is_empty() && p.len() <= 4096 => {
            let path = url_decode(p).ok_or(false)?;
            let path = path.strip_prefix('/').unwrap_or(&path);
            if path.is_empty() || path.chars().any(char::is_control) {
                return Err(false);
            }
            Ok(path.to_owned())
        }
        _ => Err(false),
    }
}

/// Dekodowanie adresowe (`%XX`, `+` – spacja); błędne kodowanie albo nie UTF-8 – `None`.
fn url_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

pub fn publink(urls: &Urls, token: &Token, target_path: &str) -> Option<HttpRequest> {
    let path = target_path.trim_start_matches('/');
    Some(
        HttpRequest::new("PUT", urls.url(key::EDISC, "/me/publink")?)
            .token(token)
            .header("x-gged-api-version", API_VERSION)
            .header("X-Gged-Source-Uri", encode(&format!("/me/file/{path}"))),
    )
}

/// Publiczny odnośnik z odpowiedzi.
pub fn read_publink(r: &Reply) -> Option<String> {
    r.header("X-Gged-Publink-Managed-Link")
        .filter(|l| r.ok() && l.starts_with("https://") && l.len() <= 4096)
        .map(str::to_owned)
}

/// Rodzaj załącznika (podglądu doklejonego przez serwer do odnośnika).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    File,
    Link,
    Image,
    Video,
    Unknown,
}

/// Element załącznika wiadomości – treść `Attachment.content` to tablica JSON takich
/// elementów (pola jak w kliencie GG).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentItem {
    pub kind: AttachmentKind,
    pub link: String,
    pub title: Option<String>,
    pub image: Option<String>,
    pub file_name: Option<String>,
    /// Rozmiar do wyświetlenia (tekst z serwera).
    pub file_size: Option<String>,
    pub file_size_bytes: Option<u64>,
    /// Bezpośredni odnośnik do pobrania.
    pub direct_download_link: Option<String>,
    /// Plik można zapisać na własnym Dysku GG.
    pub ggdrive_savable: bool,
    pub ggdrive_binary_image: bool,
    pub voice_message: bool,
    pub from_gif_api: bool,
}

const MAX_TEXT: usize = 2048;

fn text(v: &serde_json::Value, k: &str) -> Option<String> {
    v.get(k).and_then(serde_json::Value::as_str).map(|s| {
        s.chars()
            .filter(|c| !c.is_control())
            .take(MAX_TEXT)
            .collect()
    })
}

/// Elementy załącznika (błędne elementy – pomijane; element bez `link` – pomijany, jak
/// w kliencie GG, gdzie brak pola kończy odczyt).
pub fn parse_attachment(content: &str) -> Vec<AttachmentItem> {
    let Some(serde_json::Value::Array(items)) = super::json(content.as_bytes()) else {
        return Vec::new();
    };
    items
        .iter()
        .take(64)
        .filter_map(|v| {
            let kind = match v.get("type")?.as_str()? {
                "file" => AttachmentKind::File,
                "link" => AttachmentKind::Link,
                "image" => AttachmentKind::Image,
                "video" => AttachmentKind::Video,
                _ => AttachmentKind::Unknown,
            };
            let flag = |k: &str| {
                v.get(k)
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
            };
            Some(AttachmentItem {
                kind,
                link: text(v, "link")?,
                title: text(v, "title"),
                image: text(v, "image"),
                file_name: text(v, "fileName"),
                file_size: text(v, "fileSize"),
                file_size_bytes: v.get("fileSizeInBytes").and_then(super::number),
                direct_download_link: text(v, "directDownloadLink"),
                ggdrive_savable: flag("ggdriveSavable"),
                ggdrive_binary_image: flag("ggdriveBinaryImage"),
                voice_message: flag("isVoiceMessage"),
                from_gif_api: flag("fromGifApi"),
            })
        })
        .collect()
}

/// Pobranie pliku z odnośnika bezpośredniego (publiczny – bez tokenu; tylko HTTPS). Odnośnik
/// publiczny Dysku GG (`www.gg.pl/dysk/…`, `p.gg.pl/p/c|d/…`) idzie do `p.gg.pl/p/d/…`
/// z ciasteczkiem strony pliku ([`PublicFile`]).
pub fn download_request(link: &str) -> Option<HttpRequest> {
    if let Some(f) = PublicFile::parse(link) {
        return Some(f.download_request());
    }
    link.starts_with("https://").then(|| {
        let mut r = HttpRequest::new("GET", link.to_owned());
        r.headers.clear();
        r
    })
}

/// Plik z publicznego odnośnika Dysku GG. Klient GG wysyła zdjęcie i nagranie jako tekst
/// `https://www.gg.pl/dysk/<id>/<nazwa>`; plik pobiera się z `https://p.gg.pl/p/d/<id>/<nazwa>`,
/// ale serwer wydaje go tylko po odwiedzeniu strony pliku (`/p/c/<id>/…` ustawia ciasteczko
/// `<id>=1`; bez niego 403 „publink managed page not visited”) – to samo ciasteczko podane
/// wprost wystarcza (sprawdzone na prawdziwym serwerze).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicFile {
    pub id: String,
    pub name: String,
}

impl PublicFile {
    /// `https://www.gg.pl/dysk/<id>/<nazwa>` albo `https://p.gg.pl/p/{c,d}/<id>/<nazwa>`
    /// (bez `?…`/`#…`). Identyfikator: litery, cyfry, `-`, `_` (do 64); nazwa: drukowalne
    /// ASCII bez `/`, `\`, `"`, `<`, `>`, nie od kropki (do 128). Inny – `None`.
    pub fn parse(link: &str) -> Option<Self> {
        let rest = link
            .strip_prefix("https://www.gg.pl/dysk/")
            .or_else(|| link.strip_prefix("https://p.gg.pl/p/d/"))
            .or_else(|| link.strip_prefix("https://p.gg.pl/p/c/"))?;
        let rest = rest.split(['?', '#']).next().unwrap_or("");
        let (id, name) = rest.split_once('/')?;
        let id_ok = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        let name_ok = !name.is_empty()
            && name.len() <= 128
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_graphic() && !b"/\\\"<>".contains(&b));
        (id_ok && name_ok).then(|| Self {
            id: id.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Adres pobrania.
    pub fn download_url(&self) -> String {
        format!("https://p.gg.pl/p/d/{}/{}", self.id, self.name)
    }

    /// Ciasteczko strony pliku (`<id>=1`).
    pub fn cookie(&self) -> String {
        format!("{}=1", self.id)
    }

    /// Żądanie pobrania z ciasteczkiem (bez tokenu).
    pub fn download_request(&self) -> HttpRequest {
        let mut r = HttpRequest::new("GET", self.download_url());
        r.headers.clear();
        r.header("Cookie", self.cookie())
    }
}

/// Krok udostępniania pliku.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareStep {
    /// Wyślij żądanie i podaj odpowiedź do [`Share::on_reply`].
    Request(HttpRequest),
    /// Gotowy publiczny odnośnik – klient GG wysyła go zwykłą wiadomością
    /// ([`crate::Session::send_text`]).
    Done {
        link: String,
    },
    /// Brak miejsca na Dysku GG (507).
    NoSpace,
    Failed(String),
}

/// Udostępnianie pliku jak klient GG: wysłanie do `OUTBOX`, potem publiczny odnośnik.
#[derive(Debug, Clone)]
pub struct Share {
    urls: Urls,
    token: Token,
    uploaded: bool,
}

impl Share {
    /// Pierwszy krok – wysłanie pliku.
    pub fn start(
        urls: &Urls,
        token: &Token,
        name: &str,
        content_type: &str,
        data: Vec<u8>,
        voice: bool,
        upload_id: u32,
    ) -> (Self, ShareStep) {
        let share = Self {
            urls: urls.clone(),
            token: token.clone(),
            uploaded: false,
        };
        let step = upload(urls, token, name, content_type, data, voice, upload_id).map_or(
            ShareStep::Failed("zła nazwa pliku albo brak adresu Dysku GG".into()),
            ShareStep::Request,
        );
        (share, step)
    }

    /// Odpowiedź na ostatnie żądanie – następny krok.
    pub fn on_reply(&mut self, r: &Reply) -> ShareStep {
        if !self.uploaded {
            return match read_upload(r) {
                Ok(path) => {
                    self.uploaded = true;
                    publink(&self.urls, &self.token, &path).map_or(
                        ShareStep::Failed("brak adresu Dysku GG".into()),
                        ShareStep::Request,
                    )
                }
                Err(true) => ShareStep::NoSpace,
                Err(false) => ShareStep::Failed(format!("wysyłanie: HTTP {}", r.status)),
            };
        }
        match read_publink(r) {
            Some(link) => ShareStep::Done { link },
            None => ShareStep::Failed(format!("odnośnik: HTTP {}", r.status)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_and_link() {
        let u = Urls::default();
        let t = Token::new("t").unwrap();
        let r = upload(&u, &t, "a b.ogg", "audio/ogg", vec![1], true, 7).unwrap();
        assert_eq!(r.url, "https://drive.mpa.gg.pl/me/sfpfile/OUTBOX/a%20b.ogg");
        assert!(r.headers.contains(&(
            "X-Gged-Metadata".into(),
            "%7B%22node_type%22%3A%22file%22%2C%22is_voice_message%22%3Atrue%7D".into()
        )));
        assert!(upload(&u, &t, "../x", "a", vec![], false, 1).is_none());
        let rep = Reply {
            status: 201,
            headers: vec![("x-gged-target-path".into(), "OUTBOX/a.ogg".into())],
            body: vec![],
        };
        assert_eq!(read_upload(&rep), Ok("OUTBOX/a.ogg".into()));
        // Ścieżka zakodowana jak w adresie (prawdziwy serwer, 2026-12-12) – dekodowana, bez `/`.
        let rep = Reply {
            status: 201,
            headers: vec![(
                "X-Gged-Target-Path".into(),
                "%2Fuser%2FWys%C5%82ane%2Fa+b.txt".into(),
            )],
            body: vec![],
        };
        assert_eq!(read_upload(&rep), Ok("user/Wysłane/a b.txt".into()));
        assert_eq!(url_decode("%zz"), None);
        let p = publink(&u, &t, "OUTBOX/a.ogg").unwrap();
        assert!(p.headers.contains(&(
            "X-Gged-Source-Uri".into(),
            "%2Fme%2Ffile%2FOUTBOX%2Fa.ogg".into()
        )));
    }

    #[test]
    fn attachments_and_share() {
        let items = parse_attachment(
            r#"[{"type":"file","link":"https://drive.gg.pl/x","fileName":"a.ogg","fileSizeInBytes":"10","directDownloadLink":"https://d/x","isVoiceMessage":true},{"type":"link"},{"type":"odd","link":"https://y"}]"#,
        );
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, AttachmentKind::File);
        assert_eq!(items[0].file_size_bytes, Some(10));
        assert!(items[0].voice_message);
        assert_eq!(items[1].kind, AttachmentKind::Unknown);
        assert!(download_request("http://x").is_none());
        // Odnośnik publiczny – p.gg.pl z ciasteczkiem strony pliku.
        let r = download_request("https://www.gg.pl/dysk/P8Fc00n-z_/1000013187.jpg?x").unwrap();
        assert_eq!(r.url, "https://p.gg.pl/p/d/P8Fc00n-z_/1000013187.jpg");
        assert_eq!(
            r.headers,
            vec![("Cookie".to_owned(), "P8Fc00n-z_=1".to_owned())]
        );
        let f = PublicFile::parse("https://p.gg.pl/p/c/abc/a%20b.m4a").unwrap();
        assert_eq!((f.id.as_str(), f.name.as_str()), ("abc", "a%20b.m4a"));
        for bad in [
            "https://www.gg.pl/dysk/abc",
            "https://www.gg.pl/dysk/a.b/x.jpg",
            "https://www.gg.pl/dysk/a/../x.jpg",
            "https://www.gg.pl/dysk/a/.x",
            "https://www.gg.pl/dysk/a/x\"y",
            "http://www.gg.pl/dysk/a/x.jpg",
            "https://evil.example/dysk/a/x.jpg",
        ] {
            assert!(PublicFile::parse(bad).is_none(), "{bad}");
        }
        assert!(download_request("https://d/x").unwrap().headers.is_empty());

        let u = Urls::default();
        let t = Token::new("t").unwrap();
        let (mut s, step) = Share::start(&u, &t, "a.txt", "text/plain", b"x".to_vec(), false, 1);
        assert!(matches!(step, ShareStep::Request(_)));
        let up = Reply {
            status: 200,
            headers: vec![("X-Gged-Target-Path".into(), "OUTBOX/a.txt".into())],
            body: vec![],
        };
        assert!(matches!(s.on_reply(&up), ShareStep::Request(r) if r.url.ends_with("/me/publink")));
        let link = Reply {
            status: 200,
            headers: vec![(
                "X-Gged-Publink-Managed-Link".into(),
                "https://drive.gg.pl/s/1".into(),
            )],
            body: vec![],
        };
        assert_eq!(
            s.on_reply(&link),
            ShareStep::Done {
                link: "https://drive.gg.pl/s/1".into()
            }
        );
        let (mut s, _) = Share::start(&u, &t, "a.txt", "text/plain", vec![], false, 1);
        assert_eq!(
            s.on_reply(&Reply {
                status: 507,
                headers: vec![],
                body: vec![]
            }),
            ShareStep::NoSpace
        );
    }
}
