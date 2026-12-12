//! Powiadomienia GG i zaproszenia do znajomych – jak w kliencie GG na Androida.
//!
//! Powiadomienia przychodzą zdarzeniem sesji `SrvEvent` (rodzaj 2, JSON) o typie:
//!
//! - `notifications/new` – nowe (`items[]`, `templatesVersion`), `notifications/list` – cała
//!   lista (klient dopisuje tylko nieznane), `notifications/state` – zmiany stanu (`items[]`:
//!   `id`, `state`) z innej sesji;
//! - `invitations/new` – zaproszenia wysłane przez nas (`items[]`: `id`, `subtype`, `status`,
//!   `expirationDate`, `recipient` {`id`, `label`}), `invitations/state-change` – zmiana
//!   stanu zaproszenia (`items[]`: `id`, `status`).
//!
//! Powiadomienie (`id`, `releaseAt`, `expiresAt`, `subtype`, `target`, `action`, `state`,
//! `template`, `sender` {`id`}, `args`) ma stan `NS_*`, który zmienia się tylko naprzód
//! (`POST notificationsUrl/state/uin,<numer>`). Przeczytanie – `NS_READ`, usunięcie –
//! `NS_DELETED`. Powiadomienie z akcją `handle_invitation` (podtyp `invitations/contacts`)
//! ma w `args` `invitationId`; szczegóły zaproszenia – `GET invitations/user,<numer>/id,<id>`
//! (`result.invitations[]`, przyciski z `status` i `additionalStatus`).
//!
//! Klient GG na zaproszenie od osoby:
//!
//! - **przyjmij** – dodaje nadawcę do listy kontaktów ([`super::contact_list::add_contact`]) i ustawia
//!   powiadomieniu `NS_READ` (zaproszenia nie zmienia – [`accept`]);
//! - **odrzuć** – zaproszenie `rejected` (z `additionalStatus` przycisku) i `NS_DELETED`
//!   ([`reject`]); **ukryj** – `hidden` i `NS_DELETED` ([`hide`]).
//!
//! Zaproszenie do znajomych wysyła się kontaktowi z listy (identyfikator kontaktu `cid`):
//! `recipient` = `user,cid:<cid>`, `context` = `contacts,<własny numer>` ([`invite_contact`]).
//!
//! Dane z serwera są obce: pola przycinane, listy ograniczone, wpisy bez wymaganych pól
//! pomijane.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{HttpRequest, Token, Urls, clean, contacts, json, misc, number};

pub const EVENT_NEW: &str = "notifications/new";
pub const EVENT_LIST: &str = "notifications/list";
pub const EVENT_STATE: &str = "notifications/state";
pub const EVENT_INVITATIONS_NEW: &str = "invitations/new";
pub const EVENT_INVITATIONS_STATE: &str = "invitations/state-change";

const MAX_ITEMS: usize = 200;
const MAX_ID: usize = 128;
const MAX_FIELD: usize = 300;
const MAX_TEXT: usize = 2000;
const MAX_ARGS: usize = 32;
const MAX_BUTTONS: usize = 8;

/// Stan powiadomienia (kolejność jak w kliencie – zmiana tylko na dalszy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Released,
    Received,
    Viewed,
    Postponed,
    Read,
    Deleted,
    Expired,
}

impl State {
    pub fn code(self) -> &'static str {
        match self {
            Self::Released => "NS_RELEASED",
            Self::Received => "NS_RECEIVED",
            Self::Viewed => "NS_VIEWED",
            Self::Postponed => "NS_POSTPONED",
            Self::Read => "NS_READ",
            Self::Deleted => "NS_DELETED",
            Self::Expired => "NS_EXPIRED",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Released,
            Self::Received,
            Self::Viewed,
            Self::Postponed,
            Self::Read,
            Self::Deleted,
            Self::Expired,
        ]
        .into_iter()
        .find(|v| v.code() == s)
    }

    /// Czy przejście na `next` jest dozwolone (tylko naprzód).
    pub fn can_become(self, next: State) -> bool {
        next > self
    }

    /// Powiadomienie do pokazania (przed przeczytaniem).
    pub fn is_active(self) -> bool {
        self < State::Read
    }

    /// Nowe – jeszcze nie odłożone (liczone jako nieprzeczytane).
    pub fn is_unread(self) -> bool {
        self < State::Postponed
    }
}

/// Stan zaproszenia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvitationStatus {
    Waiting,
    Hidden,
    Accepted,
    Rejected,
    Cancelled,
    Deleted,
}

impl InvitationStatus {
    pub fn code(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Hidden => "hidden",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
            Self::Deleted => "deleted",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::Waiting,
            Self::Hidden,
            Self::Accepted,
            Self::Rejected,
            Self::Cancelled,
            Self::Deleted,
        ]
        .into_iter()
        .find(|v| v.code() == s)
    }
}

/// Akcja powiadomienia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    HandleInvitation,
    Open,
    Unknown,
}

/// Cel akcji `open`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Contacts,
    ContactCard,
    Chat,
    Unknown,
}

/// Podtyp powiadomienia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subtype {
    /// Zaproszenie do znajomych (`invitations/contacts`).
    ContactInvitation,
    /// Kontakt dodał nas (`babilon/hugga/added`).
    Added,
    Unknown,
}

/// Powiadomienie GG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub id: String,
    /// Czasy w ms od 1970.
    pub release_at: u64,
    pub expires_at: u64,
    pub subtype: Subtype,
    pub target: Target,
    pub action: Action,
    pub state: State,
    /// Szablon treści (`notificationsTemplatesUrl`).
    pub template: String,
    /// Numer nadawcy, gdy jest.
    pub sender: Option<u32>,
    /// Argumenty szablonu (wartości tekstem).
    pub args: BTreeMap<String, String>,
    /// Całe powiadomienie z serwera – z niego szablon czyta pola tekstowe.
    pub raw: Value,
}

impl Notification {
    pub fn parse(v: &Value) -> Option<Self> {
        let id = clean(v.get("id"), MAX_ID, false);
        let state = State::parse(v.get("state")?.as_str()?)?;
        if id.is_empty() {
            return None;
        }
        let ms = |k| number(v.get(k)?).map(|s| s.saturating_mul(1000));
        let subtype = match v.get("subtype").and_then(Value::as_str) {
            Some("invitations/contacts") => Subtype::ContactInvitation,
            Some("babilon/hugga/added") => Subtype::Added,
            _ => Subtype::Unknown,
        };
        let target = match v.get("target").and_then(Value::as_str) {
            Some("contacts") => Target::Contacts,
            Some("contact-card") => Target::ContactCard,
            Some("chat") => Target::Chat,
            _ => Target::Unknown,
        };
        let action = match v.get("action").and_then(Value::as_str) {
            Some("handle_invitation") => Action::HandleInvitation,
            Some("open") => Action::Open,
            _ => Action::Unknown,
        };
        let sender = v
            .get("sender")
            .and_then(|s| s.get("id"))
            .and_then(number)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0);
        let mut args = BTreeMap::new();
        if let Some(Value::Object(m)) = v.get("args") {
            for (k, a) in m.iter().take(MAX_ARGS) {
                let text = match a {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => continue,
                };
                let k: String = k.chars().filter(|c| !c.is_control()).take(64).collect();
                let s = clean(Some(&Value::String(text)), MAX_FIELD, false);
                args.insert(k, s);
            }
        }
        Some(Self {
            id,
            release_at: ms("releaseAt").unwrap_or(0),
            expires_at: ms("expiresAt").unwrap_or(0),
            subtype,
            target,
            action,
            state,
            template: clean(v.get("template"), MAX_FIELD, false),
            sender,
            args,
            raw: v.clone(),
        })
    }

    /// Identyfikator zaproszenia (powiadomienie `handle_invitation`).
    pub fn invitation_id(&self) -> Option<&str> {
        (self.action == Action::HandleInvitation)
            .then(|| self.args.get("invitationId"))
            .flatten()
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
}

/// Pole szablonu (`fields.<nazwa>.type`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    /// `text`: wartość z powiadomienia (`textField` – `klucz` albo `obiekt.klucz`), najwyżej
    /// `wordsLimit` słów (0 – bez limitu).
    Text {
        object: Option<String>,
        key: String,
        words_limit: usize,
    },
    /// `user`: nazwa nadawcy – z listy kontaktów, inaczej `args[nick]`, inaczej numer.
    User {
        nick: String,
    },
    /// `dict`: etykieta ze słownika `dict_id` dla `args[id]` (słownik co najmniej w wersji
    /// `min_version`); bez niej klient powiadomienia nie pokazuje.
    Dict {
        dict_id: String,
        id: String,
        min_version: i64,
    },
    Unknown,
}

/// Szablon treści powiadomienia (`notificationsTemplatesUrl`): tekst `body.pl[0].template.plain`
/// z polami `%nazwa.N%` i ikona `fields.icon.id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// Kawałki tekstu przeplatane polami: `parts.len() == fields.len() + 1`.
    pub parts: Vec<String>,
    pub fields: Vec<Field>,
    pub icon: Option<String>,
}

/// Część po kropce (`obiekt.klucz` → `klucz`), jak w kliencie.
fn after_dot(s: &str) -> String {
    s.split('.').nth(1).unwrap_or(s).to_owned()
}

impl Template {
    fn parse(v: &Value) -> Option<Self> {
        let fields_def = v.get("fields")?;
        let plain = v
            .get("body")?
            .get("pl")?
            .get(0)?
            .get("template")?
            .get("plain")?
            .as_str()?;
        let plain: String = plain.chars().take(MAX_TEXT).collect();
        let mut parts = Vec::new();
        let mut fields = Vec::new();
        let mut rest = plain.as_str();
        let mut current = String::new();
        // Pole: `%` + nazwa (bez białych znaków) + dowolny znak + cyfry + `%`.
        while let Some(start) = rest.find('%') {
            let after = &rest[start + 1..];
            let token = after
                .find(|c: char| c == '%' || c.is_whitespace())
                .filter(|&e| after[e..].starts_with('%'))
                .map(|e| &after[..e]);
            let name = token.and_then(|t| {
                let digits = t.len() - t.trim_end_matches(|c: char| c.is_ascii_digit()).len();
                let head = &t[..t.len() - digits];
                let mut chars = head.chars();
                chars.next_back()?;
                let name = chars.as_str();
                (digits > 0 && !name.is_empty()).then_some(name)
            });
            match (token, name) {
                (Some(t), Some(name)) if fields.len() < MAX_ARGS => {
                    current.push_str(&rest[..start]);
                    parts.push(std::mem::take(&mut current));
                    fields.push(Field::parse(fields_def.get(name)));
                    rest = &after[t.len() + 1..];
                }
                _ => {
                    current.push_str(&rest[..=start]);
                    rest = after;
                }
            }
        }
        current.push_str(rest);
        parts.push(current);
        Some(Self {
            parts,
            fields,
            icon: fields_def
                .get("icon")
                .and_then(|i| i.get("id"))
                .map(|i| clean(Some(i), MAX_ID, false)),
        })
    }

    /// Treść powiadomienia; `None`, gdy pole słownikowe nie ma wartości (klient wtedy
    /// powiadomienia nie pokazuje).
    pub fn render(&self, n: &Notification, lookup: &impl Lookup) -> Option<String> {
        let mut out = self.parts[0].clone();
        for (f, part) in self.fields.iter().zip(&self.parts[1..]) {
            let value = match f {
                Field::Text {
                    object,
                    key,
                    words_limit,
                } => {
                    let src = match object {
                        Some(o) => n.raw.get(o)?,
                        None => &n.raw,
                    };
                    let v = match src.get(key)? {
                        Value::String(s) => s.clone(),
                        Value::Number(x) => x.to_string(),
                        _ => return None,
                    };
                    let words: Vec<&str> = v.split_whitespace().collect();
                    if *words_limit > 0 && words.len() > *words_limit {
                        words[..*words_limit].join(" ")
                    } else {
                        v
                    }
                }
                Field::User { nick } => match n.sender {
                    Some(uin) => lookup
                        .contact_name(uin)
                        .or_else(|| n.args.get(nick).cloned())
                        .unwrap_or_else(|| uin.to_string()),
                    None => n.args.get(nick).cloned().unwrap_or_default(),
                },
                Field::Dict {
                    dict_id,
                    id,
                    min_version,
                } => {
                    let id: i64 = n.args.get(id)?.parse().ok()?;
                    lookup
                        .dictionary(dict_id, id, *min_version)
                        .filter(|s| !s.is_empty())?
                }
                Field::Unknown => String::new(),
            };
            out.push_str(&clean(Some(&Value::String(value)), MAX_TEXT, true));
            out.push_str(part);
        }
        Some(out)
    }
}

impl Field {
    fn parse(v: Option<&Value>) -> Self {
        let Some(v) = v else { return Self::Unknown };
        let s = |k: &str| v.get(k).and_then(Value::as_str);
        match s("type") {
            Some("text") => match s("textField") {
                Some(tf) => {
                    let mut it = tf.split('.');
                    let (object, key) = match (it.next(), it.next(), it.next()) {
                        (Some(o), Some(k), None) => (Some(o.to_owned()), k.to_owned()),
                        _ => (None, tf.to_owned()),
                    };
                    Self::Text {
                        object,
                        key,
                        words_limit: v
                            .get("wordsLimit")
                            .and_then(Value::as_u64)
                            .map_or(0, |n| n.min(1000) as usize),
                    }
                }
                None => Self::Unknown,
            },
            Some("user") => match s("nickField") {
                Some(nf) => Self::User {
                    nick: after_dot(nf),
                },
                None => Self::Unknown,
            },
            Some("dict") => match (s("idField"), s("dictId")) {
                (Some(idf), Some(d)) => Self::Dict {
                    dict_id: d.chars().take(MAX_ID).collect(),
                    id: after_dot(idf),
                    min_version: v.get("minVersion").and_then(Value::as_i64).unwrap_or(0),
                },
                _ => Self::Unknown,
            },
            _ => Self::Unknown,
        }
    }
}

/// Dane programu potrzebne do treści powiadomień.
pub trait Lookup {
    /// Nazwa kontaktu z listy.
    fn contact_name(&self, uin: u32) -> Option<String>;
    /// Etykieta wpisu słownika (słownik w wersji co najmniej `min_version`; inaczej program
    /// pobiera go od nowa – [`misc::dictionary`], [`parse_dictionary`]).
    fn dictionary(&self, dict_id: &str, id: i64, min_version: i64) -> Option<String>;
}

/// Szablony z odpowiedzi `notificationsTemplatesUrl` (`templates` – także w `result`).
pub fn parse_templates(body: &[u8]) -> Option<BTreeMap<String, Template>> {
    let v = json(body)?;
    let t = v
        .get("templates")
        .or_else(|| v.get("result").and_then(|r| r.get("templates")))?
        .as_object()?;
    Some(
        t.iter()
            .take(MAX_ITEMS)
            .filter_map(|(k, v)| Some((k.chars().take(MAX_ID).collect(), Template::parse(v)?)))
            .collect(),
    )
}

/// Słownik (`dictionariesUrl`): `result.version`, `result.items[]` (`id`, `label`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dictionary {
    pub version: i64,
    pub labels: BTreeMap<i64, String>,
}

pub fn parse_dictionary(body: &[u8]) -> Option<Dictionary> {
    let r = json(body)?.get("result")?.clone();
    let items = r.get("items")?.as_array()?;
    Some(Dictionary {
        version: r.get("version").and_then(Value::as_i64).unwrap_or(0),
        labels: items
            .iter()
            .take(10_000)
            .filter_map(|i| {
                Some((
                    i.get("id")?.as_i64()?,
                    clean(i.get("label"), MAX_FIELD, false),
                ))
            })
            .collect(),
    })
}

/// Przycisk zaproszenia: stan, na który przechodzi, i dodatkowy kod dla serwera.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub id: i64,
    pub label: String,
    pub status: InvitationStatus,
    pub additional_status: Option<i32>,
}

/// Zaproszenie odebrane (`result.invitations[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invitation {
    pub id: String,
    pub sender: u64,
    pub sender_label: String,
    pub status: InvitationStatus,
    /// ms od 1970.
    pub expires_at: u64,
    pub message: String,
    pub user_message: Option<String>,
    pub buttons: Vec<Button>,
}

impl Invitation {
    fn parse(v: &Value) -> Option<Self> {
        let id = clean(v.get("id"), MAX_ID, false);
        let sender = v.get("sender")?;
        let body = v.get("body");
        let buttons = body
            .and_then(|b| b.get("buttons"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .take(MAX_BUTTONS)
                    .filter_map(|b| {
                        let p = b.get("params")?;
                        Some(Button {
                            id: b.get("id")?.as_i64()?,
                            label: clean(b.get("label"), MAX_FIELD, false),
                            status: InvitationStatus::parse(p.get("status")?.as_str()?)?,
                            additional_status: p
                                .get("additionalStatus")
                                .and_then(Value::as_i64)
                                .and_then(|n| i32::try_from(n).ok()),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        (!id.is_empty()).then_some(())?;
        Some(Self {
            id,
            sender: number(sender.get("id")?)?,
            sender_label: clean(sender.get("label"), MAX_FIELD, false),
            status: InvitationStatus::parse(v.get("status")?.as_str()?)?,
            expires_at: number(v.get("expirationDate")?)
                .unwrap_or(0)
                .saturating_mul(1000),
            message: clean(body.and_then(|b| b.get("message")), MAX_TEXT, true),
            user_message: body
                .and_then(|b| b.get("userMsg"))
                .map(|m| clean(Some(m), MAX_TEXT, true)),
            buttons,
        })
    }

    /// `additionalStatus` przycisku przechodzącego na `status`.
    pub fn additional_status(&self, status: InvitationStatus) -> Option<i32> {
        self.buttons
            .iter()
            .find(|b| b.status == status)
            .and_then(|b| b.additional_status)
    }
}

/// Zaproszenie wysłane przez nas (`invitations/new`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentInvitation {
    pub id: String,
    pub recipient: u64,
    pub recipient_label: String,
    pub status: InvitationStatus,
    pub expires_at: u64,
}

impl SentInvitation {
    fn parse(v: &Value) -> Option<Self> {
        let id = clean(v.get("id"), MAX_ID, false);
        let r = v.get("recipient")?;
        (!id.is_empty()).then_some(())?;
        Some(Self {
            id,
            recipient: number(r.get("id")?)?,
            recipient_label: clean(r.get("label"), MAX_FIELD, false),
            status: InvitationStatus::parse(v.get("status")?.as_str()?)?,
            expires_at: v
                .get("expirationDate")
                .and_then(number)
                .unwrap_or(0)
                .saturating_mul(1000),
        })
    }
}

/// Zdarzenie sesji o powiadomieniach i zaproszeniach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    /// Nowe powiadomienia.
    New(Vec<Notification>),
    /// Pełna lista (program dopisuje nieznane).
    List(Vec<Notification>),
    /// Stany zmienione w innej sesji.
    States(Vec<(String, State)>),
    /// Nasze nowe zaproszenia.
    InvitationsSent(Vec<SentInvitation>),
    /// Zmiana stanu zaproszeń.
    InvitationStates(Vec<(String, InvitationStatus)>),
}

fn items(data: &str) -> Option<Vec<Value>> {
    let v = json(data.as_bytes())?;
    let a = v.get("items")?.as_array()?;
    Some(a.iter().take(MAX_ITEMS).cloned().collect())
}

/// Odczyt zdarzenia sesji (`SrvEvent.generic_type`, `SrvEvent.data`). Inny typ – `None`.
pub fn parse_event(event_type: &str, data: &str) -> Option<Update> {
    let it = || items(data);
    Some(match event_type {
        EVENT_NEW => Update::New(it()?.iter().filter_map(Notification::parse).collect()),
        EVENT_LIST => Update::List(it()?.iter().filter_map(Notification::parse).collect()),
        EVENT_STATE => Update::States(
            it()?
                .iter()
                .filter_map(|v| {
                    let id = clean(v.get("id"), MAX_ID, false);
                    let s = State::parse(v.get("state")?.as_str()?)?;
                    (!id.is_empty()).then_some((id, s))
                })
                .collect(),
        ),
        EVENT_INVITATIONS_NEW => {
            Update::InvitationsSent(it()?.iter().filter_map(SentInvitation::parse).collect())
        }
        EVENT_INVITATIONS_STATE => Update::InvitationStates(
            it()?
                .iter()
                .filter_map(|v| {
                    let id = clean(v.get("id"), MAX_ID, false);
                    let s = InvitationStatus::parse(v.get("status")?.as_str()?)?;
                    (!id.is_empty()).then_some((id, s))
                })
                .collect(),
        ),
        _ => return None,
    })
}

/// Odpowiedź `GET` zaproszenia albo `POST /invitations.json`: `result.invitations[]`.
pub fn parse_invitations(body: &[u8]) -> Option<Vec<Invitation>> {
    let v = json(body)?;
    let a = v.get("result")?.get("invitations")?.as_array()?;
    Some(
        a.iter()
            .take(MAX_ITEMS)
            .filter_map(Invitation::parse)
            .collect(),
    )
}

/// Zmiana stanu powiadomienia – tylko naprzód (inaczej `None`, jak w kliencie).
pub fn set_state(
    urls: &Urls,
    token: &Token,
    uin: u32,
    n: &Notification,
    state: State,
) -> Option<HttpRequest> {
    n.state.can_become(state).then_some(())?;
    misc::notification_state(urls, token, uin, &n.id, state.code())
}

/// Odznaczenie powiadomienia jako przeczytanego (`NS_READ`).
pub fn mark_read(urls: &Urls, token: &Token, uin: u32, n: &Notification) -> Option<HttpRequest> {
    set_state(urls, token, uin, n, State::Read)
}

/// Odłożenie wszystkich aktywnych (klient: wyczyszczenie powiadomień z paska) – `NS_POSTPONED`.
pub fn postpone_all(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &[Notification],
) -> Vec<HttpRequest> {
    list.iter()
        .filter_map(|n| set_state(urls, token, uin, n, State::Postponed))
        .collect()
}

/// Przyjęcie zaproszenia do znajomych: klient GG zaproszenia nie zmienia, tylko dodaje nadawcę
/// do listy kontaktów ([`super::contact_list::add_contact`]) i ustawia `NS_READ`.
pub fn accept(urls: &Urls, token: &Token, uin: u32, n: &Notification) -> Option<HttpRequest> {
    mark_read(urls, token, uin, n)
}

fn answer(
    urls: &Urls,
    token: &Token,
    uin: u32,
    n: &Notification,
    invitation: Option<&Invitation>,
    status: InvitationStatus,
) -> Vec<HttpRequest> {
    let mut out = Vec::new();
    if let Some(id) = n.invitation_id() {
        let additional = invitation.and_then(|i| i.additional_status(status));
        if invitation.is_none_or(|i| i.status != status) {
            out.extend(contacts::invitation_status(
                urls,
                token,
                u64::from(uin),
                id,
                status.code(),
                additional,
            ));
        }
    }
    out.extend(set_state(urls, token, uin, n, State::Deleted));
    out
}

/// Odrzucenie zaproszenia: `rejected` (z kodem przycisku, gdy znamy zaproszenie) i `NS_DELETED`.
pub fn reject(
    urls: &Urls,
    token: &Token,
    uin: u32,
    n: &Notification,
    invitation: Option<&Invitation>,
) -> Vec<HttpRequest> {
    answer(urls, token, uin, n, invitation, InvitationStatus::Rejected)
}

/// Ukrycie zaproszenia: `hidden` i `NS_DELETED`.
pub fn hide(
    urls: &Urls,
    token: &Token,
    uin: u32,
    n: &Notification,
    invitation: Option<&Invitation>,
) -> Vec<HttpRequest> {
    answer(urls, token, uin, n, invitation, InvitationStatus::Hidden)
}

/// Szczegóły zaproszenia z powiadomienia.
pub fn invitation(urls: &Urls, token: &Token, uin: u32, n: &Notification) -> Option<HttpRequest> {
    contacts::get_invitation(urls, token, uin, n.invitation_id()?)
}

/// Zaproszenie do znajomych dla kontaktu z listy (`cid` – identyfikator kontaktu z listy HTTP).
pub fn invite_contact(urls: &Urls, token: &Token, own_uin: u32, cid: u32) -> Option<HttpRequest> {
    (cid > 0).then_some(())?;
    contacts::invite(
        urls,
        token,
        &format!("user,cid:{cid}"),
        &format!("contacts,{own_uin}"),
    )
}

/// Anulowanie wysłanego zaproszenia (`cancelled`) z numerem w ścieżce podanym wprost.
/// Klient GG w ścieżce zaproszenia wysłanego stawia numer **odbiorcy** (`recipient.id`),
/// a własny tylko przy zaproszeniu odebranym – zob. [`cancel_sent`].
pub fn cancel_invitation(
    urls: &Urls,
    token: &Token,
    own_uin: u32,
    id: &str,
) -> Option<HttpRequest> {
    (!id.is_empty()).then_some(())?;
    contacts::invitation_status(
        urls,
        token,
        u64::from(own_uin),
        id,
        InvitationStatus::Cancelled.code(),
        None,
    )
}

/// Anulowanie wysłanego zaproszenia jak w kliencie GG: `PUT /invitations/user,<odbiorca>/id,<id>`
/// ze `status=cancelled`. Odpowiedź – tylko powodzenie (2xx) albo nie; kodów błędu klient nie czyta.
pub fn cancel_sent(urls: &Urls, token: &Token, inv: &SentInvitation) -> Option<HttpRequest> {
    (!inv.id.is_empty() && inv.recipient != 0).then_some(())?;
    contacts::invitation_status(
        urls,
        token,
        inv.recipient,
        &inv.id,
        InvitationStatus::Cancelled.code(),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(state: &str) -> Value {
        serde_json::json!({
            "id": "n1", "releaseAt": 10, "expiresAt": 20, "subtype": "invitations/contacts",
            "target": "contacts", "action": "handle_invitation", "state": state,
            "template": "inv", "sender": {"id": 55}, "args": {"invitationId": "i9", "cid": 3}
        })
    }

    fn setup() -> (Urls, Token) {
        (Urls::default(), Token::new("t").unwrap())
    }

    #[test]
    fn parses_notification_and_event() {
        let n = Notification::parse(&note("NS_RECEIVED")).unwrap();
        assert_eq!(n.release_at, 10_000);
        assert_eq!(n.sender, Some(55));
        assert_eq!(n.subtype, Subtype::ContactInvitation);
        assert_eq!(n.invitation_id(), Some("i9"));
        assert_eq!(n.args["cid"], "3");
        assert!(n.state.is_unread());
        let data = serde_json::json!({"items": [note("NS_RELEASED"), {"id": "bad"}]}).to_string();
        let Some(Update::New(list)) = parse_event(EVENT_NEW, &data) else {
            panic!()
        };
        assert_eq!(list.len(), 1);
        let st = r#"{"items":[{"id":"n1","state":"NS_READ"},{"id":"x","state":"??"}]}"#;
        assert_eq!(
            parse_event(EVENT_STATE, st),
            Some(Update::States(vec![("n1".into(), State::Read)]))
        );
        let inv = r#"{"items":[{"id":"a","status":"accepted"}]}"#;
        assert_eq!(
            parse_event(EVENT_INVITATIONS_STATE, inv),
            Some(Update::InvitationStates(vec![(
                "a".into(),
                InvitationStatus::Accepted
            )]))
        );
        assert!(parse_event("vegas/roulette_result", "{}").is_none());
        assert!(parse_event(EVENT_NEW, "nie json").is_none());
    }

    struct L;
    impl Lookup for L {
        fn contact_name(&self, uin: u32) -> Option<String> {
            (uin == 55).then(|| "Ala z listy".into())
        }
        fn dictionary(&self, d: &str, id: i64, _: i64) -> Option<String> {
            (d == "cities" && id == 3).then(|| "Kraków".into())
        }
    }

    #[test]
    fn renders_template() {
        let body = serde_json::json!({"templates": {"inv": {
            "fields": {
                "user": {"type": "user", "idField": "args.uin", "nickField": "args.nick"},
                "city": {"type": "dict", "idField": "args.city", "dictId": "cities"},
                "msg": {"type": "text", "textField": "args.text", "wordsLimit": 2},
                "icon": {"id": "ikona"}
            },
            "body": {"pl": [{"template": {"plain": "%user.1% z %city.2% pisze: %msg.3% (100%)"}}]}
        }}});
        let t = parse_templates(body.to_string().as_bytes()).unwrap();
        let t = &t["inv"];
        assert_eq!(t.icon.as_deref(), Some("ikona"));
        let mut v = note("NS_RECEIVED");
        v["args"] = serde_json::json!({"city": 3, "text": "jeden dwa trzy", "nick": "ala1"});
        let n = Notification::parse(&v).unwrap();
        assert_eq!(
            t.render(&n, &L).as_deref(),
            Some("Ala z listy z Kraków pisze: jeden dwa (100%)")
        );
        v["sender"] = serde_json::json!({"id": 66});
        let n = Notification::parse(&v).unwrap();
        assert!(t.render(&n, &L).unwrap().starts_with("ala1 z"));
        v["args"]["city"] = serde_json::json!(4);
        assert!(t.render(&Notification::parse(&v).unwrap(), &L).is_none());
        let d = parse_dictionary(br#"{"result":{"version":2,"items":[{"id":3,"label":"X"}]}}"#)
            .unwrap();
        assert_eq!((d.version, d.labels[&3].as_str()), (2, "X"));
    }

    #[test]
    fn state_moves_forward_only() {
        let (u, t) = setup();
        let n = Notification::parse(&note("NS_READ")).unwrap();
        assert!(mark_read(&u, &t, 7, &n).is_none());
        let r = set_state(&u, &t, 7, &n, State::Deleted).unwrap();
        assert!(r.url.ends_with("/state/uin,7"));
        let n = Notification::parse(&note("NS_VIEWED")).unwrap();
        assert!(accept(&u, &t, 7, &n).is_some());
        assert_eq!(postpone_all(&u, &t, 7, &[n]).len(), 1);
    }

    #[test]
    fn reject_uses_button_code() {
        let (u, t) = setup();
        let body = serde_json::json!({"result": {"lastId": "x", "invitations": [{
            "id": "i9", "sender": {"id": 55, "label": "Ala"}, "expirationDate": 5,
            "createdAt": 1, "status": "waiting",
            "body": {"message": "Ala zaprasza", "buttons": [
                {"id": 1, "label": "Odrzuć", "params": {"status": "rejected", "additionalStatus": 4}},
                {"id": 2, "label": "Przyjmij", "params": {"status": "accepted"}}
            ]}
        }]}});
        let inv = parse_invitations(body.to_string().as_bytes()).unwrap();
        assert_eq!(inv[0].sender_label, "Ala");
        assert_eq!(
            inv[0].additional_status(InvitationStatus::Rejected),
            Some(4)
        );
        let n = Notification::parse(&note("NS_RECEIVED")).unwrap();
        let reqs = reject(&u, &t, 7, &n, Some(&inv[0]));
        assert_eq!(reqs.len(), 2);
        assert!(reqs[0].url.ends_with("/invitations/user,7/id,i9"));
        assert!(reqs[1].url.ends_with("/state/uin,7"));
        assert_eq!(hide(&u, &t, 7, &n, None).len(), 2);
        let i = invite_contact(&u, &t, 7, 3).unwrap();
        assert!(i.url.ends_with("/invitations.json"));
        assert!(invite_contact(&u, &t, 7, 0).is_none());
        assert!(cancel_invitation(&u, &t, 7, "i9").is_some());
        let mut sent = SentInvitation {
            id: "s1".into(),
            recipient: 42,
            recipient_label: String::new(),
            status: InvitationStatus::Waiting,
            expires_at: 0,
        };
        let c = cancel_sent(&u, &t, &sent).unwrap();
        assert!(c.url.ends_with("/invitations/user,42/id,s1"));
        sent.recipient = 0;
        assert!(cancel_sent(&u, &t, &sent).is_none());
    }
}
