//! Pozostałe usługi klienta GG na Androida (żądania 1:1; treść odpowiedzi – JSON
//! z serwera, biblioteka przekazuje go bez interpretacji):
//!
//! - archiwum rozmów (`aolUrl`): `conversationsInfo`, `initIndex`, `conversations`,
//!   `interlocutors`, `search`, `lastMessages`, `initView` i usuwanie (historia rozmowy
//!   z odczytem odpowiedzi – [`super::archive`]);
//! - ostatnie rozmowy (`conversationsUrl`): `lastConversations`, `lastConversation`;
//! - powiadomienia (`notificationsUrl`): `POST /state/uin,<numer>` (`id`, `state`);
//!   szablony (`notificationsTemplatesUrl`): `GET lang,pl`;
//! - słowniki (`dictionariesUrl`): `GET dictionaries/lang,pl/id,<id>`;
//! - ustawienia konta (`accountSettingsUrl`): sloty `mobile-settings-england`, `emoticons`;
//! - podglądy odnośników (`peeksUrl`): `GET /peeks?url=…`;
//! - centrum powiadomień (`notificationCenterUrl`): rejestracja (JSON), stan usług;
//! - galeria zdjęć profilu (`galleryUrl`): lista, użytkownik, kolejność, usuwanie, opis,
//!   wysłanie zdjęcia (multipart).

// Funkcje mają tyle parametrów, ile żądania klienta GG.
#![allow(clippy::too_many_arguments)]

use super::{HttpRequest, Token, Urls, encode, key, query};

/// Rodzaj rozmówcy w archiwum (jak `Interlocutor.type`: 1 osoba, 2 konferencja).
pub type InterlocutorType = u32;

fn aol(urls: &Urls, token: &Token, method: &'static str, path: String) -> Option<HttpRequest> {
    Some(HttpRequest::new(method, urls.url(key::AOL, &path)?).token(token))
}

pub fn archive_conversations_info(
    urls: &Urls,
    token: &Token,
    uin: u32,
    kind: InterlocutorType,
    id: &str,
    limit: u32,
    offset: u32,
    attachments_max: u32,
) -> Option<HttpRequest> {
    let q = query([
        ("interlocutorType", Some(kind.to_string())),
        ("interlocutorID", Some(id.to_owned())),
        ("limit", Some(limit.to_string())),
        ("offset", Some(offset.to_string())),
        ("attachmentsMaxCount", Some(attachments_max.to_string())),
    ]);
    aol(
        urls,
        token,
        "GET",
        format!("/conversationsInfo/user,{uin}{q}"),
    )
}

pub fn archive_init_index(
    urls: &Urls,
    token: &Token,
    uin: u32,
    begin: &str,
    end: &str,
) -> Option<HttpRequest> {
    let q = query([
        ("beginTime", Some(begin.to_owned())),
        ("endTime", Some(end.to_owned())),
    ]);
    aol(urls, token, "GET", format!("/initIndex/user,{uin}{q}"))
}

pub fn archive_conversation(
    urls: &Urls,
    token: &Token,
    uin: u32,
    conversation: &str,
    strip_html: bool,
    attachments: bool,
) -> Option<HttpRequest> {
    let q = query([
        ("conversationID", Some(conversation.to_owned())),
        ("stripHtml", Some(strip_html.to_string())),
        ("getAttachments", Some(attachments.to_string())),
    ]);
    aol(urls, token, "GET", format!("/conversations/user,{uin}{q}"))
}

pub fn archive_delete_conversation(
    urls: &Urls,
    token: &Token,
    uin: u32,
    conversation: &str,
) -> Option<HttpRequest> {
    let q = query([("conversationID", Some(conversation.to_owned()))]);
    aol(
        urls,
        token,
        "DELETE",
        format!("/conversations/user,{uin}{q}"),
    )
}

pub fn archive_interlocutors(
    urls: &Urls,
    token: &Token,
    uin: u32,
    offset: u32,
    limit: u32,
) -> Option<HttpRequest> {
    let q = query([
        ("offset", Some(offset.to_string())),
        ("limit", Some(limit.to_string())),
    ]);
    aol(urls, token, "GET", format!("/interlocutors/user,{uin}{q}"))
}

pub fn archive_delete_interlocutor(
    urls: &Urls,
    token: &Token,
    uin: u32,
    kind: InterlocutorType,
    id: &str,
) -> Option<HttpRequest> {
    let q = query([
        ("interlocutorType", Some(kind.to_string())),
        ("interlocutorID", Some(id.to_owned())),
    ]);
    aol(
        urls,
        token,
        "DELETE",
        format!("/interlocutors/user,{uin}{q}"),
    )
}

/// Wyszukiwanie w archiwum (wszystkie pola jak w kliencie GG).
#[derive(Debug, Clone, Default)]
pub struct ArchiveSearch {
    pub pattern: String,
    pub interlocutor: Option<(InterlocutorType, String)>,
    pub messages: bool,
    pub strip_html: bool,
    pub attachments_limit: u32,
    pub begin: Option<String>,
    pub end: Option<String>,
}

pub fn archive_search(
    urls: &Urls,
    token: &Token,
    uin: u32,
    s: &ArchiveSearch,
) -> Option<HttpRequest> {
    let q = query([
        ("pattern", Some(s.pattern.clone())),
        (
            "interlocutorType",
            s.interlocutor.as_ref().map(|i| i.0.to_string()),
        ),
        (
            "interlocutorID",
            s.interlocutor.as_ref().map(|i| i.1.clone()),
        ),
        ("messages", Some(s.messages.to_string())),
        ("stripHtml", Some(s.strip_html.to_string())),
        ("attachmentsLimit", Some(s.attachments_limit.to_string())),
        ("beginTime", s.begin.clone()),
        ("endTime", s.end.clone()),
    ]);
    aol(urls, token, "GET", format!("/search/user,{uin}{q}"))
}

/// Ostatnie wiadomości rozmowy (przewijanie wstecz od wiadomości odniesienia).
pub fn archive_last_messages(
    urls: &Urls,
    token: &Token,
    uin: u32,
    kind: InterlocutorType,
    id: &str,
    reference: Option<(&str, &str)>,
    min: u32,
    max: u32,
    strip_html: bool,
    attachments: bool,
) -> Option<HttpRequest> {
    let q = query([
        ("interlocutorType", Some(kind.to_string())),
        ("interlocutorID", Some(id.to_owned())),
        ("referenceConversationID", reference.map(|r| r.0.to_owned())),
        ("referenceGgMessageID", reference.map(|r| r.1.to_owned())),
        ("minCount", Some(min.to_string())),
        ("maxCount", Some(max.to_string())),
        ("stripHtml", Some(strip_html.to_string())),
        ("getAttachments", Some(attachments.to_string())),
    ]);
    aol(urls, token, "GET", format!("/lastMessages/user,{uin}{q}"))
}

pub fn archive_init_view(urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
    aol(urls, token, "GET", format!("/initView/user,{uin}"))
}

pub fn last_conversations(urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "GET",
            urls.url(
                key::CONVERSATIONS,
                &format!("/lastConversations/user,{uin}"),
            )?,
        )
        .token(token),
    )
}

pub fn delete_last_conversation(
    urls: &Urls,
    token: &Token,
    uin: u32,
    kind: InterlocutorType,
    id: &str,
) -> Option<HttpRequest> {
    let q = query([
        ("interlocutorType", Some(kind.to_string())),
        ("interlocutorID", Some(id.to_owned())),
    ]);
    Some(
        HttpRequest::new(
            "DELETE",
            urls.url(
                key::CONVERSATIONS,
                &format!("/lastConversation/user,{uin}{q}"),
            )?,
        )
        .token(token),
    )
}

pub fn notification_state(
    urls: &Urls,
    token: &Token,
    uin: u32,
    id: &str,
    state: &str,
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "POST",
            urls.url(key::NOTIFICATIONS, &format!("/state/uin,{uin}"))?,
        )
        .token(token)
        .form([
            ("id", Some(id.to_owned())),
            ("state", Some(state.to_owned())),
        ]),
    )
}

pub fn notification_templates(urls: &Urls, token: &Token) -> Option<HttpRequest> {
    Some(HttpRequest::new("GET", urls.url(key::NOTIFICATIONS_TEMPLATES, "/lang,pl")?).token(token))
}

pub fn dictionary(urls: &Urls, token: &Token, id: &str) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "GET",
            urls.url(
                key::DICTIONARIES,
                &format!("/dictionaries/lang,pl/id,{}", encode(id)),
            )?,
        )
        .token(token),
    )
}

/// Sloty ustawień konta używane przez klienta GG.
pub const SLOT_MOBILE: &str = "mobile-settings-england";
pub const SLOT_EMOTICONS: &str = "emoticons";

pub fn get_settings(
    urls: &Urls,
    token: &Token,
    uin: u32,
    slot: &str,
    language: &str,
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "GET",
            urls.url(
                key::ACCOUNT_SETTINGS,
                &format!("/settings/user,{uin}/slot,{}", encode(slot)),
            )?,
        )
        .token(token)
        .header("Content-Language", language),
    )
}

pub fn put_settings(
    urls: &Urls,
    token: &Token,
    uin: u32,
    slot: &str,
    values: &[(&str, &str)],
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "PUT",
            urls.url(
                key::ACCOUNT_SETTINGS,
                &format!("/settings/user,{uin}/slot,{}", encode(slot)),
            )?,
        )
        .token(token)
        .form(
            values
                .iter()
                .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned()))),
        ),
    )
}

/// Ustawienie konta „wiadomości od nieznajomych” (slot [`SLOT_MOBILE`]) – klient GG sprawdza je
/// przed losowaniem rozmówcy.
pub const SETTING_STRANGERS: &str = "im_text_message";

/// Wartość ustawienia z odpowiedzi `GET` slotu: `{"result":{"settings":[{"name","value"}]}}`
/// (wpisy z `items` rozwinięte jak w kliencie GG – [`super::privacy::settings`]). `Some(true)`
/// tylko dla `"ON"`; brak ustawienia albo zła odpowiedź – `None`.
pub fn read_setting(body: &[u8], name: &str) -> Option<bool> {
    super::privacy::settings(body)?
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, on)| on)
}

/// Zgoda na wiadomości od nieznajomych (`PUT` slotu z `im_text_message=ON`) – klient GG wysyła
/// ją z okna „zezwól”, zanim zacznie losowanie.
pub fn allow_strangers(urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
    put_settings(urls, token, uin, SLOT_MOBILE, &[(SETTING_STRANGERS, "ON")])
}

pub fn peek(urls: &Urls, token: &Token, url: &str) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "GET",
            urls.url(key::PEEKS, &format!("/peeks?url={}", encode(url)))?,
        )
        .token(token),
    )
}

pub fn notification_center_register(
    urls: &Urls,
    token: &Token,
    external: bool,
    json: Vec<u8>,
) -> Option<HttpRequest> {
    let path = if external {
        "/notifycenter/v1/registerUserExternalService"
    } else {
        "/notifycenter/v1/registerUser"
    };
    Some(
        HttpRequest::new("POST", urls.url(key::NOTIFICATION_CENTER, path)?)
            .token(token)
            .bytes("application/json; charset=UTF-8", json),
    )
}

pub fn notification_center_status(urls: &Urls, token: &Token, lang: &str) -> Option<HttpRequest> {
    let q = query([("lang", Some(lang.to_owned()))]);
    Some(
        HttpRequest::new(
            "GET",
            urls.url(
                key::NOTIFICATION_CENTER,
                &format!("/notifycenter/v1/userServicesStatus{q}"),
            )?,
        )
        .token(token),
    )
}

pub fn gallery_list(urls: &Urls, token: &Token, uin: Option<u32>) -> Option<HttpRequest> {
    let q = query([("uin", uin.map(|u| u.to_string()))]);
    Some(
        HttpRequest::new(
            "GET",
            urls.url(key::GALLERY, &format!("/api/gallery/list{q}"))?,
        )
        .token(token),
    )
}

/// Zdjęcie z galerii profilu ([`parse_gallery`]); obrazek – [`gallery_image_url`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalleryPhoto {
    pub uuid: String,
    pub description: String,
    pub visible: bool,
    pub verified: bool,
    /// Szerokość i wysokość w pikselach (0 – nieznane).
    pub width: u32,
    pub height: u32,
}

/// Najwięcej zdjęć czytanych z listy galerii.
pub const MAX_GALLERY: usize = 256;

/// Odpowiedź na [`gallery_list`]; zdjęcia bez poprawnego identyfikatora są pomijane,
/// `None` – nie lista galerii.
pub fn parse_gallery(body: &[u8]) -> Option<Vec<GalleryPhoto>> {
    let v = super::json(body)?;
    let photos = v.get("data")?.as_array()?;
    Some(
        photos
            .iter()
            .take(MAX_GALLERY)
            .filter_map(|p| {
                let uuid = p.get("uuid")?.as_str()?;
                let ok = (1..=64).contains(&uuid.len())
                    && uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
                let flag = |k: &str, default| {
                    p.get(k)
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(default)
                };
                let side = |k: &str| {
                    p.get("resolution")
                        .and_then(|r| r.get(k))
                        .and_then(super::number)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(0)
                };
                ok.then(|| GalleryPhoto {
                    uuid: uuid.to_owned(),
                    description: super::clean(p.get("description"), 1024, true),
                    visible: flag("visible", true),
                    verified: flag("verified", false),
                    width: side("width"),
                    height: side("height"),
                })
            })
            .collect(),
    )
}

pub fn gallery_user(urls: &Urls, token: &Token) -> Option<HttpRequest> {
    Some(HttpRequest::new("GET", urls.url(key::GALLERY, "/api/user")?).token(token))
}

pub fn gallery_delete(urls: &Urls, token: &Token, uuid: &str) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "DELETE",
            urls.url(key::GALLERY, &format!("/api/gallery/{}", encode(uuid)))?,
        )
        .token(token),
    )
}

pub fn gallery_order(urls: &Urls, token: &Token, json: Vec<u8>) -> Option<HttpRequest> {
    Some(
        HttpRequest::new("PUT", urls.url(key::GALLERY, "/api/gallery/order")?)
            .token(token)
            .bytes("application/json; charset=UTF-8", json),
    )
}

/// Granica części multipart (stała – treść jest binarna, ale sprawdzana na kolizję).
const BOUNDARY: &str = "gadu-rs-7d3a1f0c9b2e";

fn multipart(parts: &[(&str, Option<&str>, &str, &[u8])]) -> Option<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (name, file, ctype, data) in parts {
        if data
            .windows(BOUNDARY.len())
            .any(|w| w == BOUNDARY.as_bytes())
        {
            return None;
        }
        out.extend_from_slice(
            format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"").as_bytes(),
        );
        if let Some(f) = file {
            out.extend_from_slice(
                format!("; filename=\"{}\"", f.replace(['"', '\r', '\n'], "_")).as_bytes(),
            );
        }
        out.extend_from_slice(format!("\r\nContent-Type: {ctype}\r\n\r\n").as_bytes());
        out.extend_from_slice(data);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    Some((format!("multipart/form-data; boundary={BOUNDARY}"), out))
}

/// Opis zdjęcia (`POST api/gallery/<uuid>?optimize=false`, część `description`).
pub fn gallery_describe(
    urls: &Urls,
    token: &Token,
    uuid: &str,
    description_json: &[u8],
) -> Option<HttpRequest> {
    let (ct, body) = multipart(&[(
        "description",
        None,
        "application/json; charset=UTF-8",
        description_json,
    )])?;
    Some(
        HttpRequest::new(
            "POST",
            urls.url(
                key::GALLERY,
                &format!("/api/gallery/{}?optimize=false", encode(uuid)),
            )?,
        )
        .token(token)
        .bytes(&ct, body),
    )
}

/// Nowe zdjęcie w galerii (części `description` i plik).
pub fn gallery_upload(
    urls: &Urls,
    token: &Token,
    optimize: bool,
    description_json: &[u8],
    file_name: &str,
    image: &[u8],
) -> Option<HttpRequest> {
    let kind = super::profile::image_type(image)?;
    let (ct, body) = multipart(&[
        (
            "description",
            None,
            "application/json; charset=UTF-8",
            description_json,
        ),
        ("file", Some(file_name), kind, image),
    ])?;
    Some(
        HttpRequest::new(
            "POST",
            urls.url(key::GALLERY, &format!("/api/gallery?optimize={optimize}"))?,
        )
        .token(token)
        .bytes(&ct, body),
    )
}

/// Kategorie zgłoszenia nadużycia (klient GG: bity 2, 4, 8, 16 → nazwy).
pub mod abuse {
    pub const SPAM: u32 = 2;
    pub const CONTENT: u32 = 4;
    pub const PROFILE: u32 = 8;
    pub const OTHER: u32 = 16;

    /// Nazwy kategorii z bitów (kolejność klienta GG).
    pub fn categories(bits: u32) -> Vec<&'static str> {
        [
            (SPAM, "SPAM"),
            (CONTENT, "CONTENT"),
            (PROFILE, "PROFILE"),
            (OTHER, "OTHER"),
        ]
        .into_iter()
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, n)| n)
        .collect()
    }
}

/// Zgłoszenie nadużycia (`POST <abuseReportUrl>`, JSON z tokenem). Klient GG wysyła numer
/// zgłaszanego, kategorie ([`abuse::categories`]), opis, flagę i identyfikator urządzenia –
/// nazw pól JSON nie ustalono, więc treść podaje program.
pub fn abuse_report(urls: &Urls, token: &Token, json: Vec<u8>) -> Option<HttpRequest> {
    Some(
        HttpRequest::new("POST", urls.get(key::ABUSE_REPORT)?.to_owned())
            .token(token)
            .bytes("application/json; charset=UTF-8", json),
    )
}

/// Potwierdzenie odebrania powiadomienia push (`POST /push/clientConfirm`, JSON; adres
/// stały w kliencie GG, bez tokenu usług).
pub fn push_confirm(urls: &Urls, json: Vec<u8>) -> Option<HttpRequest> {
    Some(
        HttpRequest::new("POST", urls.url(key::PUSH, "/push/clientConfirm")?)
            .bytes("application/json; charset=UTF-8", json),
    )
}

/// Podpowiedzi miast (profil): `GET autocomplete?limit=20&city=…` (adres stały w kliencie).
pub fn city_autocomplete(urls: &Urls, city: &str) -> Option<HttpRequest> {
    urls.url(
        key::AUTOCOMPLETE,
        &format!("/autocomplete?limit=20&city={}", encode(city)),
    )
    .map(|u| HttpRequest::new("GET", u))
}

/// Pomniejszony obrazek z odnośnika (usługa podglądów `peeksMediaUrl`):
/// `…/image/converted?src_path=<adres>&dim=<szer>x<wys>&crop=…&app_id=GG-Android&rotate=auto`.
pub fn peek_image_url(
    urls: &Urls,
    source: &str,
    width: u32,
    height: u32,
    crop: bool,
    format: Option<&str>,
    quality: Option<u8>,
) -> Option<String> {
    let q = query([
        ("src_path", Some(source.to_owned())),
        ("dim", Some(format!("{width}x{height}"))),
        ("crop", Some(crop.to_string())),
        ("app_id", Some("GG-Android".to_owned())),
        ("rotate", Some("auto".to_owned())),
        ("format", format.map(str::to_owned)),
        ("quality", quality.map(|q| q.to_string())),
    ]);
    urls.url(key::PEEKS_MEDIA, &format!("/image/converted{q}"))
}

/// Obrazek z galerii profilu (`<galleryUrl>/api/gallery/<id>`).
pub fn gallery_image_url(urls: &Urls, id: &str) -> Option<String> {
    urls.url(key::GALLERY, &format!("/api/gallery/{}", encode(id)))
}

/// Dane rozpoczęcia rozmowy wideo wysyłane `CliUserApp` (klient GG 4.39.16: `type` =
/// `start`, nazwa i hasło pokoju – w kliencie jeszcze z wartościami zastępczymi; usługa
/// `videoconferenceUrl`).
pub fn videoconference_start(room_name: &str, room_password: &str) -> Vec<u8> {
    serde_json::json!({"type": "start", "roomName": room_name, "roomPassword": room_password})
        .to_string()
        .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strangers_setting() {
        let body = br#"{"result":{"settings":[{"name":"im_read_status","value":"ON"},{"name":"im_text_message","value":"OFF"}]}}"#;
        assert_eq!(read_setting(body, SETTING_STRANGERS), Some(false));
        assert_eq!(read_setting(body, "im_read_status"), Some(true));
        assert_eq!(read_setting(body, "aol_enabled"), None);
        let nested = br#"{"result":{"settings":[{"name":"x","items":[{"name":"im_text_message","value":"ON"}]}]}}"#;
        assert_eq!(read_setting(nested, SETTING_STRANGERS), Some(true));
        assert_eq!(read_setting(b"<html>", SETTING_STRANGERS), None);
        let r = allow_strangers(&Urls::default(), &Token::new("t").unwrap(), 5).unwrap();
        assert_eq!(r.method, "PUT");
        assert!(
            r.url
                .ends_with("/settings/user,5/slot,mobile-settings-england")
        );
        assert_eq!(r.encoded_body().unwrap().1, b"im_text_message=ON");
    }

    #[test]
    fn gallery() {
        let body = br#"{"data":[{"uuid":"ab-1","description":"Morze","verified":true,"visible":false,"resolution":{"width":640,"height":"480"}},
            {"uuid":"../x"},{"uuid":"c"},7]}"#;
        let g = parse_gallery(body).unwrap();
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].width, g[0].height), (640, 480));
        assert!(g[0].verified && !g[0].visible && g[1].visible);
        assert_eq!(g[0].description, "Morze");
        assert_eq!(parse_gallery(br#"{"result":{}}"#), None);
    }

    #[test]
    fn archive_and_peeks() {
        let u = Urls::default();
        let t = Token::new("t").unwrap();
        let r = archive_last_messages(&u, &t, 5, 1, "77", None, 1, 50, true, false).unwrap();
        assert_eq!(
            r.url,
            "https://aol.mpa.gg.pl/lastMessages/user,5?interlocutorType=1&interlocutorID=77&minCount=1&maxCount=50&stripHtml=true&getAttachments=false"
        );
        assert_eq!(
            peek(&u, &t, "https://a/b?c").unwrap().url,
            "https://peeks.mpa.gg.pl/peeks?url=https%3A%2F%2Fa%2Fb%3Fc"
        );
        let mut urls = u.clone();
        urls.0.insert(key::GALLERY.into(), "https://g".into());
        let g = gallery_upload(&urls, &t, true, b"{}", "a\".png", b"\x89PNG\r\n\x1a\n").unwrap();
        let body = String::from_utf8_lossy(&g.encoded_body().unwrap().1).into_owned();
        assert!(body.contains("filename=\"a_.png\""));
    }

    #[test]
    fn other_services() {
        let u = Urls::default();
        assert_eq!(
            abuse::categories(abuse::SPAM | abuse::OTHER),
            vec!["SPAM", "OTHER"]
        );
        assert_eq!(
            abuse_report(&u, &Token::new("t").unwrap(), b"{}".to_vec())
                .unwrap()
                .url,
            "https://nemesis.mpa.gg.pl/abuse-reports"
        );
        assert_eq!(
            push_confirm(&u, vec![]).unwrap().url,
            "https://mobile.gadu-gadu.pl/push/clientConfirm"
        );
        assert_eq!(
            city_autocomplete(&u, "Łódź").unwrap().url,
            "https://login.gg.pl/autocomplete?limit=20&city=%C5%81%C3%B3d%C5%BA"
        );
        assert_eq!(
            peek_image_url(&u, "https://a/b.png", 100, 50, true, None, None).unwrap(),
            "https://i.gg.pl/peeks/image/converted?src_path=https%3A%2F%2Fa%2Fb.png&dim=100x50&crop=true&app_id=GG-Android&rotate=auto"
        );
        assert_eq!(
            videoconference_start("r", "p"),
            br#"{"roomName":"r","roomPassword":"p","type":"start"}"#
        );
    }
}
