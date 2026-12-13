//! Ustawienia prywatności konta – jak sekcja „Prywatność” klienta GG na Androida 4.39.16.
//!
//! Przełączniki są zapisane na serwerze, w slocie [`SLOT_MOBILE`] usługi ustawień konta
//! (`accountSettingsUrl`):
//!
//! - **odczyt** – `GET /settings/user,<numer>/slot,mobile-settings-england` z nagłówkiem
//!   `Content-Language` (język systemu, domyślnie `en`); odpowiedź
//!   `{"result":{"status","settings":[{"name","value","items"?}]}}` – wpis z `items` klient
//!   zastępuje jego elementami (jeden poziom), wartość `"ON"` to włączone, każda inna – wyłączone;
//! - **zapis** – `PUT` tego slotu, formularz z samymi zmienionymi polami (`ON`/`OFF`);
//!   powodzenie = odpowiedź 2xx.
//!
//! Lista osób ignorowanych to grupa specjalna listy kontaktów
//! ([`super::contact_list::ContactList::ignored`], [`super::contact_list::ignore`]) i bit
//! rodzaju kontaktu w sesji ([`crate::Session::set_ignored`]).
//!
//! „Poznaj nowych znajomych” ([`LocalOptions::meet_new_people`]) klient GG trzyma tylko u siebie –
//! pokazuje albo chowa zaproszenie do ruletki na liście kontaktów; serwer o nim nie wie.

use serde_json::Value;

use super::{HttpRequest, Token, Urls, misc};

/// Slot ustawień konta z przełącznikami prywatności.
pub const SLOT_MOBILE: &str = misc::SLOT_MOBILE;

/// Nazwy ustawień w slocie (klucze formularza `PUT` i pola `name` odpowiedzi).
pub mod name {
    /// Stan i opis widoczny dla osób spoza listy kontaktów.
    pub const STATUS_FOR_STRANGERS: &str = "im_read_status";
    /// Wiadomości od osób spoza listy kontaktów.
    pub const MESSAGES_FROM_STRANGERS: &str = "im_text_message";
    /// Odnośniki w wiadomościach od osób spoza listy kontaktów.
    pub const LINKS_FROM_STRANGERS: &str = "im_links_in_message";
    /// Potwierdzenia przeczytania wiadomości.
    pub const READ_RECEIPTS: &str = "message_delivery_report_enabled";
    /// Odznaka GG Premium widoczna dla innych (klient pozwala ją zmienić tylko z GG Premium).
    pub const PREMIUM_INDICATOR: &str = "ggpremium_trophy_enabled";
    /// Archiwum rozmów na serwerze.
    pub const ARCHIVE: &str = "aol_enabled";
    /// Zgody regulaminowe: handlowa, marketingowa, profilowanie.
    pub const TERMS_COMMERCIAL: &str = "terms_commercial_england";
    pub const TERMS_MARKETING: &str = "terms_marketing_england";
    pub const TERMS_PROFILING: &str = "terms_profiling_england";
}

const MAX_SETTINGS: usize = 256;

/// Ustawienia slotu. `None` – serwer ich nie podał (przy odczycie) albo bez zmiany (przy
/// zapisie). Wartości domyślne klienta GG (przed pierwszym odczytem) – wszystkie włączone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrivacySettings {
    pub status_for_strangers: Option<bool>,
    pub messages_from_strangers: Option<bool>,
    pub links_from_strangers: Option<bool>,
    pub read_receipts: Option<bool>,
    pub premium_indicator: Option<bool>,
    pub archive: Option<bool>,
    pub terms_commercial: Option<bool>,
    pub terms_marketing: Option<bool>,
    pub terms_profiling: Option<bool>,
}

impl PrivacySettings {
    /// Domyślne wartości klienta GG – wszystko włączone (zgody regulaminowe – nieznane).
    pub fn client_defaults() -> Self {
        Self {
            status_for_strangers: Some(true),
            messages_from_strangers: Some(true),
            links_from_strangers: Some(true),
            read_receipts: Some(true),
            premium_indicator: Some(true),
            archive: Some(true),
            ..Self::default()
        }
    }

    fn fields(&self) -> [(&'static str, Option<bool>); 9] {
        [
            (name::TERMS_COMMERCIAL, self.terms_commercial),
            (name::TERMS_MARKETING, self.terms_marketing),
            (name::TERMS_PROFILING, self.terms_profiling),
            (name::STATUS_FOR_STRANGERS, self.status_for_strangers),
            (name::MESSAGES_FROM_STRANGERS, self.messages_from_strangers),
            (name::LINKS_FROM_STRANGERS, self.links_from_strangers),
            (name::PREMIUM_INDICATOR, self.premium_indicator),
            (name::ARCHIVE, self.archive),
            (name::READ_RECEIPTS, self.read_receipts),
        ]
    }

    fn field_mut(&mut self, n: &str) -> Option<&mut Option<bool>> {
        Some(match n {
            name::STATUS_FOR_STRANGERS => &mut self.status_for_strangers,
            name::MESSAGES_FROM_STRANGERS => &mut self.messages_from_strangers,
            name::LINKS_FROM_STRANGERS => &mut self.links_from_strangers,
            name::READ_RECEIPTS => &mut self.read_receipts,
            name::PREMIUM_INDICATOR => &mut self.premium_indicator,
            name::ARCHIVE => &mut self.archive,
            name::TERMS_COMMERCIAL => &mut self.terms_commercial,
            name::TERMS_MARKETING => &mut self.terms_marketing,
            name::TERMS_PROFILING => &mut self.terms_profiling,
            _ => return None,
        })
    }

    /// Ustawienia z odpowiedzi `GET` slotu; zła odpowiedź – `None`, nieznane nazwy pomijane.
    pub fn parse(body: &[u8]) -> Option<Self> {
        let mut out = Self::default();
        for (n, on) in settings(body)? {
            if let Some(f) = out.field_mut(&n) {
                *f = Some(on);
            }
        }
        Some(out)
    }

    /// Pola formularza `PUT` – tylko podane (`Some`).
    pub fn form(&self) -> Vec<(&'static str, &'static str)> {
        self.fields()
            .into_iter()
            .filter_map(|(n, v)| Some((n, if v? { "ON" } else { "OFF" })))
            .collect()
    }

    /// Czy nic nie jest ustawione (zapis nie ma sensu).
    pub fn is_empty(&self) -> bool {
        self.fields().iter().all(|(_, v)| v.is_none())
    }

    /// Nałożenie podanych pól `other` (np. po udanym zapisie).
    pub fn apply(&mut self, other: &Self) {
        for (n, v) in other.fields() {
            if let (Some(v), Some(f)) = (v, self.field_mut(n)) {
                *f = Some(v);
            }
        }
    }
}

/// Wszystkie ustawienia z odpowiedzi `GET` slotu (nazwa, włączone) – po rozwinięciu `items`
/// jak w kliencie GG. Zła odpowiedź – `None`.
pub fn settings(body: &[u8]) -> Option<Vec<(String, bool)>> {
    let json = super::json(body)?;
    let list = json.get("result")?.get("settings")?.as_array()?;
    let mut out = Vec::new();
    for s in list.iter().take(MAX_SETTINGS) {
        match s.get("items").and_then(Value::as_array) {
            Some(items) => out.extend(items.iter().take(MAX_SETTINGS).filter_map(entry)),
            None => out.extend(entry(s)),
        }
        if out.len() > MAX_SETTINGS {
            out.truncate(MAX_SETTINGS);
            break;
        }
    }
    Some(out)
}

fn entry(v: &Value) -> Option<(String, bool)> {
    let n = v.get("name")?.as_str()?;
    (n.len() <= 128).then_some(())?;
    Some((
        n.to_owned(),
        v.get("value").and_then(Value::as_str) == Some("ON"),
    ))
}

/// Odczyt ustawień prywatności (`GET` slotu). `language` – jak w kliencie GG język systemu
/// (pusty → `en`).
pub fn get(urls: &Urls, token: &Token, uin: u32, language: &str) -> Option<HttpRequest> {
    let lang = if language.is_empty() { "en" } else { language };
    misc::get_settings(urls, token, uin, SLOT_MOBILE, lang)
}

/// Zapis zmienionych ustawień (`PUT` slotu); nic do zapisania – `None`.
pub fn put(urls: &Urls, token: &Token, uin: u32, changes: &PrivacySettings) -> Option<HttpRequest> {
    (!changes.is_empty()).then_some(())?;
    misc::put_settings(urls, token, uin, SLOT_MOBILE, &changes.form())
}

/// Ustawienia trzymane tylko przez program (klient GG – lokalne preferencje).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalOptions {
    /// „Poznaj nowych znajomych” – zaproszenie do ruletki ([`super::roulette`]) na liście
    /// kontaktów. Domyślnie włączone; zamknięcie zaproszenia (po potwierdzeniu) je wyłącza.
    /// Nie wpływa na samo losowanie – to wymaga [`name::MESSAGES_FROM_STRANGERS`].
    pub meet_new_people: bool,
}

impl Default for LocalOptions {
    fn default() -> Self {
        Self {
            meet_new_people: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_form() {
        let body = br#"{"result":{"status":0,"settings":[
            {"name":"im_read_status","value":"OFF"},
            {"name":"grupa","items":[
                {"name":"im_text_message","value":"ON"},
                {"name":"message_delivery_report_enabled","value":"x"}]},
            {"name":"nieznane","value":"ON"},
            {"value":"ON"}]}}"#;
        let p = PrivacySettings::parse(body).unwrap();
        assert_eq!(p.status_for_strangers, Some(false));
        assert_eq!(p.messages_from_strangers, Some(true));
        assert_eq!(p.read_receipts, Some(false));
        assert_eq!(p.links_from_strangers, None);
        assert!(PrivacySettings::parse(b"<html>").is_none());
        assert_eq!(settings(body).unwrap().len(), 4);

        let mut d = PrivacySettings::client_defaults();
        assert_eq!(d.read_receipts, Some(true));
        d.apply(&p);
        assert_eq!(
            (d.status_for_strangers, d.links_from_strangers),
            (Some(false), Some(true))
        );

        let ch = PrivacySettings {
            links_from_strangers: Some(false),
            read_receipts: Some(true),
            ..PrivacySettings::default()
        };
        assert_eq!(
            ch.form(),
            vec![
                ("im_links_in_message", "OFF"),
                ("message_delivery_report_enabled", "ON")
            ]
        );
        let (u, t) = (Urls::default(), Token::new("t").unwrap());
        let r = put(&u, &t, 5, &ch).unwrap();
        assert_eq!(r.method, "PUT");
        assert!(
            r.url
                .ends_with("/settings/user,5/slot,mobile-settings-england")
        );
        assert!(put(&u, &t, 5, &PrivacySettings::default()).is_none());
        let r = get(&u, &t, 5, "").unwrap();
        assert!(
            r.headers
                .contains(&("Content-Language".into(), "en".into()))
        );
        assert!(LocalOptions::default().meet_new_people);
    }
}
