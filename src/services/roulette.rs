//! Losowanie rozmówcy („ruletka”, usługa `vegasUrl`). Na podstawie skrzynki `gg-roulette`
//! (dodatek Hejka GG; przebieg sprawdzony na prawdziwym serwerze 2026-12-11).
//!
//! 1. `POST /roulettes/gg/pl:<numer>` z formularzem: `lat`, `lng` (klient GG – położenie;
//!    opcjonalne, serwer przyjmuje bez nich), `gender` (1 – kobiety, 2 – mężczyźni, brak –
//!    wszyscy), `age_ranges[]` = „od,do”.
//! 2. Odpowiedź 200 `{"result":{"roulette_id":…}}` albo odmowa z `appStatus` (201 limit,
//!    202 konto zawieszone, 203 za stara wersja), 401 – token nieważny.
//! 3. Wynik przychodzi zdarzeniem sesji `SrvEvent` typu [`EVENT_TYPE`] – [`read_result`];
//!    numer jest tekstem JSON. Może wyprzedzić odpowiedź HTTP.

use serde_json::Value;

use super::{HttpRequest, Reply, Token, Urls, clean, json, key, number};

pub const EVENT_TYPE: &str = "vegas/roulette_result";
pub const AGE_MIN: u8 = 16;
pub const AGE_MAX: u8 = 120;
/// Bez wyniku po tylu ms – nikogo nie znaleziono (wartość własna).
pub const WAIT_MS: u64 = 30_000;
const MAX_FIELD: usize = 300;
const MAX_ID: usize = 128;

/// Płeć w kryteriach i na karcie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Gender {
    #[default]
    Any,
    Female,
    Male,
}

impl Gender {
    fn code(self) -> Option<u8> {
        match self {
            Self::Any => None,
            Self::Female => Some(1),
            Self::Male => Some(2),
        }
    }

    fn from_code(c: u64) -> Self {
        match c {
            1 => Self::Female,
            2 => Self::Male,
            _ => Self::Any,
        }
    }
}

/// Kryteria losowania.
#[derive(Debug, Clone, PartialEq)]
pub struct Criteria {
    pub gender: Gender,
    pub age_from: u8,
    pub age_to: u8,
    /// Położenie (klient GG je wysyła; domyślnie pomijane).
    pub location: Option<(f64, f64)>,
}

impl Default for Criteria {
    fn default() -> Self {
        Self {
            gender: Gender::Any,
            age_from: AGE_MIN,
            age_to: AGE_MAX,
            location: None,
        }
    }
}

/// Żądanie losowania (`None` – brak adresu albo błędne kryteria).
pub fn request(urls: &Urls, token: &Token, uin: u32, c: &Criteria) -> Option<HttpRequest> {
    if uin == 0 || c.age_from < AGE_MIN || c.age_to > AGE_MAX || c.age_from > c.age_to {
        return None;
    }
    let (lat, lng) = match c.location {
        Some((a, b)) if a.is_finite() && b.is_finite() => {
            (Some(a.to_string()), Some(b.to_string()))
        }
        _ => (None, None),
    };
    Some(
        HttpRequest::new(
            "POST",
            urls.url(key::VEGAS, &format!("/roulettes/gg/pl:{uin}"))?,
        )
        .token(token)
        .form([
            ("lat", lat),
            ("lng", lng),
            ("gender", c.gender.code().map(|g| g.to_string())),
            ("age_ranges[]", Some(format!("{},{}", c.age_from, c.age_to))),
        ]),
    )
}

/// Odmowa usługi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Limit,
    Suspended,
    OutdatedClient,
    Unauthorized,
    Other { status: u16, code: Option<i64> },
}

/// Odpowiedź: przyjęte (identyfikator losowania) albo odmowa.
pub fn read_reply(r: &Reply) -> Result<Option<String>, Refusal> {
    let v = r.json();
    if r.ok() {
        return Ok(v
            .as_ref()
            .and_then(|v| v.get("result"))
            .and_then(roulette_id));
    }
    let code = v.as_ref().and_then(|v| {
        [Some(v), v.get("result"), v.get("error")]
            .into_iter()
            .flatten()
            .find_map(|s| s.get("appStatus").and_then(Value::as_i64))
    });
    Err(match (r.status, code) {
        (_, Some(201)) => Refusal::Limit,
        (_, Some(202)) => Refusal::Suspended,
        (_, Some(203)) => Refusal::OutdatedClient,
        (401, _) => Refusal::Unauthorized,
        (status, code) => Refusal::Other { status, code },
    })
}

fn roulette_id(v: &Value) -> Option<String> {
    v.get("roulette_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= MAX_ID)
        .map(str::to_owned)
}

/// Wylosowana osoba (teksty oczyszczone; do HTML – ze znakami ucieczki).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub uin: u32,
    pub label: String,
    pub age: Option<u8>,
    pub gender: Gender,
    pub city: String,
    pub description: String,
    pub about: String,
}

/// Wynik ze zdarzenia sesji: `None` – to nie wynik losowania; `Some((id, None))` – nikogo.
pub fn read_result(
    event_type: Option<&str>,
    data: &str,
) -> Option<(Option<String>, Option<Person>)> {
    if event_type != Some(EVENT_TYPE) {
        return None;
    }
    let v = json(data.as_bytes()).filter(Value::is_object)?;
    let person = v.get("user").filter(|u| u.is_object()).and_then(|u| {
        let uin = u
            .get("uin")
            .and_then(number)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)?;
        let label = clean(u.get("label"), MAX_FIELD, false);
        Some(Person {
            uin,
            label: if label.is_empty() {
                uin.to_string()
            } else {
                label
            },
            age: u
                .get("age")
                .and_then(number)
                .filter(|a| *a <= 150)
                .map(|a| a as u8),
            gender: u
                .get("gender")
                .and_then(number)
                .map_or(Gender::Any, Gender::from_code),
            city: clean(u.get("city"), MAX_FIELD, false),
            description: clean(u.get("status_description"), MAX_FIELD, true),
            about: clean(u.get("about_me"), MAX_FIELD, true),
        })
    });
    Some((roulette_id(&v), person))
}

/// Adres awatara (publiczny, bez tokenu; brak – 404).
pub fn avatar_url(urls: &Urls, uin: u32) -> Option<String> {
    urls.url(key::AVATARS_DOWNLOAD, &format!("/{uin}/s,big"))
}

/// Zakończenie losowania.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Found(Person),
    NoMatch,
    Refused(Refusal),
    /// Błąd sieci przy żądaniu.
    Failed(String),
}

/// Dlaczego losowanie nie ruszyło.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// Poprzednie losowanie trwa.
    Busy,
    /// Błędne kryteria albo brak adresu usługi.
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Idle,
    /// Żądanie wysłane; wynik ze zdarzenia może przyjść wcześniej niż odpowiedź.
    Sent {
        ticket: u64,
        early: Option<(Option<String>, Option<Person>)>,
    },
    /// Usługa przyjęła losowanie – czekamy na zdarzenie do `deadline`.
    Waiting {
        id: Option<String>,
        deadline: u64,
    },
}

/// Przebieg losowania (bez wejścia/wyjścia): [`Roulette::start`] daje żądanie,
/// [`Roulette::on_reply`] – odpowiedź usługi, [`Roulette::on_event`] – zdarzenie sesji,
/// [`Roulette::poll`] – limit czasu ([`WAIT_MS`]).
#[derive(Debug, Clone)]
pub struct Roulette {
    state: State,
    next_ticket: u64,
}

impl Default for Roulette {
    fn default() -> Self {
        Self {
            state: State::Idle,
            next_ticket: 1,
        }
    }
}

impl Roulette {
    pub fn busy(&self) -> bool {
        self.state != State::Idle
    }

    /// Nowe losowanie: numer żądania (do [`Roulette::on_reply`]) i żądanie do wysłania.
    pub fn start(
        &mut self,
        urls: &Urls,
        token: &Token,
        uin: u32,
        c: &Criteria,
    ) -> Result<(u64, HttpRequest), StartError> {
        if self.busy() {
            return Err(StartError::Busy);
        }
        let req = request(urls, token, uin, c).ok_or(StartError::Invalid)?;
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.state = State::Sent {
            ticket,
            early: None,
        };
        Ok((ticket, req))
    }

    /// Odpowiedź usługi (albo błąd sieci) na żądanie `ticket`.
    pub fn on_reply(
        &mut self,
        ticket: u64,
        reply: Result<&Reply, String>,
        now: u64,
    ) -> Option<Outcome> {
        let State::Sent { ticket: t, early } = &self.state else {
            return None;
        };
        if *t != ticket {
            return None;
        }
        let early = early.clone();
        let r = match reply {
            Err(e) => {
                self.state = State::Idle;
                return Some(Outcome::Failed(e));
            }
            Ok(r) => read_reply(r),
        };
        match r {
            Err(refusal) => {
                self.state = State::Idle;
                Some(Outcome::Refused(refusal))
            }
            Ok(id) => match early {
                // Wynik przyszedł przed odpowiedzią.
                Some((_, person)) => {
                    self.state = State::Idle;
                    Some(person.map_or(Outcome::NoMatch, Outcome::Found))
                }
                None => {
                    self.state = State::Waiting {
                        id,
                        deadline: now + WAIT_MS,
                    };
                    None
                }
            },
        }
    }

    /// Zdarzenie sesji (`SrvEvent`: typ i dane). Inne zdarzenia i wyniki cudzych losowań
    /// (inny `roulette_id`) – `None`.
    pub fn on_event(&mut self, event_type: Option<&str>, data: &str) -> Option<Outcome> {
        let (id, person) = read_result(event_type, data)?;
        match &mut self.state {
            State::Sent { early, .. } => {
                *early = Some((id, person));
                None
            }
            State::Waiting { id: want, .. } => {
                if want.is_some() && id.is_some() && *want != id {
                    return None;
                }
                self.state = State::Idle;
                Some(person.map_or(Outcome::NoMatch, Outcome::Found))
            }
            State::Idle => None,
        }
    }

    /// Limit czasu: bez wyniku – nikogo nie znaleziono.
    pub fn poll(&mut self, now: u64) -> Option<Outcome> {
        match self.state {
            State::Waiting { deadline, .. } if now >= deadline => {
                self.state = State::Idle;
                Some(Outcome::NoMatch)
            }
            _ => None,
        }
    }

    /// Kiedy wywołać [`Roulette::poll`].
    pub fn deadline(&self) -> Option<u64> {
        match self.state {
            State::Waiting { deadline, .. } => Some(deadline),
            _ => None,
        }
    }

    /// Anulowanie – późniejsza odpowiedź i zdarzenie są pomijane.
    pub fn cancel(&mut self) {
        self.state = State::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: u16, body: &str) -> Reply {
        Reply {
            status,
            headers: vec![],
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn request_body() {
        let t = Token::new("t").unwrap();
        let u = Urls::default();
        let c = Criteria {
            gender: Gender::Female,
            age_from: 20,
            age_to: 30,
            location: None,
        };
        let r = request(&u, &t, 4321, &c).unwrap();
        assert_eq!(r.url, "https://vegas.mpa.gg.pl/roulettes/gg/pl:4321");
        assert_eq!(
            r.encoded_body().unwrap().1,
            b"gender=1&age_ranges%5B%5D=20%2C30"
        );
        assert!(
            request(
                &u,
                &t,
                1,
                &Criteria {
                    age_from: 15,
                    ..Criteria::default()
                }
            )
            .is_none()
        );
    }

    #[test]
    fn replies_and_results() {
        assert_eq!(
            read_reply(&reply(200, r#"{"result":{"roulette_id":"r1","status":0}}"#)),
            Ok(Some("r1".into()))
        );
        assert_eq!(
            read_reply(&reply(403, r#"{"error":{"appStatus":201}}"#)),
            Err(Refusal::Limit)
        );
        assert_eq!(
            read_reply(&reply(401, "<html>")),
            Err(Refusal::Unauthorized)
        );
        let (id, p) = read_result(
            Some(EVENT_TYPE),
            r#"{"roulette_id":"r","user":{"uin":"4321","age":25,"gender":1,"label":" Ola\n"}}"#,
        )
        .unwrap();
        let p = p.unwrap();
        assert_eq!(
            (id.as_deref(), p.uin, p.age, p.gender, p.label.as_str()),
            (Some("r"), 4321, Some(25), Gender::Female, "Ola")
        );
        assert_eq!(
            read_result(Some(EVENT_TYPE), r#"{"user":{"uin":"0"}}"#),
            Some((None, None))
        );
        assert_eq!(read_result(Some("x"), "{}"), None);
    }

    #[test]
    fn tracker() {
        let u = Urls::default();
        let t = Token::new("t").unwrap();
        let mut r = Roulette::default();
        let (ticket, _) = r.start(&u, &t, 5, &Criteria::default()).unwrap();
        assert_eq!(
            r.start(&u, &t, 5, &Criteria::default()).unwrap_err(),
            StartError::Busy
        );
        assert_eq!(
            r.on_reply(
                ticket,
                Ok(&reply(200, r#"{"result":{"roulette_id":"r1"}}"#)),
                1000
            ),
            None
        );
        // cudze losowanie – pomijane
        assert_eq!(
            r.on_event(
                Some(EVENT_TYPE),
                r#"{"roulette_id":"r2","user":{"uin":"7"}}"#
            ),
            None
        );
        let out = r
            .on_event(
                Some(EVENT_TYPE),
                r#"{"roulette_id":"r1","user":{"uin":"7"}}"#,
            )
            .unwrap();
        assert!(matches!(out, Outcome::Found(p) if p.uin == 7));
        // wynik przed odpowiedzią HTTP
        let (ticket, _) = r.start(&u, &t, 5, &Criteria::default()).unwrap();
        assert_eq!(
            r.on_event(Some(EVENT_TYPE), r#"{"user":{"uin":"0"}}"#),
            None
        );
        assert_eq!(
            r.on_reply(ticket, Ok(&reply(200, "{}")), 0),
            Some(Outcome::NoMatch)
        );
        // limit czasu
        let (ticket, _) = r.start(&u, &t, 5, &Criteria::default()).unwrap();
        r.on_reply(ticket, Ok(&reply(200, "{}")), 0);
        assert_eq!(r.poll(WAIT_MS - 1), None);
        assert_eq!(r.poll(WAIT_MS), Some(Outcome::NoMatch));
        // odmowa
        let (ticket, _) = r.start(&u, &t, 5, &Criteria::default()).unwrap();
        assert_eq!(
            r.on_reply(ticket, Ok(&reply(403, r#"{"appStatus":201}"#)), 0),
            Some(Outcome::Refused(Refusal::Limit))
        );
    }
}
