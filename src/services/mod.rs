//! Usługi HTTP sieci GG – żądania jak w kliencie GG na Androida 4.39.16.
//! Funkcje nie łączą się z siecią: budują [`HttpRequest`], a program
//! wysyła je swoim klientem HTTPS (albo `crate::net::https` z funkcją `tokio`).
//!
//! Uwierzytelnienie: token z sesji (`SrvAccessToken`, [`crate::Event::AccessToken`])
//! w nagłówku `Authorization: IMToken <token>` – **tylko przez HTTPS** (klient GG po HTTP go
//! nie wysyła). Adresy usług klient GG bierze z publicznej konfiguracji
//! ([`Urls::from_config`]); [`Urls::default`] ma adresy domyślne klienta.
//!
//! Dane z sieci są obce: odpowiedzi mają limit, JSON jest sprawdzany, teksty – oczyszczane
//! tam, gdzie biblioteka je odczytuje.

pub mod account;
pub mod archive;
pub mod contact_list;
pub mod contacts;
pub mod drive;
pub mod misc;
pub mod notifications;
pub mod outbox;
pub mod premium;
pub mod privacy;
pub mod profile;
pub mod roulette;

use std::collections::BTreeMap;

use serde_json::Value;

/// Najdłuższa odpowiedź usługi czytana przez bibliotekę (największe są strony archiwum rozmów
/// i lista kontaktów).
pub const MAX_REPLY: usize = 8 * 1024 * 1024;
/// Najdłuższy token.
pub const MAX_TOKEN: usize = 4096;

/// Token usług (sekret – bez treści w `Debug`).
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(***)")
    }
}

impl Token {
    /// Token: drukowalne ASCII bez spacji, do [`MAX_TOKEN`] (inaczej nie może trafić do
    /// nagłówka).
    pub fn new(t: &str) -> Option<Self> {
        let ok = !t.is_empty() && t.len() <= MAX_TOKEN && t.bytes().all(|b| b.is_ascii_graphic());
        ok.then(|| Self(t.to_owned()))
    }

    pub fn header(&self) -> String {
        format!("IMToken {}", self.0)
    }
}

/// Treść żądania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Empty,
    /// Formularz `application/x-www-form-urlencoded` (pola `None` klient GG pomija).
    Form(Vec<(String, String)>),
    /// Dane z typem (obrazek, plik, JSON…).
    Bytes {
        content_type: String,
        data: Vec<u8>,
    },
}

/// Żądanie do wysłania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Body,
    /// Czy żądanie niesie token (program musi użyć HTTPS).
    pub authorized: bool,
}

impl HttpRequest {
    pub fn new(method: &'static str, url: String) -> Self {
        Self {
            method,
            url,
            headers: vec![("Accept".into(), "application/json".into())],
            body: Body::Empty,
            authorized: false,
        }
    }

    pub fn token(mut self, t: &Token) -> Self {
        self.headers.push(("Authorization".into(), t.header()));
        self.authorized = true;
        self
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn form<K: Into<String>>(
        mut self,
        fields: impl IntoIterator<Item = (K, Option<String>)>,
    ) -> Self {
        self.body = Body::Form(
            fields
                .into_iter()
                .filter_map(|(k, v)| Some((k.into(), v?)))
                .collect(),
        );
        self
    }

    pub fn bytes(mut self, content_type: &str, data: Vec<u8>) -> Self {
        self.body = Body::Bytes {
            content_type: content_type.into(),
            data,
        };
        self
    }

    /// Treść do wysłania i jej typ (`None` – bez treści; program wysyła wtedy
    /// `Content-Length: 0` przy POST/PUT – bez niego centrum logowania odpowiada 411).
    pub fn encoded_body(&self) -> Option<(String, Vec<u8>)> {
        match &self.body {
            Body::Empty => None,
            Body::Form(f) => Some((
                "application/x-www-form-urlencoded; charset=UTF-8".into(),
                form_encode(f).into_bytes(),
            )),
            Body::Bytes { content_type, data } => Some((content_type.clone(), data.clone())),
        }
    }

    /// Adres `https://` (token idzie tylko tak).
    pub fn is_https(&self) -> bool {
        self.url.starts_with("https://")
    }
}

/// Kodowanie wartości w adresie i formularzu.
pub fn encode(s: &str) -> String {
    crate::hub::encode_query(s)
}

pub fn form_encode(fields: &[(String, String)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Zapytanie z pól (pomija `None`).
pub fn query<K: AsRef<str>>(fields: impl IntoIterator<Item = (K, Option<String>)>) -> String {
    let q: Vec<String> = fields
        .into_iter()
        .filter_map(|(k, v)| Some(format!("{}={}", encode(k.as_ref()), encode(&v?))))
        .collect();
    if q.is_empty() {
        String::new()
    } else {
        format!("?{}", q.join("&"))
    }
}

/// Odpowiedź usługi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Treść jako JSON (obiekt albo tablica; za duża albo nieczytelna – `None`).
    pub fn json(&self) -> Option<Value> {
        json(&self.body)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub fn json(body: &[u8]) -> Option<Value> {
    if body.is_empty() || body.len() > MAX_REPLY {
        return None;
    }
    serde_json::from_slice::<Value>(body)
        .ok()
        .filter(|v| v.is_object() || v.is_array())
}

/// Liczba z JSON: liczba albo tekst z samych cyfr (serwer GG podaje część liczb tekstem;
/// klient GG czyta je przez `getInt`).
pub fn number(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => {
            let s = s.trim();
            let digits = !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| s.parse().ok()).flatten()
        }
        _ => None,
    }
}

/// Tekst z pola: bez znaków sterujących (poza nowym wierszem przy `multiline`), do `max`
/// znaków, bez białych znaków na brzegach.
pub fn clean(v: Option<&Value>, max: usize, multiline: bool) -> String {
    let s = v.and_then(Value::as_str).unwrap_or_default();
    let t: String = s
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .take(max)
        .collect();
    let t = t.trim();
    if multiline {
        t.to_owned()
    } else {
        t.replace('\n', " ")
    }
}

/// Klucze adresów usług (nazwy jak w ustawieniach klienta GG).
pub mod key {
    pub const APPMSG: &str = "appmsgUrl";
    pub const AUTH_CENTER: &str = "authCenterUrl";
    /// Szablon z `%USER%` (numer).
    pub const AUTHCENTER_TOKEN: &str = "authcenterTokenUrl";
    pub const AUTHCENTER_REMIND: &str = "authcenterRemindUrl";
    /// Szablon z `%TOKEN%` i `%UIN%`.
    pub const EDIT_PROFILE: &str = "editProfileUrl";
    /// Szablon z `%UIN%`.
    pub const ENGLAND_MIGRATION: &str = "englandMigrationUrl";
    pub const REGISTRATION: &str = "registrationUrl";
    pub const TOS: &str = "tosUrl";
    pub const PRIVACY_POLICY: &str = "privacyPolicyUrl";
    pub const PROFILING_PARTNERS: &str = "profilingPartnersUrl";
    pub const UNICONTACTER: &str = "unicontacterUrl";
    pub const PUBDIR: &str = "pubdirUrl";
    pub const AVATARS_UPLOAD: &str = "avatarsUploadUrl";
    pub const AVATARS_DOWNLOAD: &str = "avatarsDownloadUrl";
    pub const VEGAS: &str = "vegasUrl";
    pub const EDISC: &str = "ediscUrl";
    pub const AOL: &str = "aolUrl";
    pub const CONVERSATIONS: &str = "conversationsUrl";
    pub const PEEKS: &str = "peeksUrl";
    pub const PEEKS_MEDIA: &str = "peeksMediaUrl";
    pub const INVITATIONS: &str = "invitationsUrl";
    pub const NOTIFICATIONS: &str = "notificationsUrl";
    pub const NOTIFICATIONS_STATS: &str = "notificationsStatsUrl";
    pub const NOTIFICATIONS_TEMPLATES: &str = "notificationsTemplatesUrl";
    pub const NOTIFICATIONS_ICONS: &str = "notificationsIconsUrl";
    pub const NOTIFICATION_CENTER: &str = "notificationCenterUrl";
    pub const DICTIONARIES: &str = "dictionariesUrl";
    pub const PASSER: &str = "passerUrl";
    pub const ACCOUNT_SETTINGS: &str = "accountSettingsUrl";
    pub const GALLERY: &str = "galleryUrl";
    pub const ABUSE_REPORT: &str = "abuseReportUrl";
    pub const VIDEOCONFERENCE: &str = "videoconferenceUrl";
    /// Stały w kliencie GG (`premium-api.gg.pl`); w konfiguracji – `gg-premium`.
    pub const GG_PREMIUM: &str = "ggPremiumUrl";
    /// Stały w kliencie GG: potwierdzenia push (`mobile.gadu-gadu.pl`).
    pub const PUSH: &str = "pushUrl";
    /// Stały w kliencie GG: podpowiedzi miast (`login.gg.pl`).
    pub const AUTOCOMPLETE: &str = "autocompleteUrl";
    pub const WOSP: &str = "wospUrl";
}

/// Publiczna konfiguracja klienta GG (bez tokenu).
pub const CONFIG_URL: &str = "https://configs.mpa.gg.pl/configs";

/// Żądanie konfiguracji (klient GG: `platformType=mobile&platform=Android` i dane
/// urządzenia – tu opcjonalne).
pub fn config_request(
    version: Option<&str>,
    setup: Option<&str>,
    revision: Option<&str>,
) -> HttpRequest {
    let q = query([
        ("platformType", Some("mobile".to_owned())),
        ("platform", Some("Android".to_owned())),
        ("setup", setup.map(str::to_owned)),
        ("revision", revision.map(str::to_owned)),
        ("version", version.map(str::to_owned)),
    ]);
    HttpRequest::new("GET", format!("{CONFIG_URL}{q}"))
}

/// Dane urządzenia w żądaniu konfiguracji (`ua_*`). Klient GG zamienia w nich „/” na „_”.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigDevice {
    /// Poziom API systemu (`ua_platformVersion`).
    pub platform_version: u32,
    pub manufacturer: String,
    pub model: String,
    /// Wersja systemu (`ua_firmwareVersion`).
    pub firmware: String,
}

/// Rewizja pobranej konfiguracji (`result.revision`, `result.argsHash`) – klient GG wysyła ją
/// przy następnym pobraniu zamiast `setup=1`; odpowiedź 304 – konfiguracja bez zmian.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigRevision {
    pub revision: String,
    pub args_hash: String,
}

/// Najdłuższe pole tekstowe w zapytaniu konfiguracji i w rewizji.
pub const MAX_CONFIG_FIELD: usize = 256;

fn config_field(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_CONFIG_FIELD)
        .map(|c| if c == '/' { '_' } else { c })
        .collect()
}

/// Pełne żądanie konfiguracji jak w kliencie GG: bez rewizji `setup=1`, z rewizją
/// `revision` + `argsHash`; dane urządzenia `ua_*`.
pub fn config_request_full(
    version: &str,
    revision: Option<&ConfigRevision>,
    device: &ConfigDevice,
) -> HttpRequest {
    let q = query([
        ("platformType", Some("mobile".to_owned())),
        ("platform", Some("Android".to_owned())),
        ("setup", revision.is_none().then(|| "1".to_owned())),
        ("revision", revision.map(|r| config_field(&r.revision))),
        ("argsHash", revision.map(|r| config_field(&r.args_hash))),
        (
            "ua_platformVersion",
            Some(device.platform_version.to_string()),
        ),
        ("version", Some(config_field(version))),
        ("ua_manufacturer", Some(config_field(&device.manufacturer))),
        ("ua_model", Some(config_field(&device.model))),
        ("ua_firmwareVersion", Some(config_field(&device.firmware))),
    ]);
    HttpRequest::new("GET", format!("{CONFIG_URL}{q}"))
}

/// Rewizja z odpowiedzi konfiguracji (pusta albo za długa – `None`).
pub fn parse_config_revision(body: &[u8]) -> Option<ConfigRevision> {
    let v = json(body)?;
    let r = v.get("result")?;
    let field = |k: &str| {
        r.get(k)?
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= MAX_CONFIG_FIELD)
            .map(str::to_owned)
    };
    Some(ConfigRevision {
        revision: field("revision")?,
        args_hash: field("argsHash")?,
    })
}

/// Ścieżki w `result.configs[0].apis` → klucze (jak klient GG).
const API_PATHS: [(&str, &str, &str); 27] = [
    ("appmsg", "url", key::APPMSG),
    ("unicontacter", "url", key::UNICONTACTER),
    ("notifications", "url", key::NOTIFICATIONS),
    ("notifications", "stats", key::NOTIFICATIONS_STATS),
    ("notifications", "templates", key::NOTIFICATIONS_TEMPLATES),
    ("notifications", "icons", key::NOTIFICATIONS_ICONS),
    ("invitations", "url", key::INVITATIONS),
    ("pubdir", "url", key::PUBDIR),
    ("account-settings", "url", key::ACCOUNT_SETTINGS),
    ("avatars", "res", key::AVATARS_DOWNLOAD),
    ("avatars", "url", key::AVATARS_UPLOAD),
    ("peeks", "url", key::PEEKS),
    ("peeks", "media", key::PEEKS_MEDIA),
    ("edisc", "url", key::EDISC),
    ("archive", "url", key::AOL),
    ("dictionaries", "res", key::DICTIONARIES),
    ("authcenter", "url", key::AUTH_CENTER),
    ("authcenter", "tokenUrl", key::AUTHCENTER_TOKEN),
    ("vegas", "url", key::VEGAS),
    ("conversations", "url", key::CONVERSATIONS),
    ("nemesis", "url", key::ABUSE_REPORT),
    ("notification-center", "url", key::NOTIFICATION_CENTER),
    ("gallery", "url", key::GALLERY),
    ("videoconference", "url", key::VIDEOCONFERENCE),
    ("passer", "url", key::PASSER),
    ("gg-premium", "url", key::GG_PREMIUM),
    ("pusher", "url", "pusherUrl"),
];

/// Adresy stron konta w `iapps.authcenter.<język>`.
const PAGE_KEYS: [(&str, &str); 7] = [
    ("editProfileUrl", key::EDIT_PROFILE),
    ("englandMigrationUrl", key::ENGLAND_MIGRATION),
    ("remindPasswordUrl", key::AUTHCENTER_REMIND),
    ("registrationUrl", key::REGISTRATION),
    ("tosUrl", key::TOS),
    ("privacyPolicyUrl", key::PRIVACY_POLICY),
    ("profilingPartnersUrl", key::PROFILING_PARTNERS),
];

/// Adresy usług.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Urls(pub BTreeMap<String, String>);

impl Default for Urls {
    /// Domyślne adresy klienta GG 4.39.16.
    fn default() -> Self {
        let known = [
            (
                key::APPMSG,
                "https://appmsg.gadu-gadu.pl/appsvc/appmsg_mgg.asp",
            ),
            (key::UNICONTACTER, "https://contacter.mpa.gg.pl"),
            (key::NOTIFICATIONS, "https://notifications.mpa.gg.pl"),
            (
                key::NOTIFICATIONS_STATS,
                "https://notifications.mpa.gg.pl/stats",
            ),
            (
                key::NOTIFICATIONS_TEMPLATES,
                "https://notifications-dictionaries.gg.pl/templates",
            ),
            (
                key::NOTIFICATIONS_ICONS,
                "https://notifications-i.gg.pl/icons",
            ),
            (key::INVITATIONS, "https://invitations.mpa.gg.pl"),
            (key::PUBDIR, "https://pubdir.mpa.gg.pl"),
            (key::ACCOUNT_SETTINGS, "https://account-settings.mpa.gg.pl"),
            (key::AVATARS_DOWNLOAD, "https://avatars.gg.pl"),
            (key::AVATARS_UPLOAD, "https://avatars.mpa.gg.pl"),
            (key::PEEKS, "https://peeks.mpa.gg.pl"),
            (key::PEEKS_MEDIA, "https://i.gg.pl/peeks"),
            (key::EDISC, "https://drive.mpa.gg.pl"),
            (key::AOL, "https://aol.mpa.gg.pl"),
            (key::DICTIONARIES, "https://dictionaries.gg.pl/dictionaries"),
            (key::AUTH_CENTER, "https://login.mpa.gg.pl"),
            (
                key::AUTHCENTER_TOKEN,
                "https://login.mpa.gg.pl/sessionToken/user,%USER%",
            ),
            (key::VEGAS, "https://vegas.mpa.gg.pl"),
            (key::CONVERSATIONS, "https://conversations.mpa.gg.pl"),
            (key::ABUSE_REPORT, "https://nemesis.mpa.gg.pl/abuse-reports"),
            (
                key::NOTIFICATION_CENTER,
                "https://notification-center.gg.pl",
            ),
            (key::GALLERY, "https://gallery.gg.pl"),
            (key::VIDEOCONFERENCE, "https://vc.gg.pl"),
            (key::PASSER, "https://passer.mpa.gg.pl"),
            (key::GG_PREMIUM, "https://premium-api.gg.pl"),
            (key::PUSH, "https://mobile.gadu-gadu.pl"),
            (key::AUTOCOMPLETE, "https://login.gg.pl"),
            (
                key::EDIT_PROFILE,
                "https://login.gg.pl/mobileauthorize?target=profile&code=%TOKEN%&userId=%UIN%",
            ),
            (
                key::ENGLAND_MIGRATION,
                "https://login.gg.pl/rd_login?login=%UIN%&redirect_url=https%3A%2F%2Flogin.gg.pl/englandmigration/migrationForm",
            ),
            (
                key::REGISTRATION,
                "https://login.gg.pl/register2/create-gg?client_id=08f65d0cfea2181f398bcb954b0dc527&origin=https%3A%2F%2Flogin.gg.pl",
            ),
            (
                key::AUTHCENTER_REMIND,
                "https://login.gg.pl/account/remindPassword/?client_id=08f65d0cfea2181f398bcb954b0dc527&origin=https%3A%2F%2Flogin.gg.pl",
            ),
            (key::TOS, "https://www.gg.pl/info/regulamin/"),
            (
                key::PRIVACY_POLICY,
                "https://www.gg.pl/info/polityka-prywatnosci/",
            ),
            (key::PROFILING_PARTNERS, "https://www.gg.pl/info/partnerzy/"),
        ];
        Self(
            known
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }
}

fn usable(u: &str) -> bool {
    u.len() <= 2048 && u.starts_with("https://")
}

impl Urls {
    /// Adresy z odpowiedzi konfiguracji (format klienta GG: `result.configs[0].apis.<usługa>.
    /// <pole>` i `iapps.authcenter.<język>` – brak języka: `en`). Brakujące i nie-HTTPS – z
    /// wartości domyślnych (hub może być `http://`).
    pub fn from_config(body: &[u8], language: &str) -> Option<Self> {
        let v = json(body)?;
        let cfg = v.pointer("/result/configs/0")?;
        let apis = cfg.get("apis")?;
        let mut urls = Self::default();
        for (service, field, k) in API_PATHS {
            if let Some(u) = apis
                .get(service)
                .and_then(|s| s.get(field))
                .and_then(Value::as_str)
                && (usable(u) || (k == key::APPMSG && u.starts_with("http://") && u.len() <= 2048))
            {
                urls.0.insert(k.to_owned(), u.to_owned());
            }
        }
        let pages = cfg
            .pointer("/iapps/authcenter")
            .and_then(|a| a.get(language).or_else(|| a.get("en")));
        for (field, k) in PAGE_KEYS {
            if let Some(u) = pages
                .and_then(|p| p.get(field))
                .and_then(Value::as_str)
                .filter(|u| usable(u))
            {
                urls.0.insert(k.to_owned(), u.to_owned());
            }
        }
        if let Some(u) = cfg
            .pointer("/iapps/wosp/url")
            .and_then(Value::as_str)
            .filter(|u| usable(u))
        {
            urls.0.insert(key::WOSP.to_owned(), u.to_owned());
        }
        Some(urls)
    }

    /// Adres usługi bez końcowego „/”.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .get(key)
            .map(|s| s.trim_end_matches('/'))
            .filter(|s| !s.is_empty())
    }

    pub(crate) fn url(&self, key: &str, path: &str) -> Option<String> {
        Some(format!("{}{path}", self.get(key)?))
    }

    /// Adres z szablonu (`%USER%`, `%UIN%`, `%TOKEN%` – wartości zakodowane).
    pub fn template(&self, key: &str, values: &[(&str, &str)]) -> Option<String> {
        let mut u = self.0.get(key)?.clone();
        for (name, value) in values {
            u = u.replace(&format!("%{name}%"), &encode(value));
        }
        let left = ["%USER%", "%UIN%", "%TOKEN%"].iter().any(|t| u.contains(t));
        (!left).then_some(u)
    }
}

/// Ustawienia klienta z konfiguracji (poza adresami).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClientSettings {
    pub review_delay_days: Option<i64>,
    /// Najstarsza wspierana wersja klienta (`minfo.version.minimal`).
    pub minimal_version: Option<i64>,
    pub phone_confirmation_enabled: bool,
    pub phone_confirmation_interval: Option<i64>,
    pub address_book_sync_enabled: bool,
    pub address_book_sync_interval: Option<i64>,
    /// Akcja WOŚP (początek, koniec – ms).
    pub wosp: Option<(i64, i64)>,
    /// Korzyści GG Premium (`ggPremiumBenefits`, JSON z serwera).
    pub premium_benefits: Option<Value>,
}

impl ClientSettings {
    pub fn from_config(body: &[u8]) -> Option<Self> {
        let v = json(body)?;
        let cfg = v.pointer("/result/configs/0")?;
        let flag = |p: &str| cfg.pointer(p).and_then(Value::as_str) == Some("1");
        let int = |p: &str| {
            cfg.pointer(p)
                .and_then(|x| x.as_i64().or_else(|| x.as_str()?.parse().ok()))
        };
        let wosp = match (int("/iapps/wosp/start"), int("/iapps/wosp/end")) {
            (Some(a), Some(b)) => Some((a * 1000, b * 1000)),
            _ => None,
        };
        Some(Self {
            review_delay_days: int("/reviewDelayDays"),
            minimal_version: int("/apis/minfo/version/minimal"),
            phone_confirmation_enabled: flag("/iapps/babilon/phoneConfirmationEnabled"),
            phone_confirmation_interval: int("/iapps/babilon/phoneConfirmationInterval"),
            address_book_sync_enabled: flag("/iapps/babilon/addrBookSyncEnabled"),
            address_book_sync_interval: int("/iapps/babilon/addrBookSyncInterval"),
            wosp,
            premium_benefits: cfg.get("ggPremiumBenefits").cloned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_forms() {
        assert!(Token::new("a b").is_none());
        assert!(Token::new("a\r\nX: y").is_none());
        let t = Token::new("sekret").unwrap();
        assert_eq!(format!("{t:?}"), "Token(***)");
        let r = HttpRequest::new("POST", "https://x/".into())
            .token(&t)
            .form([("a[]", Some("1,2".to_owned())), ("b", None)]);
        assert_eq!(r.encoded_body().unwrap().1, b"a%5B%5D=1%2C2");
        assert!(
            r.headers
                .contains(&("Authorization".into(), "IMToken sekret".into()))
        );
        assert_eq!(
            query([("x", Some("ł".to_owned())), ("y", None)]),
            "?x=%C5%82"
        );
    }

    #[test]
    fn config_urls() {
        let body = br#"{"result":{"configs":[{"reviewDelayDays":3,"apis":{"vegas":{"url":"https://v.example/"},"archive":{"url":"http://plain"},"minfo":{"version":{"minimal":7}}},
            "iapps":{"authcenter":{"en":{"tosUrl":"https://t.example"}},"babilon":{"phoneConfirmationEnabled":"1"}},"ggPremiumBenefits":{"a":1}}]}}"#;
        let u = Urls::from_config(body, "pl").unwrap();
        assert_eq!(u.get(key::VEGAS), Some("https://v.example"));
        assert_eq!(u.get(key::AOL), Some("https://aol.mpa.gg.pl"));
        assert_eq!(u.get(key::TOS), Some("https://t.example"));
        let c = ClientSettings::from_config(body).unwrap();
        assert_eq!(
            (
                c.review_delay_days,
                c.minimal_version,
                c.phone_confirmation_enabled
            ),
            (Some(3), Some(7), true)
        );
        assert!(c.premium_benefits.is_some());
        assert_eq!(
            Urls::default()
                .template(key::EDIT_PROFILE, &[("TOKEN", "a b"), ("UIN", "5")])
                .unwrap(),
            "https://login.gg.pl/mobileauthorize?target=profile&code=a%20b&userId=5"
        );
        assert!(
            config_request(Some("4.39.16"), None, None)
                .url
                .ends_with("platformType=mobile&platform=Android&version=4.39.16")
        );
    }

    #[test]
    fn config_full() {
        let d = ConfigDevice {
            platform_version: 34,
            manufacturer: "A/B".into(),
            model: "M 1".into(),
            firmware: "14".into(),
        };
        let u = config_request_full("4.39.16", None, &d).url;
        assert!(u.contains("&setup=1&ua_platformVersion=34&version=4.39.16&ua_manufacturer=A_B&ua_model=M%201&ua_firmwareVersion=14"));
        assert!(!u.contains("revision"));
        let r = parse_config_revision(br#"{"result":{"revision":"7","argsHash":"ab"}}"#).unwrap();
        let u = config_request_full("4.39.16", Some(&r), &d).url;
        assert!(u.contains("revision=7&argsHash=ab&") && !u.contains("setup"));
        assert_eq!(
            parse_config_revision(br#"{"result":{"revision":"","argsHash":"a"}}"#),
            None
        );
        assert_eq!(
            parse_config_revision(br#"{"result":{"revision":1,"argsHash":"a"}}"#),
            None
        );
        let long = format!(
            r#"{{"result":{{"revision":"{}","argsHash":"a"}}}}"#,
            "x".repeat(300)
        );
        assert_eq!(parse_config_revision(long.as_bytes()), None);
    }

    #[test]
    fn numbers() {
        assert_eq!(number(&Value::from("123")), Some(123));
        assert_eq!(number(&Value::from(5)), Some(5));
        assert_eq!(number(&Value::from("-5")), None);
        assert_eq!(number(&Value::from("12a")), None);
        assert_eq!(clean(Some(&Value::from(" a\u{7}\nb ")), 10, false), "a b");
    }
}
