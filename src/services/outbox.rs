//! Kolejka wysyłki plików i obrazków przez Dysk GG – tak klient GG na Androida wysyła
//! **wszystkie** własne pliki, także zdjęcia (bez kroku czasowego, warstwa sieci jest po
//! stronie wywołującego):
//!
//! 1. każdy plik osobno: `PUT` do `OUTBOX` ([`super::drive::upload`]), potem publiczny
//!    odnośnik ([`super::drive::publink`]);
//! 2. odnośnik idzie zwykłą wiadomością tekstową ([`crate::Session::send_text`] albo
//!    [`crate::Session::send_conference_text`]) – serwer GG dokleja do niej podgląd (załącznik
//!    `image` z miniaturą u odbiorcy). Klient GG nie wysyła własnych obrazków starym formatem
//!    (zapowiedź + porcje po 1,9 KB na prośbę, [`crate::richtext`]) – kilkadziesiąt zdjęć tą
//!    drogą to tysiące pakietów, które serwer GG traktuje jak zalew i zrywa połączenie;
//! 3. najwyżej [`MAX_PARALLEL`] pliki w drodze naraz (wykonawca żądań Dysku w kliencie GG ma
//!    dwa stałe wątki).
//!
//! Ponad klienta GG: pliki jednej paczki ([`Outbox::push_batch`], np. album zdjęć) oddają
//! odnośniki w kolejności dodania (gotowy plik czeka na wcześniejsze z paczki); chwilowy błąd
//! Dysku (HTTP 5xx bez 507, 429, błąd połączenia) – do [`MAX_ATTEMPTS`] prób z rosnącą przerwą;
//! limity kolejki ([`MAX_QUEUED`], [`MAX_QUEUED_BYTES`]); ten sam plik (skrót SHA-1 treści,
//! rozmiar, nazwa) wysłany ponownie – zapamiętany odnośnik bez żądań (do [`MAX_CACHED`]
//! ostatnich, na czas życia kolejki); identyfikator wysyłki `X-Gged-Upload-Id` losowy jak
//! w kliencie GG (z ziarna wywołującego – [`Outbox::seeded`]).
//!
//! Użycie: [`Outbox::push`] / [`Outbox::push_batch`], potem w pętli [`Outbox::poll`] – każde
//! [`Step::Request`] wysłać i odpowiedź oddać do [`Outbox::on_reply`] (albo błąd sieci do
//! [`Outbox::on_error`]); [`Step::Link`] – wysłać odnośnik wiadomością; budzik –
//! [`Outbox::next_timeout`].

use std::collections::VecDeque;

use super::drive::{publink, read_publink, read_upload, upload};
use super::{HttpRequest, Reply, Token, Urls};

/// Najwięcej plików w drodze na Dysk naraz (jak klient GG).
pub const MAX_PARALLEL: usize = 2;
/// Najwięcej plików w kolejce (w drodze i czekających).
pub const MAX_QUEUED: usize = 64;
/// Najwięcej bajtów treści plików trzymanych w kolejce.
pub const MAX_QUEUED_BYTES: u64 = 128 * 1024 * 1024;
/// Najwięcej prób jednego żądania przy chwilowym błędzie.
pub const MAX_ATTEMPTS: u8 = 3;
/// Przerwa przed kolejną próbą: `RETRY_MS` × numer próby.
pub const RETRY_MS: u64 = 2_000;
/// Najdłuższa nazwa pliku (znaki).
pub const MAX_NAME: usize = 128;
/// Najwięcej zapamiętanych odnośników wysłanych plików (najstarsze wypadają).
pub const MAX_CACHED: usize = 256;

/// Odbiorca odnośnika.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    User(u32),
    Conference(u64),
}

/// Plik do wysłania. Pusta treść jest dozwolona – wtedy wywołujący sam podstawia treść
/// żądania wysyłki (np. plik czytany prosto z dysku).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
    /// Głosówka (metadane Dysku `is_voice_message`).
    pub voice: bool,
}

/// Dlaczego plik nie poszedł.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Brak miejsca na Dysku GG (507).
    NoSpace,
    /// Odpowiedź Dysku z tym stanem (po wyczerpaniu prób, jeśli był chwilowy).
    Http(u16),
    /// Odpowiedź bez potrzebnego nagłówka (ścieżka, odnośnik).
    BadReply,
    /// Błąd połączenia (po wyczerpaniu prób).
    Transport(String),
}

/// Krok dla wywołującego.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Wyślij żądanie, odpowiedź do [`Outbox::on_reply`] z tym `id`.
    Request { id: u64, request: HttpRequest },
    /// Gotowy publiczny odnośnik – wysłać zwykłą wiadomością do `target`.
    Link {
        id: u64,
        target: Target,
        name: String,
        link: String,
    },
    /// Plik nie poszedł.
    Failed {
        id: u64,
        target: Target,
        name: String,
        error: Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Stage {
    Queued,
    /// Żądanie wysłane – czeka na odpowiedź.
    Uploading,
    Linking {
        path: String,
    },
    /// Chwilowy błąd – ponowienie o czasie `at` (etap: wysyłka albo odnośnik).
    Retry {
        at: u64,
        path: Option<String>,
    },
    Done {
        link: String,
    },
    Failed(Error),
}

#[derive(Debug)]
struct Item {
    id: u64,
    batch: u64,
    target: Target,
    file: File,
    stage: Stage,
    attempts: u8,
    /// Klucz pamięci odnośników (plik z treścią w kolejce).
    key: Option<CacheKey>,
}

/// Ten sam plik: skrót SHA-1 treści, rozmiar, nazwa, głosówka.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    digest: [u8; 20],
    size: u64,
    name: String,
    voice: bool,
}

impl CacheKey {
    fn of(f: &File) -> Option<Self> {
        (!f.data.is_empty()).then(|| Self {
            digest: crate::sha1::sha1(&f.data),
            size: f.data.len() as u64,
            name: f.name.clone(),
            voice: f.voice,
        })
    }
}

impl Item {
    fn finished(&self) -> bool {
        matches!(self.stage, Stage::Done { .. } | Stage::Failed(_))
    }

    fn active(&self) -> bool {
        !matches!(self.stage, Stage::Queued) && !self.finished()
    }
}

/// Kolejka wysyłki przez Dysk GG.
#[derive(Debug)]
pub struct Outbox {
    urls: Urls,
    token: Token,
    items: VecDeque<Item>,
    steps: VecDeque<Step>,
    next_id: u64,
    /// Stan generatora identyfikatorów wysyłki (splitmix64).
    rng: u64,
    cache: VecDeque<(CacheKey, String)>,
}

impl Outbox {
    /// Kolejka z ziarnem 0 – identyfikatory wysyłki wyglądają losowo, ale powtarzają się
    /// między kolejkami; lepiej [`Outbox::seeded`].
    pub fn new(urls: Urls, token: Token) -> Self {
        Self::seeded(urls, token, 0)
    }

    /// Kolejka z ziarnem identyfikatorów `X-Gged-Upload-Id` (klient GG je losuje) – np.
    /// z `getrandom` albo zegara; biblioteka nie sięga po losowość systemu (działa też
    /// w WASM bez niej).
    pub fn seeded(urls: Urls, token: Token, seed: u64) -> Self {
        Self {
            urls,
            token,
            items: VecDeque::new(),
            steps: VecDeque::new(),
            next_id: 1,
            rng: seed,
            cache: VecDeque::new(),
        }
    }

    /// Nowy token (po odświeżeniu) – dla kolejnych żądań.
    pub fn set_token(&mut self, token: Token) {
        self.token = token;
    }

    /// Plików w kolejce (w drodze i czekających, bez oddanych).
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Jeden plik; zła nazwa albo pełna kolejka – `None` (nic nie dodane).
    pub fn push(&mut self, target: Target, file: File) -> Option<u64> {
        self.push_batch(target, vec![file]).map(|ids| ids[0])
    }

    /// Kilka plików (album) – odnośniki w kolejności dodania. Jeden zły plik albo brak miejsca
    /// w kolejce – `None` i nic nie dodane. Obrazki (`image/*` z treścią JPEG, PNG, WebP)
    /// tracą metadane EXIF/XMP poza orientacją ([`crate::media::strip_metadata`]) – jak u
    /// klienta GG.
    pub fn push_batch(&mut self, target: Target, mut files: Vec<File>) -> Option<Vec<u64>> {
        if files.is_empty()
            || matches!(target, Target::User(0) | Target::Conference(0))
            || self.items.len() + files.len() > MAX_QUEUED
            || !files.iter().all(|f| name_ok(&f.name))
        {
            return None;
        }
        let bytes: u64 =
            self.queued_bytes() + files.iter().map(|f| f.data.len() as u64).sum::<u64>();
        if bytes > MAX_QUEUED_BYTES {
            return None;
        }
        for f in &mut files {
            if f.content_type.starts_with("image/") && !f.data.is_empty() {
                f.data = crate::media::strip_metadata(std::mem::take(&mut f.data));
            }
        }
        let batch = self.next_id;
        let mut ids = Vec::with_capacity(files.len());
        for mut file in files {
            let id = self.next_id;
            self.next_id += 1;
            ids.push(id);
            let key = CacheKey::of(&file);
            // Już wysłany – gotowy odnośnik bez żądań.
            let stage = match key
                .as_ref()
                .and_then(|k| self.cache.iter().find(|(c, _)| c == k))
            {
                Some((_, link)) => {
                    file.data = Vec::new();
                    Stage::Done { link: link.clone() }
                }
                None => Stage::Queued,
            };
            self.items.push_back(Item {
                id,
                batch,
                target,
                file,
                stage,
                attempts: 0,
                key,
            });
        }
        self.release();
        Some(ids)
    }

    /// Plik wycofany (także w drodze – późniejsza odpowiedź przepada). Na następne pliki
    /// paczki już nie czeka.
    pub fn cancel(&mut self, id: u64) {
        self.items.retain(|i| i.id != id);
        self.steps.retain(|s| match s {
            Step::Request { id: i, .. } | Step::Link { id: i, .. } | Step::Failed { id: i, .. } => {
                *i != id
            }
        });
        self.release();
    }

    /// Wszystko wycofane (np. wylogowanie); zwraca identyfikatory wycofanych plików.
    pub fn cancel_all(&mut self) -> Vec<u64> {
        self.steps.clear();
        self.items.drain(..).map(|i| i.id).collect()
    }

    /// Następny krok; `now` – czas w ms (ten sam zegar co w [`Outbox::next_timeout`]).
    pub fn poll(&mut self, now: u64) -> Option<Step> {
        self.pump(now);
        self.steps.pop_front()
    }

    /// Najbliższa chwila ponowienia (ms), jeśli jakaś próba czeka.
    pub fn next_timeout(&self) -> Option<u64> {
        self.items
            .iter()
            .filter_map(|i| match i.stage {
                Stage::Retry { at, .. } => Some(at),
                _ => None,
            })
            .min()
    }

    /// Odpowiedź Dysku na żądanie pliku `id`.
    pub fn on_reply(&mut self, id: u64, reply: &Reply, now: u64) {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return;
        };
        let transient =
            reply.status == 429 || ((500..600).contains(&reply.status) && reply.status != 507);
        match std::mem::replace(&mut item.stage, Stage::Queued) {
            Stage::Uploading => match read_upload(reply) {
                Ok(path) => {
                    item.attempts = 0;
                    // Treść niepotrzebna – zwolnić pamięć.
                    item.file.data = Vec::new();
                    item.stage = Stage::Linking { path: path.clone() };
                    let request = publink(&self.urls, &self.token, &path);
                    Self::issue(item, request, &mut self.steps);
                }
                Err(true) => item.stage = Stage::Failed(Error::NoSpace),
                Err(false) if transient => Self::retry(item, None, now, Error::Http(reply.status)),
                Err(false) if reply.ok() => item.stage = Stage::Failed(Error::BadReply),
                Err(false) => item.stage = Stage::Failed(Error::Http(reply.status)),
            },
            Stage::Linking { path } => match read_publink(reply) {
                Some(link) => {
                    if let Some(key) = item.key.clone() {
                        self.cache.retain(|(k, _)| *k != key);
                        if self.cache.len() >= MAX_CACHED {
                            self.cache.pop_front();
                        }
                        self.cache.push_back((key, link.clone()));
                    }
                    item.stage = Stage::Done { link };
                }
                None if transient => {
                    Self::retry(item, Some(path), now, Error::Http(reply.status));
                }
                None if reply.ok() => item.stage = Stage::Failed(Error::BadReply),
                None => item.stage = Stage::Failed(Error::Http(reply.status)),
            },
            // Odpowiedź nie w porę (plik nie czekał) – bez zmian.
            other => item.stage = other,
        }
        self.release();
    }

    /// Błąd połączenia przy żądaniu pliku `id` – ponowienie albo porażka.
    pub fn on_error(&mut self, id: u64, error: &str, now: u64) {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return;
        };
        let path = match &item.stage {
            Stage::Uploading => None,
            Stage::Linking { path } => Some(path.clone()),
            _ => return,
        };
        let error: String = error
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        Self::retry(item, path, now, Error::Transport(error));
        self.release();
    }

    fn retry(item: &mut Item, path: Option<String>, now: u64, error: Error) {
        item.attempts += 1;
        item.stage = if item.attempts >= MAX_ATTEMPTS {
            Stage::Failed(error)
        } else {
            Stage::Retry {
                at: now + RETRY_MS * u64::from(item.attempts),
                path,
            }
        };
    }

    fn issue(item: &mut Item, request: Option<HttpRequest>, steps: &mut VecDeque<Step>) {
        match request {
            Some(request) => steps.push_back(Step::Request {
                id: item.id,
                request,
            }),
            // Brak adresu Dysku albo zła nazwa – bez sieci nic się nie zmieni.
            None => item.stage = Stage::Failed(Error::BadReply),
        }
    }

    /// Następny identyfikator wysyłki (splitmix64, dodatni `u32`).
    fn upload_id(&mut self) -> u32 {
        loop {
            self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.rng;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            let id = ((z ^ (z >> 31)) as u32) & 0x7fff_ffff;
            if id != 0 {
                return id;
            }
        }
    }

    fn upload_request(&mut self, idx: usize) -> Option<HttpRequest> {
        let upload_id = self.upload_id();
        let f = &self.items[idx].file;
        upload(
            &self.urls,
            &self.token,
            &f.name,
            &f.content_type,
            f.data.clone(),
            f.voice,
            upload_id,
        )
    }

    /// Ponowienia, których czas minął, i nowe pliki do limitu równoległości.
    fn pump(&mut self, now: u64) {
        for idx in 0..self.items.len() {
            let Stage::Retry { at, path } = &self.items[idx].stage else {
                continue;
            };
            if *at > now {
                continue;
            }
            let path = path.clone();
            let request = match &path {
                None => {
                    self.items[idx].stage = Stage::Uploading;
                    self.upload_request(idx)
                }
                Some(p) => {
                    let r = publink(&self.urls, &self.token, p);
                    self.items[idx].stage = Stage::Linking { path: p.clone() };
                    r
                }
            };
            Self::issue(&mut self.items[idx], request, &mut self.steps);
        }
        loop {
            if self.items.iter().filter(|i| i.active()).count() >= MAX_PARALLEL {
                break;
            }
            let Some(idx) = self.items.iter().position(|i| i.stage == Stage::Queued) else {
                break;
            };
            self.items[idx].stage = Stage::Uploading;
            let request = self.upload_request(idx);
            Self::issue(&mut self.items[idx], request, &mut self.steps);
        }
        self.release();
    }

    /// Gotowe pliki do kroków – każdy, gdy wcześniejsze z jego paczki też są gotowe.
    fn release(&mut self) {
        let mut idx = 0;
        while idx < self.items.len() {
            let item = &self.items[idx];
            let blocked = self
                .items
                .iter()
                .take(idx)
                .any(|e| e.batch == item.batch && !e.finished());
            if !item.finished() || blocked {
                idx += 1;
                continue;
            }
            let Some(item) = self.items.remove(idx) else {
                break;
            };
            self.steps.push_back(match item.stage {
                Stage::Done { link } => Step::Link {
                    id: item.id,
                    target: item.target,
                    name: item.file.name,
                    link,
                },
                Stage::Failed(error) => Step::Failed {
                    id: item.id,
                    target: item.target,
                    name: item.file.name,
                    error,
                },
                _ => unreachable!("finished"),
            });
            // Usunięcie mogło odblokować wcześniej pominięte – od początku.
            idx = 0;
        }
    }

    fn queued_bytes(&self) -> u64 {
        self.items.iter().map(|i| i.file.data.len() as u64).sum()
    }
}

/// Nazwa pliku na Dysku: niepusta, bez `/`, `\`, znaków sterujących i początkowej kropki.
fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_NAME
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outbox() -> Outbox {
        Outbox::new(Urls::default(), Token::new("t").unwrap())
    }

    fn file(name: &str) -> File {
        File {
            name: name.into(),
            content_type: "image/jpeg".into(),
            data: vec![0xff, 0xd8, 0xff],
            voice: false,
        }
    }

    fn uploaded(path: &str) -> Reply {
        Reply {
            status: 201,
            headers: vec![("X-Gged-Target-Path".into(), path.into())],
            body: vec![],
        }
    }

    fn linked(link: &str) -> Reply {
        Reply {
            status: 200,
            headers: vec![("X-Gged-Publink-Managed-Link".into(), link.into())],
            body: vec![],
        }
    }

    fn status(s: u16) -> Reply {
        Reply {
            status: s,
            headers: vec![],
            body: vec![],
        }
    }

    fn drain(o: &mut Outbox, now: u64) -> Vec<Step> {
        std::iter::from_fn(|| o.poll(now)).collect()
    }

    fn results(steps: Vec<Step>) -> Vec<Step> {
        steps
            .into_iter()
            .filter(|s| !matches!(s, Step::Request { .. }))
            .collect()
    }

    fn request_ids(steps: &[Step]) -> Vec<u64> {
        steps
            .iter()
            .filter_map(|s| match s {
                Step::Request { id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn two_at_a_time_and_links_in_order() {
        let mut o = outbox();
        let ids = o
            .push_batch(
                Target::User(5),
                vec![file("a.jpg"), file("b.jpg"), file("c.jpg")],
            )
            .unwrap();
        let s = drain(&mut o, 0);
        // Tylko dwa pliki w drodze.
        assert_eq!(request_ids(&s), vec![ids[0], ids[1]]);
        let Step::Request { request, .. } = &s[0] else {
            panic!()
        };
        assert!(request.url.ends_with("/me/sfpfile/OUTBOX/a.jpg"));
        // Drugi gotowy pierwszy – czeka na pierwszy.
        o.on_reply(ids[1], &uploaded("OUTBOX/b.jpg"), 0);
        let s = drain(&mut o, 0);
        assert_eq!(request_ids(&s), vec![ids[1]]);
        o.on_reply(ids[1], &linked("https://gg.pl/b"), 0);
        // Drugi skończony (czeka na pierwszy) zwolnił miejsce – trzeci plik już w drodze.
        let s = drain(&mut o, 0);
        assert_eq!(request_ids(&s), vec![ids[2]]);
        assert!(results(s).is_empty());
        o.on_reply(ids[0], &uploaded("OUTBOX/a.jpg"), 0);
        o.on_reply(ids[0], &linked("https://gg.pl/a"), 0);
        let s = drain(&mut o, 0);
        let links: Vec<&str> = s
            .iter()
            .filter_map(|s| match s {
                Step::Link { link, .. } => Some(link.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(links, vec!["https://gg.pl/a", "https://gg.pl/b"]);
    }

    #[test]
    fn transient_errors_are_retried_then_fail() {
        let mut o = outbox();
        let id = o.push(Target::Conference(9), file("a.png")).unwrap();
        drain(&mut o, 0);
        o.on_reply(id, &status(503), 0);
        assert!(drain(&mut o, 0).is_empty());
        assert_eq!(o.next_timeout(), Some(RETRY_MS));
        assert_eq!(request_ids(&drain(&mut o, RETRY_MS)), vec![id]);
        o.on_error(id, "reset", RETRY_MS);
        assert_eq!(request_ids(&drain(&mut o, 3 * RETRY_MS)), vec![id]);
        o.on_reply(id, &status(502), 3 * RETRY_MS);
        let s = drain(&mut o, 10 * RETRY_MS);
        assert_eq!(
            s,
            vec![Step::Failed {
                id,
                target: Target::Conference(9),
                name: "a.png".into(),
                error: Error::Http(502)
            }]
        );
        assert!(o.is_empty());
    }

    #[test]
    fn no_space_and_bad_reply_fail_at_once() {
        let mut o = outbox();
        let a = o.push(Target::User(1), file("a")).unwrap();
        let b = o.push(Target::User(1), file("b")).unwrap();
        drain(&mut o, 0);
        o.on_reply(a, &status(507), 0);
        o.on_reply(b, &status(200), 0);
        let s = drain(&mut o, 0);
        assert!(s.contains(&Step::Failed {
            id: a,
            target: Target::User(1),
            name: "a".into(),
            error: Error::NoSpace
        }));
        assert!(s.contains(&Step::Failed {
            id: b,
            target: Target::User(1),
            name: "b".into(),
            error: Error::BadReply
        }));
    }

    #[test]
    fn failed_file_does_not_block_the_album() {
        let mut o = outbox();
        let ids = o
            .push_batch(Target::User(2), vec![file("a"), file("b")])
            .unwrap();
        drain(&mut o, 0);
        o.on_reply(ids[1], &uploaded("OUTBOX/b"), 0);
        o.on_reply(ids[1], &linked("https://gg.pl/b"), 0);
        o.on_reply(ids[0], &status(403), 0);
        let s = results(drain(&mut o, 0));
        assert!(matches!(s[0], Step::Failed { id, .. } if id == ids[0]));
        assert!(matches!(&s[1], Step::Link { id, .. } if *id == ids[1]));
    }

    #[test]
    fn limits_and_names() {
        let mut o = outbox();
        assert!(o.push(Target::User(0), file("a")).is_none());
        assert!(o.push(Target::User(1), file("../a")).is_none());
        assert!(o.push(Target::User(1), file(".a")).is_none());
        assert!(o.push(Target::User(1), file("")).is_none());
        let many: Vec<File> = (0..=MAX_QUEUED).map(|i| file(&format!("{i}"))).collect();
        assert!(o.push_batch(Target::User(1), many).is_none());
        assert!(o.is_empty());
        let big = File {
            data: vec![0; (MAX_QUEUED_BYTES + 1) as usize],
            ..file("big")
        };
        assert!(o.push(Target::User(1), big).is_none());
    }

    #[test]
    fn photo_metadata_removed_before_upload() {
        let mut o = outbox();
        // JPEG z EXIF (Make w IFD0) – do Dysku idzie bez niego.
        let mut tiff = b"II*\0\x08\0\0\0\x01\0\x0f\x01\x02\0\x07\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
        tiff.extend_from_slice(b"Aparat\0");
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        jpeg.extend_from_slice(&app1);
        jpeg.extend_from_slice(b"\xff\xda\0\x08\x01\x01\0\0\x3f\0pix\xff\xd9");
        let photo = File {
            data: jpeg,
            ..file("a.jpg")
        };
        o.push(Target::User(1), photo).unwrap();
        let s = drain(&mut o, 0);
        let Step::Request { request, .. } = &s[0] else {
            panic!()
        };
        let crate::services::Body::Bytes { data, .. } = &request.body else {
            panic!()
        };
        assert!(!data.windows(6).any(|w| w == b"Aparat"));
        assert!(data.ends_with(b"pix\xff\xd9"));
    }

    fn upload_id_of(s: &Step) -> u32 {
        let Step::Request { request, .. } = s else {
            panic!()
        };
        request
            .headers
            .iter()
            .find(|(n, _)| n == "X-Gged-Upload-Id")
            .unwrap()
            .1
            .parse()
            .unwrap()
    }

    #[test]
    fn upload_ids_random_from_seed() {
        let ids = |seed| {
            let mut o = Outbox::seeded(Urls::default(), Token::new("t").unwrap(), seed);
            o.push_batch(Target::User(1), vec![file("a"), file("b")])
                .unwrap();
            drain(&mut o, 0)
                .iter()
                .map(upload_id_of)
                .collect::<Vec<_>>()
        };
        let a = ids(1);
        assert_eq!(a.len(), 2);
        assert_ne!(a[0], a[1]);
        assert!(a.iter().all(|&i| i > 2 && i <= 0x7fff_ffff));
        assert_eq!(a, ids(1));
        assert_ne!(a, ids(2));
    }

    #[test]
    fn same_file_again_reuses_link() {
        let mut o = outbox();
        let a = o.push(Target::User(1), file("a.jpg")).unwrap();
        drain(&mut o, 0);
        o.on_reply(a, &uploaded("OUTBOX/a.jpg"), 0);
        o.on_reply(a, &linked("https://gg.pl/a"), 0);
        drain(&mut o, 0);
        // Ta sama treść i nazwa – odnośnik od razu, bez żądań (także w środku albumu).
        let ids = o
            .push_batch(Target::Conference(3), vec![file("b.jpg"), file("a.jpg")])
            .unwrap();
        let s = drain(&mut o, 0);
        assert_eq!(request_ids(&s), vec![ids[0]]);
        assert!(results(s).is_empty());
        o.on_reply(ids[0], &uploaded("OUTBOX/b.jpg"), 0);
        o.on_reply(ids[0], &linked("https://gg.pl/b"), 0);
        let s = results(drain(&mut o, 0));
        assert!(
            matches!(&s[1], Step::Link { id, link, target: Target::Conference(3), .. }
            if *id == ids[1] && link == "https://gg.pl/a")
        );
        // Inna treść pod tą samą nazwą – wysyłana.
        let other = File {
            data: vec![1, 2, 3],
            ..file("a.jpg")
        };
        let c = o.push(Target::User(1), other).unwrap();
        assert_eq!(request_ids(&drain(&mut o, 0)), vec![c]);
        // Pusta treść (podstawiana przez wywołującego) – bez pamięci.
        let empty = File {
            data: Vec::new(),
            ..file("a.jpg")
        };
        assert!(CacheKey::of(&empty).is_none());
    }

    #[test]
    fn cancel_drops_late_replies_and_unblocks() {
        let mut o = outbox();
        let ids = o
            .push_batch(Target::User(2), vec![file("a"), file("b")])
            .unwrap();
        drain(&mut o, 0);
        o.on_reply(ids[1], &uploaded("OUTBOX/b"), 0);
        o.on_reply(ids[1], &linked("https://gg.pl/b"), 0);
        o.cancel(ids[0]);
        o.on_reply(ids[0], &uploaded("OUTBOX/a"), 0);
        let s = results(drain(&mut o, 0));
        assert_eq!(s.len(), 1);
        assert!(matches!(&s[0], Step::Link { id, .. } if *id == ids[1]));
        assert!(o.cancel_all().is_empty());
    }
}
