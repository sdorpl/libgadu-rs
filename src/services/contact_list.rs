//! Model listy kontaktów z usługi `unicontacterUrl` – format JSON i przebieg jak w kliencie GG
//! na Androida 4.39.16.
//!
//! **Odczyt** (`GET`, [`super::contacts::get_list`]): `result` z polami `x-contactlist-version`,
//! `groups[]` (`gid`, `name`, `type`, `expanded`), `contacts[]` i `conferences[]` (`cid`,
//! `gids[]`, `attributes[]`: `aid`, `type`, `value`). Odpowiedź 200 to **pełny stan listy**:
//! klient usuwa u siebie zapisane kontakty, przynależności do grup i atrybuty, których w niej nie
//! ma, a niezapisany jeszcze kontakt łączy z kontaktem serwera o tym samym numerze GG
//! ([`ContactList::merge`]). 304 – bez zmian.
//!
//! **Zapis** (`POST`, [`Changes`]): `{"groups", "contacts", "conferences"}` – tylko zmienione
//! wpisy; grupa nowa ma `gid` −1, kontakt nowy – bez `cid`, atrybut nowy – `type` zamiast
//! `aid`. Odpowiedź ma te same tablice w tej samej kolejności: klient bierze z nich nadane `gid`,
//! `cid` i `aid` według pozycji ([`ContactList::apply_saved`]) i nową wersję.
//!
//! **Usunięcie** (`DELETE`, [`Removal`]): `{"gids": [], "contacts": [{"cid", "gids", "aids"}],
//! "conferences": […]}` – w `gids`/`aids` kontaktu grupy, z których go wypisujemy, i atrybuty do
//! usunięcia; usunięcie całego kontaktu – wszystkie jego grupy i atrybuty.
//!
//! **Konflikt wersji** (409 na `GET`): klient zeruje wersję i pobiera całą listę od nowa
//! ([`next_step`]). Kolejność synchronizacji: usunięcia, zmiany, pobranie.
//!
//! Grupy specjalne (typ `special`, zakładane przez klienta z kontem): 1 „Ignorowani”, 2 „Moje
//! kontakty”, 3 „Ulubione”, 4 „Boty” – przynależność do 1/3/4 to ignorowanie, ulubiony, bot.
//!
//! Atrybuty – nazwy jak w tabeli typów klienta ([`attr`]); flagi (`FlagFriend`, `NoArchive`,
//! `hasUnknownGGAccount`) mają wartości `"1"`/`"0"`. Nowy kontakt klient zapisuje z `GGNumber`
//! (gdy jest), `ShowName` (gdy jest), `FlagFriend` = 1 i `NoArchive` = 0; konferencję –
//! z `ConferenceID` (szesnastkowo w JSON) zamiast numeru i `FlagFriend`. Numer GG ≤ 0 albo
//! nieczytelny klient zapisuje jako 0, pustą nazwę pokazuje jako „Unknown”.
//!
//! Dane z serwera są obce: listy i pola ograniczone, wpisy bez wymaganych pól pomijane.

use serde_json::{Value, json};

use super::{HttpRequest, Reply, Token, Urls, clean, contacts, number};
use crate::messages::notify_type;

const MAX_CONTACTS: usize = 10_000;
const MAX_GROUPS: usize = 500;
const MAX_ATTRIBUTES: usize = 64;
const MAX_VALUE: usize = 1000;
const MAX_NAME: usize = 200;
const MAX_KIND: usize = 64;

/// Nazwy atrybutów kontaktu (tabela typów klienta GG, numery 1–23).
pub mod attr {
    pub const GG_NUMBER: &str = "GGNumber";
    pub const FIRST_NAME: &str = "FirstName";
    pub const LAST_NAME: &str = "LastName";
    pub const SHOW_NAME: &str = "ShowName";
    pub const MOBILE_PHONE: &str = "MobilePhone";
    pub const HOME_PHONE: &str = "HomePhone";
    pub const EMAIL: &str = "Email";
    pub const WWW: &str = "WwwAddress";
    pub const GENDER: &str = "Gender";
    pub const BIRTH: &str = "Birth";
    pub const CITY: &str = "City";
    pub const PROVINCE: &str = "Province";
    pub const USER_ACTIVATED_IN_MG: &str = "UserActivatedInMG";
    pub const FLAG_FRIEND: &str = "FlagFriend";
    pub const STATUS_SOUND_TYPE: &str = "StatusSoundType";
    pub const STATUS_SOUND_FILE: &str = "StatusSoundFilename";
    pub const MESSAGE_SOUND_TYPE: &str = "MessageSoundType";
    pub const MESSAGE_SOUND_FILE: &str = "MessageSoundFilename";
    pub const NICK_NAME: &str = "NickName";
    pub const AVATAR: &str = "Avatar";
    pub const NO_ARCHIVE: &str = "NoArchive";
    pub const UNKNOWN_GG_ACCOUNT: &str = "hasUnknownGGAccount";
    pub const CONFERENCE_ID: &str = "ConferenceID";
}

/// Grupy specjalne klienta GG.
pub mod group {
    pub const SPECIAL: &str = "special";
    pub const IGNORED: u32 = 1;
    pub const MY_CONTACTS: u32 = 2;
    pub const FAVORITE: u32 = 3;
    pub const BOTS: u32 = 4;
}

/// Odpowiedź usługi listy.
pub mod status {
    pub const OK: u16 = 200;
    pub const NOT_MODIFIED: u16 = 304;
    pub const CONFLICT: u16 = 409;
}

fn text(v: &Value, max: usize) -> Option<String> {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return None,
    };
    Some(clean(Some(&Value::String(s)), max, true))
}

fn id32(v: Option<&Value>) -> Option<u32> {
    v.and_then(number).and_then(|n| u32::try_from(n).ok())
}

/// Grupa kontaktów: `gid` nadany przez serwer (brak – nowa).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub gid: Option<u32>,
    pub name: String,
    pub kind: String,
    pub expanded: bool,
}

impl Group {
    /// Nowa grupa (typ – jak podany przez program; klient GG sam zakłada tylko grupy
    /// specjalne, więc typu grup użytkownika nie znamy).
    pub fn new(name: &str, kind: &str) -> Self {
        Self {
            gid: None,
            name: name.chars().take(MAX_NAME).collect(),
            kind: kind.chars().take(MAX_KIND).collect(),
            expanded: true,
        }
    }

    pub fn is_special(&self) -> bool {
        self.kind == group::SPECIAL
    }

    fn parse(g: &Value) -> Option<Self> {
        Some(Self {
            gid: Some(id32(g.get("gid"))?),
            name: g
                .get("name")
                .and_then(|n| text(n, MAX_NAME))
                .unwrap_or_default(),
            kind: g
                .get("type")
                .and_then(|t| text(t, MAX_KIND))
                .unwrap_or_default(),
            expanded: match g.get("expanded") {
                Some(Value::Bool(b)) => *b,
                Some(v) => number(v).unwrap_or(0) != 0,
                None => false,
            },
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "gid": self.gid.map_or(-1, i64::from),
            "name": self.name,
            "type": self.kind,
            "expanded": self.expanded,
        })
    }
}

/// Atrybut kontaktu: `aid` – nadany przez serwer (brak – nowy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute {
    pub aid: Option<u64>,
    pub kind: Option<String>,
    pub value: String,
}

/// Kontakt albo konferencja z listy: `cid` – nadany przez serwer (brak – nowy).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contact {
    pub cid: Option<u32>,
    pub gids: Vec<u32>,
    pub attributes: Vec<Attribute>,
}

impl Contact {
    fn with_name(show_name: &str, gids: &[u32]) -> Self {
        let mut c = Self {
            cid: None,
            gids: gids.to_vec(),
            attributes: Vec::new(),
        };
        if !show_name.is_empty() {
            c.set(attr::SHOW_NAME, show_name);
        }
        c
    }

    /// Nowy kontakt GG – jak klient: numer, nazwa, `FlagFriend` = 1, `NoArchive` = 0.
    pub fn new_gg(uin: u32, show_name: &str, gids: &[u32]) -> Self {
        let mut c = Self::with_name(show_name, gids);
        if uin > 0 {
            c.set(attr::GG_NUMBER, &uin.to_string());
        }
        c.set_flag(attr::FLAG_FRIEND, true);
        c.set_flag(attr::NO_ARCHIVE, false);
        c
    }

    /// Kontakt bez numeru GG (np. tylko telefon) – nazwa i telefon komórkowy.
    pub fn new_phone(show_name: &str, phone: &str, gids: &[u32]) -> Self {
        let mut c = Self::new_gg(0, show_name, gids);
        let phone: String = phone
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == '+')
            .take(32)
            .collect();
        if !phone.is_empty() {
            c.set(attr::MOBILE_PHONE, &phone);
        }
        c
    }

    /// Konferencja na liście – identyfikator (w JSON szesnastkowo), nazwa, `NoArchive` = 0.
    pub fn new_conference(id: u64, show_name: &str, gids: &[u32]) -> Self {
        let mut c = Self::with_name(show_name, gids);
        c.set(attr::CONFERENCE_ID, &format!("{id:x}"));
        c.set_flag(attr::NO_ARCHIVE, false);
        c
    }

    /// Wartość atrybutu.
    pub fn get(&self, kind: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| a.kind.as_deref() == Some(kind))
            .map(|a| a.value.as_str())
    }

    /// Ustawienie atrybutu (zmiana istniejącego zachowuje `aid`).
    pub fn set(&mut self, kind: &str, value: &str) {
        let value: String = value.chars().take(MAX_VALUE).collect();
        if let Some(a) = self
            .attributes
            .iter_mut()
            .find(|a| a.kind.as_deref() == Some(kind))
        {
            a.value = value;
        } else if self.attributes.len() < MAX_ATTRIBUTES {
            self.attributes.push(Attribute {
                aid: None,
                kind: Some(kind.chars().take(MAX_KIND).collect()),
                value,
            });
        }
    }

    /// Flaga `"1"`/`"0"`.
    pub fn set_flag(&mut self, kind: &str, on: bool) {
        self.set(kind, if on { "1" } else { "0" });
    }

    pub fn flag(&self, kind: &str) -> bool {
        matches!(self.get(kind).map(str::trim), Some("1" | "true"))
    }

    /// Nazwa (pusta – `None`; klient pokazuje wtedy „Unknown”).
    pub fn show_name(&self) -> Option<&str> {
        self.get(attr::SHOW_NAME).filter(|s| !s.trim().is_empty())
    }

    /// Numer GG (> 0).
    pub fn uin(&self) -> Option<u32> {
        self.get(attr::GG_NUMBER)?
            .trim()
            .parse()
            .ok()
            .filter(|n| *n > 0)
    }

    pub fn is_friend(&self) -> bool {
        self.flag(attr::FLAG_FRIEND)
    }

    pub fn no_archive(&self) -> bool {
        self.flag(attr::NO_ARCHIVE)
    }

    pub fn has_unknown_gg_account(&self) -> bool {
        self.flag(attr::UNKNOWN_GG_ACCOUNT)
    }

    pub fn phone(&self) -> Option<&str> {
        self.get(attr::MOBILE_PHONE)
            .or_else(|| self.get(attr::HOME_PHONE))
            .filter(|s| !s.is_empty())
    }

    /// Identyfikator konferencji (zapisany szesnastkowo).
    pub fn conference_id(&self) -> Option<u64> {
        u64::from_str_radix(self.get(attr::CONFERENCE_ID)?.trim(), 16).ok()
    }

    pub fn is_conference(&self) -> bool {
        self.conference_id().is_some()
    }

    pub fn in_group(&self, gid: u32) -> bool {
        self.gids.contains(&gid)
    }

    pub fn is_ignored(&self) -> bool {
        self.in_group(group::IGNORED)
    }

    pub fn is_favorite(&self) -> bool {
        self.in_group(group::FAVORITE)
    }

    pub fn is_bot(&self) -> bool {
        self.in_group(group::BOTS)
    }

    /// Dopisanie do grupy (zapis – [`Changes`]).
    pub fn add_to_group(&mut self, gid: u32) {
        if !self.gids.contains(&gid) && self.gids.len() < MAX_GROUPS {
            self.gids.push(gid);
        }
    }

    /// Tożsamość niezapisanego wpisu: numer GG albo konferencja.
    fn same_entry(&self, other: &Contact) -> bool {
        match (self.uin(), other.uin()) {
            (Some(a), Some(b)) => a == b,
            _ => self.conference_id().is_some() && self.conference_id() == other.conference_id(),
        }
    }

    fn parse(v: &Value) -> Option<Self> {
        let cid = id32(v.get("cid"))?;
        let gids = v
            .get("gids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .take(MAX_GROUPS)
                    .filter_map(|g| id32(Some(g)))
                    .collect()
            })
            .unwrap_or_default();
        let attributes = v
            .get("attributes")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .take(MAX_ATTRIBUTES)
                    .filter_map(|a| {
                        let kind = a.get("type").and_then(|t| text(t, MAX_KIND));
                        let mut value = text(a.get("value")?, MAX_VALUE)?.trim().to_owned();
                        // Jak klient: numer GG ≤ 0 albo nieczytelny – 0.
                        if kind.as_deref() == Some(attr::GG_NUMBER)
                            && value.parse::<u32>().ok().filter(|n| *n > 0).is_none()
                        {
                            value = "0".into();
                        }
                        Some(Attribute {
                            aid: a.get("aid").and_then(number),
                            kind,
                            value,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            cid: Some(cid),
            gids,
            attributes,
        })
    }

    fn to_json(&self) -> Value {
        let mut o = json!({
            "gids": self.gids,
            "attributes": self.attributes.iter().map(|a| {
                let mut o = json!({ "value": a.value });
                match (a.aid, &a.kind) {
                    (Some(aid), _) => o["aid"] = json!(aid),
                    (None, Some(k)) => o["type"] = json!(k),
                    (None, None) => {}
                }
                o
            }).collect::<Vec<_>>(),
        });
        if let Some(cid) = self.cid {
            o["cid"] = json!(cid);
        }
        o
    }
}

/// Najwięcej wpisów listy (kontakty i konferencje razem), przy których klient GG jeszcze dodaje
/// nowy; przy większej liczbie odmawia („za dużo kontaktów na liście”) – [`ContactList::is_full`].
pub const MAX_ENTRIES: usize = 9990;

/// Lista kontaktów z wersją.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactList {
    pub version: u32,
    pub groups: Vec<Group>,
    pub contacts: Vec<Contact>,
    pub conferences: Vec<Contact>,
}

fn keep_unsaved(local: &mut Vec<Contact>, server: Vec<Contact>) {
    let unsaved: Vec<Contact> = local
        .drain(..)
        .filter(|c| c.cid.is_none() && !server.iter().any(|s| s.same_entry(c)))
        .collect();
    *local = server;
    local.extend(unsaved);
}

fn store(list: &mut Vec<Contact>, saved: Vec<Contact>) {
    for c in saved {
        list.retain(|o| o.cid != c.cid && !(o.cid.is_none() && o.same_entry(&c)));
        list.push(c);
    }
}

fn bind(sent: &[Contact], reply: &[Value]) -> Option<Vec<Contact>> {
    sent.iter()
        .zip(reply)
        .map(|(c, r)| {
            let mut c = c.clone();
            if c.cid.is_none() {
                c.cid = Some(id32(r.get("cid"))?);
            }
            let ra = r.get("attributes").and_then(Value::as_array);
            for (i, a) in c.attributes.iter_mut().enumerate() {
                if a.aid.is_none() {
                    a.aid = Some(number(ra?.get(i)?.get("aid")?)?);
                }
            }
            Some(c)
        })
        .collect()
}

impl ContactList {
    /// Czy lista jest pełna – klient GG nie doda wtedy kontaktu ani konferencji
    /// (więcej niż [`MAX_ENTRIES`] wpisów).
    pub fn is_full(&self) -> bool {
        self.contacts.len() + self.conferences.len() > MAX_ENTRIES
    }

    /// Kontakt o numerze GG.
    pub fn by_uin(&self, uin: u32) -> Option<&Contact> {
        self.contacts.iter().find(|c| c.uin() == Some(uin))
    }

    pub fn by_cid(&self, cid: u32) -> Option<&Contact> {
        self.contacts
            .iter()
            .chain(&self.conferences)
            .find(|c| c.cid == Some(cid))
    }

    pub fn group(&self, gid: u32) -> Option<&Group> {
        self.groups.iter().find(|g| g.gid == Some(gid))
    }

    /// Osoby ignorowane (grupa [`group::IGNORED`]) – lista z ustawień prywatności klienta GG.
    pub fn ignored(&self) -> impl Iterator<Item = &Contact> {
        self.contacts.iter().filter(|c| c.is_ignored())
    }

    /// Lista do powiadomień o stanie ([`crate::Session::notify`]): numery GG z rodzajem
    /// kontaktu jak w kliencie GG – kontakt, przyjaciel (`FlagFriend`), ignorowany.
    pub fn notify_list(&self) -> Vec<(u32, u32)> {
        self.contacts
            .iter()
            .filter_map(|c| {
                let uin = c.uin().filter(|u| *u > 0)?;
                let t = notify_type::of(true, c.is_friend(), c.is_ignored(), false);
                Some((uin, u32::from(t)))
            })
            .collect()
    }

    /// Odpowiedź 200 na `GET` – pełny stan serwera: zapisane wpisy, których nie ma, znikają;
    /// niezapisane (bez `cid`) zostają, chyba że serwer ma już ten numer GG albo tę
    /// konferencję. Wersja – z odpowiedzi.
    pub fn merge(&mut self, server: ContactList) {
        self.version = server.version;
        let new_groups: Vec<Group> = self.groups.drain(..).filter(|g| g.gid.is_none()).collect();
        self.groups = server.groups;
        self.groups.extend(new_groups);
        keep_unsaved(&mut self.contacts, server.contacts);
        keep_unsaved(&mut self.conferences, server.conferences);
    }

    /// Odpowiedź 200 na `POST` zmian `sent`: nadane `gid`/`cid`/`aid` według pozycji (jak
    /// klient), zapisane wpisy w liście, nowa wersja. `None` – odpowiedź nieczytelna albo
    /// niezgodna z wysłanymi zmianami (wtedy należy pobrać listę od nowa).
    pub fn apply_saved(&mut self, sent: &Changes, body: &[u8]) -> Option<()> {
        let v = super::json(body)?;
        let r = v.get("result")?;
        let version = id32(r.get("x-contactlist-version"))?;
        let arr = |k: &str| {
            r.get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let (rg, rc, rf) = (arr("groups"), arr("contacts"), arr("conferences"));
        if rg.len() < sent.groups.len()
            || rc.len() < sent.contacts.len()
            || rf.len() < sent.conferences.len()
        {
            return None;
        }
        let mut groups = sent.groups.clone();
        for (g, reply) in groups.iter_mut().zip(&rg) {
            if g.gid.is_none() {
                g.gid = Some(id32(reply.get("gid"))?);
            }
        }
        let contacts = bind(&sent.contacts, &rc)?;
        let conferences = bind(&sent.conferences, &rf)?;
        for g in groups {
            self.groups
                .retain(|o| !(o.gid.is_none() && o.name == g.name) && o.gid != g.gid);
            self.groups.push(g);
        }
        store(&mut self.contacts, contacts);
        store(&mut self.conferences, conferences);
        self.version = version;
        Some(())
    }

    /// Po udanym `DELETE`: wypisania z grup i usunięte atrybuty znikają, kontakt bez
    /// atrybutów – cały.
    pub fn apply_removed(&mut self, removed: &Removal, reply: &Reply) {
        if reply.status != status::OK {
            return;
        }
        if let Some(v) = super::json(&reply.body)
            .as_ref()
            .and_then(|v| v.get("result"))
            .and_then(|r| id32(r.get("x-contactlist-version")))
        {
            self.version = v;
        }
        for e in &removed.entries {
            for list in [&mut self.contacts, &mut self.conferences] {
                if let Some(c) = list.iter_mut().find(|c| c.cid == Some(e.cid)) {
                    c.gids.retain(|g| !e.gids.contains(g));
                    c.attributes
                        .retain(|a| a.aid.is_none_or(|aid| !e.aids.contains(&aid)));
                }
                list.retain(|c| c.cid != Some(e.cid) || !c.attributes.is_empty());
            }
        }
    }
}

fn contacts_of(v: &Value, key: &str) -> Vec<Contact> {
    v.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .take(MAX_CONTACTS)
                .filter_map(Contact::parse)
                .collect()
        })
        .unwrap_or_default()
}

/// Odczyt odpowiedzi `GET` (`result`).
pub fn parse(body: &[u8]) -> Option<ContactList> {
    let v = super::json(body)?;
    let r = v.get("result")?;
    let version = id32(r.get("x-contactlist-version"))?;
    let groups = r
        .get("groups")
        .and_then(Value::as_array)
        .map(|a| a.iter().take(MAX_GROUPS).filter_map(Group::parse).collect())
        .unwrap_or_default();
    Some(ContactList {
        version,
        groups,
        contacts: contacts_of(r, "contacts"),
        conferences: contacts_of(r, "conferences"),
    })
}

/// Zmiany do zapisu (`POST`): tylko zmienione albo nowe wpisy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub groups: Vec<Group>,
    pub contacts: Vec<Contact>,
    pub conferences: Vec<Contact>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty() && self.contacts.is_empty() && self.conferences.is_empty()
    }

    /// Kontakt albo konferencja (rozdzielane według `ConferenceID`).
    pub fn contact(mut self, c: Contact) -> Self {
        if c.is_conference() {
            self.conferences.push(c);
        } else {
            self.contacts.push(c);
        }
        self
    }

    pub fn group(mut self, g: Group) -> Self {
        self.groups.push(g);
        self
    }

    pub fn to_json(&self) -> Vec<u8> {
        json!({
            "groups": self.groups.iter().map(Group::to_json).collect::<Vec<_>>(),
            "contacts": self.contacts.iter().map(Contact::to_json).collect::<Vec<_>>(),
            "conferences": self.conferences.iter().map(Contact::to_json).collect::<Vec<_>>(),
        })
        .to_string()
        .into_bytes()
    }

    pub fn request(
        &self,
        urls: &Urls,
        token: &Token,
        uin: u32,
        version: u32,
    ) -> Option<HttpRequest> {
        (!self.is_empty()).then_some(())?;
        contacts::post_changes(urls, token, uin, version, self.to_json())
    }
}

/// Jeden wpis usunięcia: z kontaktu `cid` grupy `gids` i atrybuty `aids`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovalEntry {
    pub cid: u32,
    pub conference: bool,
    pub gids: Vec<u32>,
    pub aids: Vec<u64>,
}

/// Usunięcia (`DELETE`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removal {
    pub entries: Vec<RemovalEntry>,
}

impl Removal {
    /// Cały kontakt (zapisany): wszystkie jego grupy i atrybuty.
    pub fn contact(mut self, c: &Contact) -> Self {
        if let Some(cid) = c.cid {
            self.entries.push(RemovalEntry {
                cid,
                conference: c.is_conference(),
                gids: c.gids.clone(),
                aids: c.attributes.iter().filter_map(|a| a.aid).collect(),
            });
        }
        self
    }

    /// Wypisanie kontaktu z grupy.
    pub fn from_group(mut self, c: &Contact, gid: u32) -> Self {
        if let (Some(cid), true) = (c.cid, c.in_group(gid)) {
            self.entries.push(RemovalEntry {
                cid,
                conference: c.is_conference(),
                gids: vec![gid],
                aids: Vec::new(),
            });
        }
        self
    }

    /// Usunięcie atrybutu kontaktu.
    pub fn attribute(mut self, c: &Contact, kind: &str) -> Self {
        let aid = c
            .attributes
            .iter()
            .find(|a| a.kind.as_deref() == Some(kind))
            .and_then(|a| a.aid);
        if let (Some(cid), Some(aid)) = (c.cid, aid) {
            self.entries.push(RemovalEntry {
                cid,
                conference: c.is_conference(),
                gids: Vec::new(),
                aids: vec![aid],
            });
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn to_json(&self) -> Vec<u8> {
        let one = |e: &RemovalEntry| json!({"cid": e.cid, "gids": e.gids, "aids": e.aids});
        json!({
            "gids": [],
            "contacts": self.entries.iter().filter(|e| !e.conference).map(one).collect::<Vec<_>>(),
            "conferences": self.entries.iter().filter(|e| e.conference).map(one).collect::<Vec<_>>(),
        })
        .to_string()
        .into_bytes()
    }

    pub fn request(
        &self,
        urls: &Urls,
        token: &Token,
        uin: u32,
        version: u32,
    ) -> Option<HttpRequest> {
        (!self.is_empty()).then_some(())?;
        contacts::delete(urls, token, uin, version, self.to_json())
    }
}

/// Treść `POST` (zgodność): zmiany kontaktów i konferencji bez grup.
pub fn changes_json(contacts: &[Contact], conferences: &[Contact]) -> Vec<u8> {
    Changes {
        groups: Vec::new(),
        contacts: contacts.to_vec(),
        conferences: conferences.to_vec(),
    }
    .to_json()
}

/// Treść `DELETE` (zgodność): całe kontakty i konferencje.
pub fn delete_json(contacts: &[Contact], conferences: &[Contact]) -> Vec<u8> {
    let mut r = Removal::default();
    for c in contacts.iter().chain(conferences) {
        r = r.contact(c);
    }
    r.to_json()
}

/// Dodanie kontaktu GG do listy (np. po przyjęciu zaproszenia do znajomych).
pub fn add_contact(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &ContactList,
    contact_uin: u32,
    show_name: &str,
) -> Option<HttpRequest> {
    (contact_uin > 0 && contact_uin != uin && list.by_uin(contact_uin).is_none()).then_some(())?;
    Changes::default()
        .contact(Contact::new_gg(contact_uin, show_name, &[]))
        .request(urls, token, uin, list.version)
}

/// Usunięcie kontaktu GG z listy.
pub fn remove_contact(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &ContactList,
    contact_uin: u32,
) -> Option<HttpRequest> {
    Removal::default()
        .contact(list.by_uin(contact_uin)?)
        .request(urls, token, uin, list.version)
}

/// Nowa grupa.
pub fn create_group(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &ContactList,
    name: &str,
    kind: &str,
) -> Option<HttpRequest> {
    let name = name.trim();
    (!name.is_empty() && !list.groups.iter().any(|g| g.name == name)).then_some(())?;
    Changes::default()
        .group(Group::new(name, kind))
        .request(urls, token, uin, list.version)
}

/// Zmiana nazwy grupy (grup specjalnych – nie).
pub fn rename_group(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &ContactList,
    gid: u32,
    name: &str,
) -> Option<HttpRequest> {
    let mut g = list.group(gid)?.clone();
    let name = name.trim();
    (!g.is_special() && !name.is_empty()).then_some(())?;
    g.name = name.chars().take(MAX_NAME).collect();
    Changes::default()
        .group(g)
        .request(urls, token, uin, list.version)
}

/// Przypisanie kontaktu do grupy (np. ulubione – [`group::FAVORITE`]).
pub fn add_to_group(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &ContactList,
    cid: u32,
    gid: u32,
) -> Option<HttpRequest> {
    let mut c = list.by_cid(cid)?.clone();
    (list.group(gid).is_some() && !c.in_group(gid)).then_some(())?;
    c.add_to_group(gid);
    Changes::default()
        .contact(c)
        .request(urls, token, uin, list.version)
}

/// Ignorowanie kontaktu: dopisanie do grupy [`group::IGNORED`] (`POST`). W sesji – także
/// [`crate::Session::set_ignored`]. Numer spoza listy trzeba najpierw dodać ([`add_contact`]).
pub fn ignore(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &ContactList,
    cid: u32,
) -> Option<HttpRequest> {
    add_to_group(urls, token, uin, list, cid, group::IGNORED)
}

/// Koniec ignorowania: wypisanie z grupy [`group::IGNORED`] (`DELETE`).
pub fn unignore(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &ContactList,
    cid: u32,
) -> Option<HttpRequest> {
    let c = list.by_cid(cid)?;
    Removal::default()
        .from_group(c, group::IGNORED)
        .request(urls, token, uin, list.version)
}

/// Opróżnienie grupy: wypisanie z niej wszystkich kontaktów (`DELETE`). Klient GG samych grup
/// nie usuwa – w jego `DELETE` lista `gids` najwyższego poziomu jest zawsze pusta.
pub fn empty_group(
    urls: &Urls,
    token: &Token,
    uin: u32,
    list: &ContactList,
    gid: u32,
) -> Option<HttpRequest> {
    (!list.group(gid)?.is_special()).then_some(())?;
    let mut r = Removal::default();
    for c in list.contacts.iter().chain(&list.conferences) {
        r = r.from_group(c, gid);
    }
    r.request(urls, token, uin, list.version)
}

/// Co dalej po odpowiedzi usługi listy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 200 – przyjąć odpowiedź ([`ContactList::merge`] / [`ContactList::apply_saved`]).
    Apply,
    /// 304 – lista bez zmian.
    Unchanged,
    /// 409 – konflikt wersji: wyzerować wersję, pobrać listę od 0 ([`refetch`]), ponowić.
    Refetch,
    /// Inny błąd ([`error_message`]).
    Failed,
}

/// Przebieg jak w kliencie (409 → pobranie od nowa).
pub fn next_step(reply_status: u16) -> Step {
    match reply_status {
        status::OK => Step::Apply,
        status::NOT_MODIFIED => Step::Unchanged,
        status::CONFLICT => Step::Refetch,
        _ => Step::Failed,
    }
}

/// Pobranie całej listy od wersji 0 (po konflikcie).
pub fn refetch(urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
    contacts::get_list(urls, token, uin, 0, 0)
}

/// Komunikat błędu serwera (`result.mErrorMsg`).
pub fn error_message(body: &[u8]) -> Option<String> {
    let v = super::json(body)?;
    v.get("result")?
        .get("mErrorMsg")
        .map(|m| clean(Some(m), 300, false))
        .filter(|m| !m.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_list() {
        let mut l = ContactList {
            contacts: (1..=MAX_ENTRIES as u32)
                .map(|u| Contact::new_gg(u, "", &[]))
                .collect(),
            ..ContactList::default()
        };
        assert!(!l.is_full());
        l.conferences.push(Contact::new_conference(1, "", &[]));
        assert!(l.is_full());
    }

    fn sample() -> Vec<u8> {
        json!({"result": {
            "x-contactlist-version": 12,
            "groups": [
                {"gid": 2, "name": "Moje kontakty", "type": "special", "expanded": 1},
                {"gid": 7, "name": "Praca", "type": "x", "expanded": 0}
            ],
            "contacts": [
                {"cid": 5, "gids": [2, 3], "attributes": [
                    {"aid": 50, "type": "GGNumber", "value": " 1234 "},
                    {"aid": 51, "type": "ShowName", "value": "Ala"},
                    {"aid": 52, "type": "FlagFriend", "value": "1"},
                    {"aid": 53, "type": "NoArchive", "value": "0"},
                    {"aid": 54, "type": "hasUnknownGGAccount", "value": 1}
                ]},
                {"cid": 8, "gids": [1], "attributes": [
                    {"aid": 80, "type": "GGNumber", "value": "-3"},
                    {"aid": 81, "type": "MobilePhone", "value": "+48600"}
                ]},
                {"gids": []}
            ],
            "conferences": [{"cid": 6, "attributes": [{"aid": 60, "type": "ConferenceID", "value": "ff"}]}]
        }})
        .to_string()
        .into_bytes()
    }

    fn ut() -> (Urls, Token) {
        (Urls::default(), Token::new("t").unwrap())
    }

    fn body(r: &HttpRequest) -> Value {
        serde_json::from_slice(&r.encoded_body().unwrap().1).unwrap()
    }

    #[test]
    fn parses_list_and_flags() {
        let l = parse(&sample()).unwrap();
        assert_eq!(l.version, 12);
        assert!(l.groups[0].is_special() && l.groups[0].expanded);
        assert!(!l.groups[1].expanded);
        assert_eq!(l.contacts.len(), 2);
        let c = l.by_uin(1234).unwrap();
        assert_eq!(c.show_name(), Some("Ala"));
        assert!(c.is_friend() && !c.no_archive() && c.has_unknown_gg_account());
        assert!(c.is_favorite() && !c.is_ignored());
        let p = l.by_cid(8).unwrap();
        assert_eq!((p.uin(), p.get(attr::GG_NUMBER)), (None, Some("0")));
        assert_eq!(p.phone(), Some("+48600"));
        assert!(p.is_ignored());
        assert_eq!(l.conferences[0].conference_id(), Some(0xff));
        assert!(parse(b"{}").is_none());
    }

    #[test]
    fn merge_is_full_state() {
        let mut l = parse(&sample()).unwrap();
        l.contacts.push(Contact::new_gg(99, "nowy", &[])); // niezapisany, serwer go ma
        l.contacts.push(Contact::new_gg(77, "lokalny", &[])); // niezapisany, serwer nie ma
        l.groups.push(Group::new("Nowa", "x"));
        let server = json!({"result": {
            "x-contactlist-version": 13,
            "groups": [{"gid": 2, "name": "Moje kontakty", "type": "special"}],
            "contacts": [{"cid": 9, "gids": [2], "attributes": [{"aid": 90, "type": "GGNumber", "value": "99"}]}],
            "conferences": []
        }});
        l.merge(parse(server.to_string().as_bytes()).unwrap());
        assert_eq!(l.version, 13);
        assert!(l.by_cid(5).is_none()); // usunięty na serwerze
        assert_eq!(l.by_uin(99).unwrap().cid, Some(9));
        assert_eq!(l.contacts.iter().filter(|c| c.uin() == Some(99)).count(), 1);
        assert!(l.by_uin(77).is_some_and(|c| c.cid.is_none()));
        assert!(l.conferences.is_empty());
        assert_eq!(l.groups.len(), 2);
    }

    #[test]
    fn new_entries_like_client() {
        let c = Contact::new_gg(5, "Ala", &[]);
        assert_eq!(
            c.attributes
                .iter()
                .map(|a| a.kind.clone().unwrap())
                .collect::<Vec<_>>(),
            ["ShowName", "GGNumber", "FlagFriend", "NoArchive"]
        );
        assert!(c.is_friend() && !c.no_archive());
        let p = Contact::new_phone("Ewa", "+48 600-100", &[]);
        assert_eq!((p.uin(), p.phone()), (None, Some("+48600100")));
        let k = Contact::new_conference(0xabc, "Pokój", &[]);
        assert_eq!(k.get(attr::CONFERENCE_ID), Some("abc"));
        assert!(!k.is_friend() && k.is_conference());
        let ch = Changes::default().contact(k).contact(c);
        assert_eq!((ch.contacts.len(), ch.conferences.len()), (1, 1));
    }

    #[test]
    fn post_reply_binds_ids_by_position() {
        let mut l = parse(&sample()).unwrap();
        let mut existing = l.by_uin(1234).unwrap().clone();
        existing.set(attr::SHOW_NAME, "Ola"); // zmiana (aid 51)
        existing.set(attr::EMAIL, "a@b.pl"); // nowy atrybut
        let fresh = Contact::new_gg(99, "Ewa", &[]);
        l.contacts.push(fresh.clone());
        let sent = Changes::default()
            .group(Group::new("Szkoła", "x"))
            .contact(existing)
            .contact(fresh);
        let reply = json!({"result": {
            "x-contactlist-version": 14,
            "groups": [{"gid": 20}],
            "contacts": [
                {"cid": 5, "attributes": [{"aid": 50}, {"aid": 51}, {"aid": 52}, {"aid": 53}, {"aid": 54}, {"aid": 55}]},
                {"cid": 30, "attributes": [{"aid": 300}, {"aid": 301}, {"aid": 302}, {"aid": 303}]}
            ],
            "conferences": []
        }});
        l.apply_saved(&sent, reply.to_string().as_bytes()).unwrap();
        assert_eq!(l.version, 14);
        assert_eq!(l.group(20).unwrap().name, "Szkoła");
        let a = l.by_uin(1234).unwrap();
        assert_eq!(a.show_name(), Some("Ola"));
        assert_eq!(a.attributes.last().unwrap().aid, Some(55));
        let e = l.by_uin(99).unwrap();
        assert_eq!(e.cid, Some(30));
        assert_eq!(e.attributes[0].aid, Some(300));
        assert_eq!(l.contacts.iter().filter(|c| c.uin() == Some(99)).count(), 1);
        // odpowiedź krótsza niż wysłane zmiany – odrzucona
        let short = json!({"result": {"x-contactlist-version": 15, "contacts": []}});
        assert!(l.apply_saved(&sent, short.to_string().as_bytes()).is_none());
        assert_eq!(l.version, 14);
    }

    #[test]
    fn groups_and_membership() {
        let l = parse(&sample()).unwrap();
        let (u, t) = ut();
        let b = body(&create_group(&u, &t, 7, &l, "Szkoła", "x").unwrap());
        assert_eq!(
            b["groups"][0],
            json!({"gid": -1, "name": "Szkoła", "type": "x", "expanded": true})
        );
        assert!(create_group(&u, &t, 7, &l, "Praca", "x").is_none());
        let b = body(&rename_group(&u, &t, 7, &l, 7, "Biuro").unwrap());
        assert_eq!(b["groups"][0]["gid"], 7);
        assert!(rename_group(&u, &t, 7, &l, 2, "x").is_none()); // specjalna
        let b = body(&add_to_group(&u, &t, 7, &l, 5, 7).unwrap());
        assert_eq!(b["contacts"][0]["gids"], json!([2, 3, 7]));
        assert!(add_to_group(&u, &t, 7, &l, 5, 99).is_none());
        let mut l2 = l.clone();
        l2.contacts[0].gids.push(7);
        let b = body(&empty_group(&u, &t, 7, &l2, 7).unwrap());
        assert_eq!(b["contacts"][0], json!({"cid": 5, "gids": [7], "aids": []}));
        assert!(empty_group(&u, &t, 7, &l2, 2).is_none());
    }

    #[test]
    fn ignored_contacts() {
        let mut l = parse(&sample()).unwrap();
        l.groups.push(Group {
            gid: Some(group::IGNORED),
            ..Group::new("Ignorowani", group::SPECIAL)
        });
        let ignored: Vec<_> = l.ignored().map(|c| c.cid).collect();
        assert_eq!(ignored, vec![Some(8)]);
        // numer GG ≤ 0 nie trafia do listy powiadomień; przyjaciel – bit 0x02
        assert_eq!(l.notify_list(), vec![(1234, 0x0b)]);
        l.contacts[0].gids.push(group::IGNORED);
        assert_eq!(l.notify_list(), vec![(1234, 0x0f)]);
        l.contacts[0].gids.pop();

        let (u, t) = ut();
        let b = body(&ignore(&u, &t, 7, &l, 5).unwrap());
        assert_eq!(b["contacts"][0]["gids"], json!([2, 3, 1]));
        assert!(ignore(&u, &t, 7, &l, 8).is_none()); // już ignorowany
        let b = body(&unignore(&u, &t, 7, &l, 8).unwrap());
        assert_eq!(b["contacts"][0], json!({"cid": 8, "gids": [1], "aids": []}));
        assert!(unignore(&u, &t, 7, &l, 5).is_none());
    }

    #[test]
    fn removal_and_apply() {
        let mut l = parse(&sample()).unwrap();
        let (u, t) = ut();
        let c = l.by_uin(1234).unwrap().clone();
        let r = Removal::default()
            .attribute(&c, attr::EMAIL) // brak – pomijane
            .attribute(&c, attr::SHOW_NAME)
            .from_group(&c, 3);
        let b = body(&r.request(&u, &t, 7, l.version).unwrap());
        assert_eq!(
            b["contacts"][0],
            json!({"cid": 5, "gids": [], "aids": [51]})
        );
        assert_eq!(b["contacts"][1], json!({"cid": 5, "gids": [3], "aids": []}));
        let ok = Reply {
            status: 200,
            headers: vec![],
            body: br#"{"result":{"x-contactlist-version":20}}"#.to_vec(),
        };
        l.apply_removed(&r, &ok);
        let c = l.by_uin(1234).unwrap();
        assert!(c.show_name().is_none() && !c.is_favorite());
        assert_eq!(l.version, 20);
        let whole = Removal::default().contact(l.by_cid(6).unwrap());
        assert_eq!(
            body(&whole.request(&u, &t, 7, 20).unwrap())["conferences"][0]["aids"],
            json!([60])
        );
        l.apply_removed(&whole, &ok);
        assert!(l.conferences.is_empty());
        assert!(Removal::default().request(&u, &t, 7, 1).is_none());
        let rq = remove_contact(&u, &t, 7, &l, 1234).unwrap();
        assert_eq!(body(&rq)["contacts"][0]["cid"], 5);
        assert!(add_contact(&u, &t, 7, &l, 1234, "x").is_none());
        assert!(add_contact(&u, &t, 7, &l, 99, "Ewa").is_some());
    }

    #[test]
    fn conflict_and_errors() {
        assert_eq!(next_step(200), Step::Apply);
        assert_eq!(next_step(304), Step::Unchanged);
        assert_eq!(next_step(409), Step::Refetch);
        assert_eq!(next_step(500), Step::Failed);
        let (u, t) = ut();
        let r = refetch(&u, &t, 7).unwrap();
        assert!(r.url.ends_with("changedFromVersion=0"));
        assert_eq!(
            error_message(br#"{"result":{"mErrorMsg":"zla wersja"}}"#).as_deref(),
            Some("zla wersja")
        );
        assert!(changes_json(&[], &[]).starts_with(b"{"));
        assert!(delete_json(&[], &[]).starts_with(b"{"));
    }
}
