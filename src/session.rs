//! Sesja GG bez wejścia/wyjścia – zachowanie klienta GG na Androida 4.39.16:
//! hub, logowanie `CliLogin`, lista do powiadomień `CliNotify`,
//! zmiana stanu `CliStatusChange`, odbiór wszystkich pakietów z potwierdzeniami `CliAck`,
//! ponowne łączenie (5 s, podwajane do 15 min), strażnik pinga (40 s bez odpowiedzi –
//! rozłączenie), odrzucanie zaproszeń DCC7, obrazki w starym formacie.
//!
//! Program prowadzi wejście/wyjście: wykonuje [`Action`] z [`Session::poll_action`]
//! (zapytanie do hubu, połączenie, wysłanie bajtów, rozłączenie), oddaje odpowiedzi
//! ([`Session::hub_reply`], [`Session::connected`], [`Session::receive`],
//! [`Session::disconnected`]) i woła [`Session::tick`] z bieżącym czasem. Zdarzenia –
//! [`Session::poll_event`]. Gotowa warstwa na tokio – `crate::net` (funkcja `tokio`).
//!
//! Czas to milisekundy z dowolnego zegara monotonicznego programu.

use std::collections::VecDeque;

use crate::hub;
use crate::messages::{self as msg, Interlocutor, PushSettings, ack};
use crate::packet::{self, Decoder, Packet, UserId, client, encode, le16, le32, le64, server};
use crate::richtext::{self, ImageKey, Images};
use crate::status;

/// Pierwszy odstęp ponownego łączenia i największy (klient GG: 5 s, 15 min).
pub const RECONNECT_FIRST_MS: u64 = 5_000;
pub const RECONNECT_MAX_MS: u64 = 900_000;
/// Strażnik pinga: tyle bez żadnego pakietu po pingu – rozłączenie (klient GG: 40 s).
pub const PING_WATCHDOG_MS: u64 = 40_000;
/// Opóźnienie rozłączenia po zmianie stanu na niedostępny (pakiet zdąży wyjść).
pub const LOGOUT_DELAY_MS: u64 = 1_000;
/// Porcje obrazków odsyłane na prośbę rozmówcy idą kolejką z ograniczeniem tempa: najwyżej
/// [`IMAGE_BURST`] pakietów co [`IMAGE_SLOT_MS`] (ok. 60 KB/s). Wszystkie porcje kilku dużych
/// obrazków naraz (tysiące pakietów `SEND_MSG`) serwer GG traktuje jak zalew i zrywa połączenie,
/// a ping utknięty za nimi w gnieździe budzi strażnika.
pub const IMAGE_BURST: usize = 8;
pub const IMAGE_SLOT_MS: u64 = 250;
/// Najwięcej bajtów porcji w kolejce; prośba ponad nią – pominięta (obrazek zostaje, rozmówca
/// może poprosić ponownie).
pub const MAX_IMAGE_QUEUE: usize = 32 * 1024 * 1024;

/// Wersja klienta GG na Androida, którego zachowanie odtwarza biblioteka.
pub const CLIENT_VERSION: &str = "4.39.16";
/// Przedrostek identyfikatora klienta GG na Androida (logowanie, hub i usługi HTTP).
pub const USER_AGENT_PREFIX: &str = "GG-Android";
/// Identyfikator klienta GG na Androida (wzór; [`user_agent_for`] wstawia prawdziwy system).
pub const DEFAULT_USER_AGENT: &str = "GG-Android/4.39.16 (OS;Android;0) (HWD;PC;Android;0)";

/// Nazwa systemu do pokazania z nazwy w stylu [`std::env::consts::OS`] (`linux`,
/// `windows`, `android`…).
pub fn os_display_name(os: &str) -> &'static str {
    match os {
        "linux" => "Linux",
        "windows" => "Windows",
        "android" => "Android",
        "macos" => "macOS",
        "ios" => "iOS",
        "freebsd" => "FreeBSD",
        "openbsd" => "OpenBSD",
        "netbsd" => "NetBSD",
        _ => "Unknown",
    }
}

/// Nazwa systemu, na którym działa program (z [`std::env::consts::OS`]; w module WASM –
/// `Unknown`, wtedy system podaje program – [`user_agent_for`]).
pub fn os_name() -> &'static str {
    os_display_name(std::env::consts::OS)
}

/// Identyfikator klienta dla systemu `os` (nazwa jak [`std::env::consts::OS`]) – format klienta GG
/// `GG-Android/<wersja> (OS;<system>;<API>) (HWD;<urządzenie>;<model>;<wersja systemu>)`.
/// Serwer wysyła powiadomienia i zaproszenia (`notifications/*`, `invitations/*`) tylko sesjom
/// z tym formatem, a Dysk GG bez niego odmawia („invalid user agent”) – sprawdzone na prawdziwym
/// serwerze 2026-12-12; system zostaje prawdziwy (lista sesji numeru).
pub fn user_agent_for(os: &str) -> String {
    user_agent_with(os_display_name(os), "PC")
}

/// Identyfikator klienta z nazwą systemu do pokazania i nazwą urządzenia (np. programu).
/// Znaki `;`, `(`, `)` i sterujące są pomijane.
pub fn user_agent_with(os: &str, device: &str) -> String {
    let clean = |s: &str| -> String {
        let s: String = s
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, ';' | '(' | ')'))
            .take(48)
            .collect();
        if s.trim().is_empty() {
            "Unknown".into()
        } else {
            s.trim().to_owned()
        }
    };
    let (os, device) = (clean(os), clean(device));
    format!("{USER_AGENT_PREFIX}/{CLIENT_VERSION} (OS;{os};0) (HWD;{device};{os};0)")
}

/// Identyfikator klienta z wykrytym systemem, np. `GG-Android/4.39.16 (OS;Linux;0) (HWD;PC;Linux;0)`.
pub fn detected_user_agent() -> String {
    user_agent_for(std::env::consts::OS)
}
/// Wersja (64 bity) i możliwości klienta GG 4.39.16; przy TLS do wersji dochodzi 0x200000.
pub const DEFAULT_VERSION64: u64 = 431_234_510_420;
pub const VERSION64_TLS: u64 = 0x0020_0000;
pub const DEFAULT_CAPABILITIES64: u64 = 262_160;
/// Algorytm hasła w `CliLogin`: 5 – hasło jawnym tekstem (w TLS).
pub const HASH_PLAIN: u32 = 5;

/// Hasło – nie pokazuje się w `Debug`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Password(pub String);

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(***)")
    }
}

/// Ustawienia sesji.
#[derive(Debug, Clone)]
pub struct Config {
    /// Numer GG; 0 przy logowaniu adresem e-mail albo telefonem ([`Config::with_login`]) –
    /// sesja wpisuje tu numer z odpowiedzi serwera.
    pub uin: u32,
    /// Login tekstowy (adres e-mail, numer telefonu) – identyfikator rodzaju
    /// [`LOGIN_KIND_TEXT`] w `CliLogin`, póki numer GG nie jest znany.
    pub login: Option<String>,
    pub password: Password,
    /// Token logowania (pole 18) – zamiast albo obok hasła.
    pub login_token: Option<String>,
    pub user_agent: String,
    pub version64: u64,
    pub capabilities64: u64,
    pub installation_id: Option<String>,
    /// Identyfikator urządzenia (klient GG: `android_id`).
    pub uid: Option<String>,
    pub language: Option<String>,
    pub push: Option<PushSettings>,
    /// Adres hubu (klient GG dopisuje `tls2`, `version`, `fmnumber`).
    pub hub_url: String,
    /// Serwer bez pytania hubu (host, port, TLS).
    pub server: Option<(String, u16, bool)>,
    /// Ponowne łączenie po zerwaniu.
    pub auto_reconnect: bool,
    /// Ostatni znany identyfikator wiadomości (pole 28) – serwer dośle nowsze.
    pub last_known_msg_id: u64,
    /// Kontakty do `CliNotify` po zalogowaniu: (numer, rodzaj kontaktu – bity
    /// [`crate::messages::notify_type`]).
    pub contacts: Vec<(u32, u32)>,
}

impl Config {
    pub fn new(uin: u32, password: &str) -> Self {
        Self {
            uin,
            login: None,
            password: Password(password.to_owned()),
            login_token: None,
            user_agent: detected_user_agent(),
            version64: DEFAULT_VERSION64,
            capabilities64: DEFAULT_CAPABILITIES64,
            installation_id: None,
            uid: None,
            language: Some("pl".into()),
            push: None,
            hub_url: hub::DEFAULT_URL.to_owned(),
            server: None,
            auto_reconnect: true,
            last_known_msg_id: 0,
            contacts: Vec::new(),
        }
    }
}

impl Config {
    /// Logowanie adresem e-mail albo numerem telefonu – jak pole „login” klienta GG (tekst bez
    /// odstępów na brzegach). Numer GG sesja bierze z odpowiedzi serwera na logowanie.
    pub fn with_login(login: &str, password: &str) -> Self {
        let mut c = Self::new(0, password);
        c.login = Some(login.trim().to_owned()).filter(|l| !l.is_empty());
        c
    }

    /// Identyfikator w `CliLogin`: numer GG albo login tekstowy.
    pub fn login_id(&self) -> UserId {
        match (&self.login, self.uin) {
            (Some(l), 0) => UserId::Other {
                kind: LOGIN_KIND_TEXT,
                id: l.clone(),
            },
            _ => UserId::Uin(self.uin),
        }
    }
}

/// Rodzaj identyfikatora loginu tekstowego (e-mail, telefon) w `CliLogin`.
pub const LOGIN_KIND_TEXT: u8 = 1;

/// Co program ma zrobić.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// `GET` na adres hubu (zwykłe HTTP jak klient GG); odpowiedź – [`Session::hub_reply`].
    HubRequest { url: String },
    /// Połączenie TCP (przy `tls` – od razu TLS); potem [`Session::connected`] albo
    /// [`Session::disconnected`].
    Connect { host: String, port: u16, tls: bool },
    /// Bajty do wysłania.
    Send(Vec<u8>),
    /// Zamknij połączenie; potem [`Session::disconnected`].
    Disconnect,
}

/// Powód braku połączenia (klient GG: kody 1–4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionError {
    /// Hub nie odpowiedział.
    Hub(String),
    /// Hub odpowiedział, że serwery nie działają albo nieczytelnie.
    HubNotOperating,
    /// Nie udało się połączyć z serwerem albo połączenie zerwane.
    Connection(String),
    /// Połączono z hubem, ale stan docelowy to „niedostępny”.
    Cancelled,
    /// Błąd protokołu (za duży pakiet).
    Protocol(String),
}

/// Powód odmowy logowania (klient GG).
pub mod login_reason {
    pub const PASSWORD: i32 = 1;
    pub const BLOCKED: i32 = 3;
    pub const DELETED: i32 = 5;
    pub const ACCOUNT: i32 = -1;
}

/// Stan kontaktu (`STATUS80` / `NOTIFY_REPLY80`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactStatus {
    pub uin: u32,
    pub status: u32,
    pub features: u32,
    pub remote_ip: u32,
    pub remote_port: u16,
    pub image_size: u8,
    /// Flagi stanu (np. 0x40014 – jak w libgadu `gg_notify_reply80.flags`).
    pub flags: u32,
    pub description: String,
}

/// Inna sesja tego numeru.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherSession {
    pub id: u64,
    pub addr: [u8; 4],
    pub flags: u32,
    pub features: u32,
    pub logon_time: u32,
    pub name: String,
}

/// Wiadomość tekstowa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMessage {
    /// Nadawca; przy `own` – odbiorca (rozmowa z osobą).
    pub user: Option<UserId>,
    pub conference: Option<u64>,
    /// Wysłana z innej sesji tego numeru.
    pub own: bool,
    pub seq: u32,
    /// Czas wysłania, ms od 1970.
    pub time_ms: u64,
    pub class_flags: u32,
    /// Treść; usunięta wiadomość – „Message deleted” (jak klient GG).
    pub text: Option<String>,
    pub xhtml: Option<String>,
    pub images: Vec<richtext::ImageRef>,
    pub formats: Vec<richtext::Format>,
    pub attachments: Vec<msg::Attachment>,
    pub mid: u64,
    pub cid: u64,
}

impl TextMessage {
    /// Style odcinków [`TextMessage::text`]: z atrybutów wiadomości, a bez nich – z XHTML.
    pub fn spans(&self) -> Vec<richtext::Span> {
        let text = self.text.as_deref().unwrap_or_default();
        let spans = richtext::spans(&self.formats, text.chars().count());
        match &self.xhtml {
            Some(html) if spans.is_empty() => richtext::xhtml_spans(html, text),
            _ => spans,
        }
    }
}

/// Zdarzenia sesji.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Hub wskazał serwer.
    ServerFound {
        host: String,
        port: u16,
        tls: bool,
    },
    /// Połączenie TCP/TLS gotowe, czekamy na powitanie.
    Connected,
    /// Zalogowano: numer (z serwera) i czas serwera (ms).
    LoggedIn {
        uin: u32,
        server_time_ms: u64,
    },
    LoginFailed {
        reason: i32,
    },
    /// Brak połączenia; `reconnect_in_ms` – kiedy następna próba (jeśli będzie).
    Disconnected {
        error: Option<ConnectionError>,
        reconnect_in_ms: Option<u64>,
    },
    /// Serwer kończy sesję (logowanie w innym miejscu albo za dużo prób).
    ServerDisconnecting,
    /// Własny stan zmieniony w innej sesji.
    OwnStatus(ContactStatus),
    Status(ContactStatus),
    Statuses(Vec<ContactStatus>),
    Message(TextMessage),
    /// Potwierdzenie wysłanej wiadomości.
    SendAck(msg::SrvAck),
    Typing {
        uin: u32,
        length: u16,
    },
    MultilogonInfo(Vec<OtherSession>),
    UserlistVersion(u32),
    UserData {
        kind: u32,
        users: Vec<(u32, Vec<(String, String)>)>,
    },
    ConferenceCreated {
        id: u64,
        seq: u32,
    },
    /// Wynik zaproszenia (0 – przyjęte; 1 uprawnienia, 2 klient, 3 serwer, 16 brak
    /// wzajemnej znajomości, 32 już zaproszony).
    ConferenceInviteResult {
        id: u64,
        code: u32,
    },
    ConferenceLeft {
        id: u64,
    },
    ConferenceInfo {
        id: u64,
        properties: Vec<(String, String)>,
        participants: Vec<(u32, u32)>,
    },
    ConferenceMembership(msg::SrvConferenceMembership),
    /// Liczba z pakietu 0x46 (znaczenie nieopisane).
    Unknown46(u32),
    UserApp {
        kind: u32,
        app: msg::SrvUserApp,
    },
    ServerEvent(msg::SrvEvent),
    AccessToken(String),
    MessageRead {
        forwarded: bool,
        read: msg::SrvMessageRead,
    },
    AccountSettings(Vec<(String, String, bool)>),
    ServerError(msg::SrvError),
    Sms {
        forwarded: bool,
        sms: msg::SrvSms,
    },
    Media {
        forwarded: bool,
        media: msg::SrvMedia,
    },
    EndpointControl {
        sound_notifications: Option<bool>,
        clean_chat_windows: Option<bool>,
    },
    MessageDeleted {
        kind: u32,
        delete: msg::SrvTextDelete,
    },
    ImageReceived {
        from: u32,
        image: richtext::Image,
    },
    /// Obrazek wysłany na prośbę rozmówcy.
    ImageSent {
        to: u32,
        key: ImageKey,
    },
    Pong {
        server_time: Option<u32>,
    },
    /// Pakiet nieobsługiwany (z nazwą z klienta GG, jeśli ją ma).
    Unknown {
        kind: u32,
        name: Option<&'static str>,
    },
    /// Pakiet znany, ale nieczytelny.
    Malformed {
        kind: u32,
    },
}

/// Faza połączenia (klient GG: 0 – rozłączony, 1 – łączenie, 2 – zalogowany).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Offline,
    Hub,
    Connecting,
    LoggingIn,
    Online,
}

/// Sesja.
#[derive(Debug)]
pub struct Session {
    cfg: Config,
    phase: Phase,
    /// Stan docelowy i opis (klient GG: `c1`, `C0`).
    target: u32,
    description: String,
    keep_status: bool,
    /// Stan bieżący (klient GG: `b1`).
    current: u32,
    server: Option<(String, u16, bool)>,
    decoder: Decoder,
    actions: VecDeque<Action>,
    events: VecDeque<Event>,
    seq: u32,
    uid: u64,
    /// Numer z `LOGIN_OK` (klient GG: `Q0`).
    own_uin: u32,
    reconnect_delay: u64,
    reconnect_at: Option<u64>,
    ping_deadline: Option<u64>,
    disconnect_at: Option<u64>,
    reconnect_allowed: bool,
    images: Images,
    /// Kolejka porcji obrazków (pakiety gotowe do wysłania), jej rozmiar i chwila następnej
    /// porcji pakietów.
    image_out: VecDeque<Vec<u8>>,
    image_out_bytes: usize,
    image_at: Option<u64>,
    /// Ostatnia znana chwila (z [`Session::receive`] i [`Session::tick`]).
    now: u64,
}

fn ms(seconds: u32) -> u64 {
    u64::from(seconds) * 1000
}

impl Session {
    pub fn new(cfg: Config) -> Self {
        let server = cfg.server.clone();
        Self {
            own_uin: cfg.uin,
            cfg,
            phase: Phase::Offline,
            target: u32::from(status::NOT_AVAIL),
            description: String::new(),
            keep_status: false,
            current: u32::from(status::NOT_AVAIL),
            server,
            decoder: Decoder::default(),
            actions: VecDeque::new(),
            events: VecDeque::new(),
            seq: 0,
            uid: 0,
            reconnect_delay: RECONNECT_FIRST_MS,
            reconnect_at: None,
            ping_deadline: None,
            disconnect_at: None,
            reconnect_allowed: false,
            images: Images::default(),
            image_out: VecDeque::new(),
            image_out_bytes: 0,
            image_at: None,
            now: 0,
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    pub fn config_mut(&mut self) -> &mut Config {
        &mut self.cfg
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn is_online(&self) -> bool {
        self.phase == Phase::Online
    }

    /// Bieżący stan własny.
    pub fn status(&self) -> u32 {
        self.current
    }

    pub fn poll_action(&mut self) -> Option<Action> {
        self.actions.pop_front()
    }

    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Najbliższa chwila, w której trzeba wywołać [`Session::tick`].
    pub fn next_timeout(&self) -> Option<u64> {
        [
            self.reconnect_at,
            self.ping_deadline,
            self.disconnect_at,
            self.image_at,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn send(&mut self, kind: u32, body: &[u8]) {
        self.actions.push_back(Action::Send(encode(kind, body)));
    }

    fn next_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1).max(1);
        self.seq
    }

    fn next_uid(&mut self) -> u64 {
        self.uid = self.uid.wrapping_add(1);
        self.uid
    }

    fn ack(&mut self, kind: u32, seq: u32, understood: bool) {
        self.send(client::ACK, &msg::cli_ack(kind, seq, understood));
    }

    // -----------------------------------------------------------------------------------
    // Stan i łączenie
    // -----------------------------------------------------------------------------------

    /// Ustawia stan (klient GG: jedna funkcja do łączenia, zmiany stanu i rozłączania).
    /// `keep` – „bez zmiany” (serwer zostawia stan z poprzedniej sesji, opis pomijany);
    /// `logout_flags` – pole 4 `CliStatusChange`.
    pub fn set_status(
        &mut self,
        code: u32,
        description: &str,
        keep: bool,
        logout_flags: u64,
        now: u64,
    ) {
        let description = status::clip_description(description).to_owned();
        self.target = status::wire(code, &description) & !status::DESCR_MASK;
        self.description = description;
        self.keep_status = keep;
        self.reconnect_at = None;
        if status::is_online(self.target as u8) {
            self.reconnect_allowed = self.cfg.auto_reconnect;
            match self.phase {
                Phase::Offline => {
                    self.reconnect_delay = RECONNECT_FIRST_MS;
                    self.start(now);
                }
                Phase::Online => {
                    self.status_change(logout_flags);
                    self.current = self.target;
                }
                _ => {}
            }
        } else if self.phase != Phase::Offline {
            self.reconnect_allowed = false;
            if self.phase == Phase::Online {
                self.status_change(logout_flags);
            }
            self.current = self.target;
            self.disconnect_at = Some(now + LOGOUT_DELAY_MS);
        }
    }

    /// Połączenie: z hubem, chyba że serwer jest już znany.
    fn start(&mut self, _now: u64) {
        self.decoder.clear();
        if let Some((host, port, tls)) = self.server.clone() {
            self.phase = Phase::Connecting;
            self.actions.push_back(Action::Connect { host, port, tls });
        } else {
            self.phase = Phase::Hub;
            let url = hub::request_url(&self.cfg.hub_url, &self.cfg.user_agent, self.cfg.uin);
            self.actions.push_back(Action::HubRequest { url });
        }
    }

    /// Odpowiedź hubu (treść albo błąd sieci).
    pub fn hub_reply(&mut self, reply: Result<&str, String>, now: u64) {
        if self.phase != Phase::Hub {
            return;
        }
        match reply.map(hub::parse_reply) {
            Err(e) => self.fail(ConnectionError::Hub(e), now),
            Ok(None) => self.fail(ConnectionError::HubNotOperating, now),
            Ok(Some(s)) => {
                self.server = Some((s.host.clone(), s.port, s.tls));
                self.events.push_back(Event::ServerFound {
                    host: s.host.clone(),
                    port: s.port,
                    tls: s.tls,
                });
                if status::is_online(self.target as u8) {
                    self.phase = Phase::Connecting;
                    self.actions.push_back(Action::Connect {
                        host: s.host,
                        port: s.port,
                        tls: s.tls,
                    });
                } else {
                    self.fail(ConnectionError::Cancelled, now);
                }
            }
        }
    }

    /// Połączenie z serwerem gotowe.
    pub fn connected(&mut self) {
        if self.phase == Phase::Connecting {
            self.phase = Phase::LoggingIn;
            self.decoder.clear();
            self.events.push_back(Event::Connected);
        }
    }

    /// Połączenie zamknięte albo nieudane (`error` – opis błędu).
    pub fn disconnected(&mut self, error: Option<String>, now: u64) {
        if self.phase == Phase::Offline {
            return;
        }
        // Nieudane połączenie z serwerem – następnym razem pytamy hub.
        if self.phase == Phase::Connecting && self.cfg.server.is_none() {
            self.server = None;
        }
        let err = error.map(ConnectionError::Connection);
        self.fail_opt(err, now);
    }

    fn fail(&mut self, error: ConnectionError, now: u64) {
        self.fail_opt(Some(error), now);
    }

    fn fail_opt(&mut self, error: Option<ConnectionError>, now: u64) {
        self.phase = Phase::Offline;
        self.decoder.clear();
        self.ping_deadline = None;
        self.disconnect_at = None;
        self.images.clear();
        self.image_out.clear();
        self.image_out_bytes = 0;
        self.image_at = None;
        self.current = if self.current as u8 == status::NOT_AVAIL_DESCR {
            u32::from(status::NOT_AVAIL_DESCR)
        } else {
            u32::from(status::NOT_AVAIL)
        };
        let reconnect = self.reconnect_allowed && status::is_online(self.target as u8);
        let delay = reconnect.then_some(self.reconnect_delay);
        if let Some(d) = delay {
            self.reconnect_at = Some(now + d);
            self.reconnect_delay = (d * 2).min(RECONNECT_MAX_MS);
        }
        self.events.push_back(Event::Disconnected {
            error,
            reconnect_in_ms: delay,
        });
    }

    /// Zegar: ponowne łączenie, strażnik pinga, rozłączenie po wylogowaniu.
    pub fn tick(&mut self, now: u64) {
        self.now = self.now.max(now);
        self.images.prune(self.now);
        if self.image_at.is_some_and(|t| now >= t) {
            self.image_at = None;
            self.pump_images(now);
        }
        if self.reconnect_at.is_some_and(|t| now >= t) {
            self.reconnect_at = None;
            if self.phase == Phase::Offline && status::is_online(self.target as u8) {
                // Klient GG łączy się ponownie ze stanem „bez zmiany”.
                self.keep_status = true;
                self.start(now);
            }
        }
        if self.ping_deadline.is_some_and(|t| now >= t) {
            self.ping_deadline = None;
            self.actions.push_back(Action::Disconnect);
        }
        if self.disconnect_at.is_some_and(|t| now >= t) {
            self.disconnect_at = None;
            self.actions.push_back(Action::Disconnect);
        }
    }

    /// Ping (klient GG wysyła go z zegara systemu); brak odpowiedzi przez
    /// [`PING_WATCHDOG_MS`] – rozłączenie.
    pub fn ping(&mut self, now: u64) {
        if self.phase == Phase::Online {
            self.send(client::PING, &[]);
            self.ping_deadline = Some(now + PING_WATCHDOG_MS);
        }
    }

    /// Zrywa połączenie bez wylogowania i bez ponawiania.
    pub fn close(&mut self) {
        self.reconnect_allowed = false;
        self.reconnect_at = None;
        if self.phase != Phase::Offline {
            self.actions.push_back(Action::Disconnect);
        }
    }

    // -----------------------------------------------------------------------------------
    // Odbiór
    // -----------------------------------------------------------------------------------

    /// Dane z gniazda.
    pub fn receive(&mut self, data: &[u8], now: u64) {
        self.now = self.now.max(now);
        self.decoder.push(data);
        loop {
            match self.decoder.next_packet() {
                Ok(Some(p)) => {
                    // Każdy pakiet zatrzymuje strażnika pinga.
                    self.ping_deadline = None;
                    self.handle(p, now);
                }
                Ok(None) => return,
                Err(e) => {
                    self.actions.push_back(Action::Disconnect);
                    self.fail(ConnectionError::Protocol(format!("pakiet {} B", e.0)), now);
                    return;
                }
            }
        }
    }

    fn malformed(&mut self, kind: u32) {
        self.events.push_back(Event::Malformed { kind });
    }

    fn handle(&mut self, p: Packet, now: u64) {
        let b = &p.body[..];
        let k = p.kind;
        if self.phase == Phase::LoggingIn {
            match k {
                server::WELCOME => return self.welcome(le32(b, 0).map(|seed| (seed, None)), now),
                server::WELCOME_PROTO => {
                    let w = msg::SrvWelcome::decode(b).map(|w| (w.seed, w.magic_response()));
                    return self.welcome(w, now);
                }
                server::LOGIN_OK => return self.login_ok(b),
                server::LOGIN80_FAILED => {
                    return self.login_failed(le32(b, 0).map_or(0, |r| r as i32), now);
                }
                server::LOGIN_FAILED_PROTO => {
                    let r = msg::SrvLoginFailed::decode(b).map_or(0, |f| f.reason);
                    return self.login_failed(r, now);
                }
                _ => {}
            }
        }
        match k {
            server::PONG => self.events.push_back(Event::Pong { server_time: None }),
            server::PONG110 => self.events.push_back(Event::Pong {
                server_time: msg::srv_pong(b),
            }),
            server::DISCONNECTING => {
                self.reconnect_allowed = false;
                self.events.push_back(Event::ServerDisconnecting);
                self.actions.push_back(Action::Disconnect);
                self.current = u32::from(status::NOT_AVAIL);
            }
            server::DISCONNECT_ACK => {
                self.reconnect_allowed = false;
                self.actions.push_back(Action::Disconnect);
            }
            server::DCC7_NEW => {
                // Klient GG od razu odrzuca: numer z pozycji 8, identyfikator, powód 6.
                if let (Some(id), Some(uin)) = (le64(b, 0), le32(b, 8)) {
                    let mut body = uin.to_le_bytes().to_vec();
                    body.extend_from_slice(&id.to_le_bytes());
                    body.extend_from_slice(&6u32.to_le_bytes());
                    self.send(client::DCC7_REJECT, &body);
                }
            }
            server::TYPING_NOTIFICATION => match (le16(b, 0), le32(b, 2)) {
                (Some(length), Some(uin)) => self.events.push_back(Event::Typing { uin, length }),
                _ => self.malformed(k),
            },
            server::CHAT_LEFT => match le64(b, 0) {
                Some(id) => self.events.push_back(Event::ConferenceLeft { id }),
                None => self.malformed(k),
            },
            server::UIN_INFO => {}
            server::STATUS80 => match read_status(b, 0) {
                Some((s, _)) => {
                    if s.uin == self.own_uin {
                        self.current = s.status;
                        self.description = s.description.clone();
                        self.events.push_back(Event::OwnStatus(s));
                    } else {
                        self.events.push_back(Event::Status(s));
                    }
                }
                None => self.malformed(k),
            },
            server::NOTIFY_REPLY80 => {
                let mut at = 0;
                let mut list = Vec::new();
                while at < b.len() {
                    let Some((s, n)) = read_status(b, at) else {
                        break;
                    };
                    list.push(s);
                    at += n;
                }
                self.events.push_back(Event::Statuses(list));
            }
            server::MULTILOGON_INFO => match read_multilogon(b) {
                Some(l) => self.events.push_back(Event::MultilogonInfo(l)),
                None => self.malformed(k),
            },
            server::USERLIST100_VERSION => match le32(b, 0) {
                Some(v) => self.events.push_back(Event::UserlistVersion(v)),
                None => self.malformed(k),
            },
            server::USER_DATA => match read_user_data(b) {
                Some((kind, users)) => self.events.push_back(Event::UserData { kind, users }),
                None => self.malformed(k),
            },
            server::CHAT_CREATED => match (le64(b, 0), le32(b, 8)) {
                (Some(id), Some(seq)) => {
                    self.events.push_back(Event::ConferenceCreated { id, seq })
                }
                _ => self.malformed(k),
            },
            server::UNKNOWN_46 => match le32(b, 0) {
                Some(v) => self.events.push_back(Event::Unknown46(v)),
                None => self.malformed(k),
            },
            server::CHAT_INVITE_RESULT => match (le64(b, 0), le32(b, 12)) {
                (Some(id), Some(code)) => self
                    .events
                    .push_back(Event::ConferenceInviteResult { id, code }),
                _ => self.malformed(k),
            },
            server::CONFERENCE_INFO => match read_conference_info(b) {
                Some(e) => self.events.push_back(e),
                None => self.malformed(k),
            },
            server::TEXT
            | server::FORWARDED_TEXT
            | server::CONFERENCE_TEXT
            | server::CONFERENCE_FORWARDED_TEXT => self.text(k, b),
            server::ACK => match msg::SrvAck::decode(b) {
                Some(a) => {
                    self.note_mid(a.mid);
                    self.events.push_back(Event::SendAck(a));
                }
                None => self.malformed(k),
            },
            server::USER_APP
            | server::FORWARDED_USER_APP
            | server::CONFERENCE_USER_APP
            | server::CONFERENCE_FORWARDED_USER_APP => match msg::SrvUserApp::decode(b, k) {
                Some(app) => {
                    let seq = app.seq;
                    self.events.push_back(Event::UserApp { kind: k, app });
                    self.ack(ack::USER_APP, seq, false);
                }
                None => self.malformed(k),
            },
            server::EVENT => match msg::SrvEvent::decode(b) {
                Some(e) => {
                    let (seq, json) = (e.seq, e.kind == 2);
                    self.events.push_back(Event::ServerEvent(e));
                    self.ack(ack::EVENT, seq, json);
                }
                None => self.malformed(k),
            },
            server::ACCESS_TOKEN => match msg::srv_access_token(b) {
                Some(t) => self.events.push_back(Event::AccessToken(t)),
                None => self.malformed(k),
            },
            server::FORWARDED_MESSAGE_READ | server::MESSAGE_READ => {
                let forwarded = k == server::FORWARDED_MESSAGE_READ;
                match msg::SrvMessageRead::decode(b, forwarded) {
                    Some(read) => self
                        .events
                        .push_back(Event::MessageRead { forwarded, read }),
                    None => self.malformed(k),
                }
            }
            server::ACCOUNT_SETTINGS => match msg::srv_account_settings(b) {
                Some(s) => self.events.push_back(Event::AccountSettings(s)),
                None => self.malformed(k),
            },
            server::CONFERENCE_MEMBERSHIP => match msg::SrvConferenceMembership::decode(b) {
                Some(m) => {
                    let seq = m.seq;
                    self.events.push_back(Event::ConferenceMembership(m));
                    self.ack(ack::CONFERENCE_MEMBERSHIP, seq, true);
                }
                None => self.malformed(k),
            },
            server::ERROR => match msg::SrvError::decode(b) {
                Some(e) => {
                    let seq = e.seq;
                    self.events.push_back(Event::ServerError(e));
                    self.ack(ack::ERROR, seq, true);
                }
                None => self.malformed(k),
            },
            server::SMS | server::FORWARDED_SMS => match msg::SrvSms::decode(b) {
                Some(sms) => {
                    let seq = sms.seq;
                    self.note_mid(sms.mid);
                    self.ack(ack::SMS, seq, true);
                    self.events.push_back(Event::Sms {
                        forwarded: k == server::FORWARDED_SMS,
                        sms,
                    });
                }
                None => self.malformed(k),
            },
            server::MEDIA | server::FORWARDED_MEDIA => match msg::SrvMedia::decode(b) {
                Some(media) => {
                    let seq = media.seq;
                    self.note_mid(media.mid);
                    self.events.push_back(Event::Media {
                        forwarded: k == server::FORWARDED_MEDIA,
                        media,
                    });
                    self.ack(ack::MEDIA, seq, false);
                }
                None => self.malformed(k),
            },
            server::ENDPOINT_CONTROL => match msg::srv_endpoint_control(b) {
                Some((s, c)) => self.events.push_back(Event::EndpointControl {
                    sound_notifications: s,
                    clean_chat_windows: c,
                }),
                None => self.malformed(k),
            },
            server::TEXT_DELETE
            | server::FORWARDED_TEXT_DELETE
            | server::CONFERENCE_TEXT_DELETE
            | server::CONFERENCE_FORWARDED_TEXT_DELETE => match msg::SrvTextDelete::decode(b) {
                Some(d) => {
                    let seq = d.seq;
                    self.events
                        .push_back(Event::MessageDeleted { kind: k, delete: d });
                    self.ack(ack::DELETE, seq, true);
                }
                None => self.malformed(k),
            },
            other => self.events.push_back(Event::Unknown {
                kind: other,
                name: server::unhandled_name(other),
            }),
        }
    }

    fn welcome(&mut self, w: Option<(u32, Option<u32>)>, now: u64) {
        let Some((_seed, magic)) = w else {
            self.malformed(server::WELCOME);
            self.actions.push_back(Action::Disconnect);
            return;
        };
        self.reconnect_delay = RECONNECT_FIRST_MS;
        if !status::is_online(self.target as u8) {
            self.actions.push_back(Action::Disconnect);
            let _ = now;
            return;
        }
        let tls = self.server.as_ref().is_some_and(|s| s.2);
        let (code, description) =
            status::login_code(self.target, &self.description, self.keep_status);
        let login = msg::CliLogin {
            zone: "pl".into(),
            user: self.cfg.login_id(),
            hash_algorithm: Some(HASH_PLAIN),
            user_agent: self.cfg.user_agent.clone(),
            status: code,
            description: description.map(str::to_owned),
            login_token: self.cfg.login_token.clone(),
            magic_response: magic,
            version64: Some(self.cfg.version64 | if tls { VERSION64_TLS } else { 0 }),
            capabilities64: Some(self.cfg.capabilities64),
            last_known_msg_id: Some(self.cfg.last_known_msg_id).filter(|m| *m != 0),
            installation_id: self
                .cfg
                .installation_id
                .clone()
                .filter(|s| !s.trim().is_empty()),
            push_settings: self.cfg.push.clone().filter(|p| !p.push_id.is_empty()),
            language: self.cfg.language.clone().filter(|s| !s.trim().is_empty()),
            uid: self.cfg.uid.clone().filter(|s| !s.trim().is_empty()),
            password: Some(self.cfg.password.0.clone()).filter(|p| !p.is_empty()),
        };
        self.send(client::LOGIN, &login.encode());
    }

    fn login_ok(&mut self, b: &[u8]) {
        let ok = msg::SrvLoginOk::decode(b);
        if let Some(u) = ok.as_ref().and_then(|o| o.uin) {
            self.own_uin = u;
            // login tekstowy: dalej (hub, ponowne logowanie) już numerem
            if self.cfg.uin == 0 {
                self.cfg.uin = u;
            }
        }
        self.phase = Phase::Online;
        self.keep_status = false;
        self.current = self.target;
        if !self.cfg.contacts.is_empty() {
            let list: Vec<(UserId, u32)> = self
                .cfg
                .contacts
                .iter()
                .map(|(u, g)| (UserId::Uin(*u), *g))
                .collect();
            self.send(client::NOTIFY, &msg::cli_notify(&list));
        }
        self.events.push_back(Event::LoggedIn {
            uin: self.own_uin,
            server_time_ms: ok.and_then(|o| o.time).map_or(0, ms),
        });
    }

    fn login_failed(&mut self, reason: i32, now: u64) {
        self.reconnect_allowed = false;
        self.events.push_back(Event::LoginFailed { reason });
        self.actions.push_back(Action::Disconnect);
        let _ = now;
    }

    fn note_mid(&mut self, mid: u64) {
        if mid > self.cfg.last_known_msg_id {
            self.cfg.last_known_msg_id = mid;
        }
    }

    fn text(&mut self, k: u32, b: &[u8]) {
        let Some(t) = msg::SrvText::decode(b) else {
            return self.malformed(k);
        };
        let conference = matches!(
            k,
            server::CONFERENCE_TEXT | server::CONFERENCE_FORWARDED_TEXT
        );
        let own = matches!(
            k,
            server::FORWARDED_TEXT | server::CONFERENCE_FORWARDED_TEXT
        );
        self.note_mid(t.mid);
        let text = if t.deleted() {
            Some("Message deleted".to_owned())
        } else {
            t.text.as_ref().map(|s| s.trim().to_owned())
        };
        let mut rich = t
            .rich_text
            .as_deref()
            .map(richtext::parse)
            .unwrap_or_default();
        // Treść traci białe znaki z początku – pozycje atrybutów przesuwają się razem z nią.
        let cut = t
            .text
            .as_deref()
            .map_or(0, |s| s.chars().count() - s.trim_start().chars().count());
        let cut = u16::try_from(cut).unwrap_or(u16::MAX);
        for f in &mut rich.formats {
            f.position = f.position.saturating_sub(cut);
        }
        for i in &mut rich.images {
            i.position = i.position.saturating_sub(cut);
        }
        let peer = t.user.as_ref().and_then(UserId::uin);
        for i in &rich.images {
            self.images.expect(i.key, self.now);
        }
        // Obrazki (prośba albo porcja) – tylko w rozmowie z osobą.
        if let (Some(from), false) = (peer, conference) {
            // Obrazek zapominany dopiero po udanym dodaniu porcji do kolejki – przy pełnej
            // rozmówca może poprosić ponownie.
            if let Some(key) = rich.image_request
                && let Some(packets) = self.images.request(from, key, self.now)
                && self.queue_image(packets)
            {
                self.images.sent(from, key);
                self.events.push_back(Event::ImageSent { to: from, key });
            }
            if let Some((key, name, chunk)) = rich.image_part.clone()
                && let Some(image) = self.images.part(key, name, &chunk, self.now)
            {
                self.events.push_back(Event::ImageReceived { from, image });
            }
        }
        let kind = if conference {
            ack::CONFERENCE_TEXT
        } else {
            ack::TEXT
        };
        if text.as_deref().is_none_or(str::is_empty) && rich.images.is_empty() {
            // Klient GG: pusta wiadomość (np. tylko dane obrazka) – potwierdzenie bez zdarzenia.
            self.ack(kind, t.seq, false);
            return;
        }
        self.ack(kind, t.seq, true);
        self.events.push_back(Event::Message(TextMessage {
            user: t.user,
            conference: t.conference,
            own,
            seq: t.seq,
            time_ms: ms(t.time),
            class_flags: t.class_flags,
            text,
            xhtml: t.xhtml,
            images: rich.images,
            formats: rich.formats,
            attachments: t.attachments,
            mid: t.mid,
            cid: t.cid,
        }));
    }

    // -----------------------------------------------------------------------------------
    // Wysyłanie
    // -----------------------------------------------------------------------------------

    fn status_change(&mut self, logout_flags: u64) {
        let (code, description) =
            status::login_code(self.target, &self.description, self.keep_status);
        let body = msg::cli_status_change(code, description, self.cfg.capabilities64, logout_flags);
        self.send(client::STATUS_CHANGE, &body);
    }

    /// Wiadomość do osoby (pole 5 – zwykły tekst jak w kliencie GG). Zwraca numer pakietu.
    pub fn send_text(&mut self, to: u32, text: &str) -> Option<u32> {
        self.send_text_to(&UserId::Uin(to), text)
    }

    /// Wiadomość do użytkownika dowolnego rodzaju (np. telefon).
    pub fn send_text_to(&mut self, to: &UserId, text: &str) -> Option<u32> {
        if self.phase != Phase::Online {
            return None;
        }
        let seq = self.next_seq();
        let uid = self.next_uid();
        self.send(client::TEXT, &msg::cli_text(to, seq, text, uid));
        Some(seq)
    }

    /// Wiadomość w konferencji.
    pub fn send_conference_text(&mut self, conference: u64, text: &str) -> Option<u32> {
        if self.phase != Phase::Online {
            return None;
        }
        let seq = self.next_seq();
        let uid = self.next_uid();
        self.send(
            client::CONFERENCE_TEXT,
            &msg::cli_conference_text(conference, seq, text, uid),
        );
        Some(seq)
    }

    pub fn delete_text(&mut self, to: u32, cid: u64, mid: u64) -> Option<u32> {
        self.online()?;
        let seq = self.next_seq();
        self.send(
            client::TEXT_DELETE,
            &msg::cli_text_delete(&UserId::Uin(to), seq, cid, mid),
        );
        Some(seq)
    }

    pub fn delete_conference_text(&mut self, conference: u64, cid: u64, mid: u64) -> Option<u32> {
        self.online()?;
        let seq = self.next_seq();
        self.send(
            client::CONFERENCE_TEXT_DELETE,
            &msg::cli_conference_text_delete(conference, seq, cid, mid),
        );
        Some(seq)
    }

    fn online(&self) -> Option<()> {
        (self.phase == Phase::Online).then_some(())
    }

    /// Przeczytano wiadomości od osoby do `mid`.
    pub fn mark_read(&mut self, uin: u32, mid: u64) -> Option<()> {
        self.online()?;
        let who = Interlocutor::user(uin);
        self.send(
            client::MESSAGE_READ,
            &msg::cli_message_read(msg::read::USER, mid, Some(&who)),
        );
        Some(())
    }

    /// Przeczytano wiadomości konferencji do `mid`.
    pub fn mark_conference_read(&mut self, conference: u64, mid: u64) -> Option<()> {
        self.online()?;
        let who = Interlocutor::conference(conference);
        self.send(
            client::MESSAGE_READ,
            &msg::cli_message_read(msg::read::CONFERENCE, mid, Some(&who)),
        );
        Some(())
    }

    /// Przeczytano wszystko do `mid` (klient GG: rodzaj 6 bez rozmówcy).
    pub fn mark_all_read(&mut self, mid: u64) -> Option<()> {
        self.online()?;
        self.send(
            client::MESSAGE_READ,
            &msg::cli_message_read(msg::read::ALL, mid, None),
        );
        Some(())
    }

    /// Powiadomienie o pisaniu: rodzaj/długość (klient GG: `u16`) i numer.
    pub fn typing(&mut self, to: u32, length: u16) -> Option<()> {
        self.online()?;
        let mut body = length.to_le_bytes().to_vec();
        body.extend_from_slice(&to.to_le_bytes());
        self.send(client::TYPING_NOTIFICATION, &body);
        Some(())
    }

    /// Lista do powiadomień o stanie (klient GG wysyła ją po zalogowaniu; zapisywana też
    /// w ustawieniach na następne logowania).
    pub fn notify(&mut self, contacts: Vec<(u32, u32)>) -> Option<()> {
        self.cfg.contacts = contacts;
        self.online()?;
        let list: Vec<(UserId, u32)> = self
            .cfg
            .contacts
            .iter()
            .map(|(u, g)| (UserId::Uin(*u), *g))
            .collect();
        self.send(client::NOTIFY, &msg::cli_notify(&list));
        Some(())
    }

    /// Dopisanie bitów rodzaju kontaktu (`ADD_NOTIFY`); nieznany numer trafia do listy
    /// powiadomień. Lista w ustawieniach zmienia się także bez połączenia.
    pub fn add_notify(&mut self, uin: u32, kind: u8) -> Option<()> {
        match self.cfg.contacts.iter_mut().find(|(u, _)| *u == uin) {
            Some((_, t)) => *t |= u32::from(kind),
            None => self.cfg.contacts.push((uin, u32::from(kind))),
        }
        self.online()?;
        self.send(client::ADD_NOTIFY, &msg::cli_notify_change(uin, kind));
        Some(())
    }

    /// Zdjęcie bitów rodzaju kontaktu (`REMOVE_NOTIFY`); numer bez bitów wypada z listy.
    pub fn remove_notify(&mut self, uin: u32, kind: u8) -> Option<()> {
        for (u, t) in &mut self.cfg.contacts {
            if *u == uin {
                *t &= !u32::from(kind);
            }
        }
        self.cfg.contacts.retain(|(_, t)| *t != 0);
        self.online()?;
        self.send(client::REMOVE_NOTIFY, &msg::cli_notify_change(uin, kind));
        Some(())
    }

    /// Ignorowanie numeru w sesji (bit [`crate::messages::notify_type::IGNORED`]); na liście
    /// kontaktów ignorowanie to grupa 1 – [`crate::services::contact_list::ignore`].
    pub fn set_ignored(&mut self, uin: u32, ignored: bool) -> Option<()> {
        let bit = msg::notify_type::IGNORED;
        if ignored {
            self.add_notify(uin, bit)
        } else {
            self.remove_notify(uin, bit)
        }
    }

    /// Aktywność użytkownika (`CliUserAction`, pusty).
    pub fn user_action(&mut self) -> Option<()> {
        self.online()?;
        self.send(client::USER_ACTION, &[]);
        Some(())
    }

    pub fn push_settings(&mut self, p: PushSettings) -> Option<()> {
        self.cfg.push = Some(p.clone());
        self.online()?;
        self.send(client::PUSH_SETTINGS, &msg::cli_push_settings(&p));
        Some(())
    }

    /// Dane aplikacji do osoby (klient GG: JSON rozmowy wideo, flagi = własny numer).
    pub fn user_app(&mut self, to: u32, flags: u32, data: &[u8]) -> Option<u32> {
        self.online()?;
        let seq = self.next_seq();
        self.send(
            client::USER_APP,
            &msg::cli_user_app(&UserId::Uin(to), flags, seq, data),
        );
        Some(seq)
    }

    pub fn conference_user_app(&mut self, conference: u64, flags: u32, data: &[u8]) -> Option<u32> {
        self.online()?;
        let seq = self.next_seq();
        self.send(
            client::CONFERENCE_USER_APP,
            &msg::cli_conference_user_app(conference, flags, seq, data),
        );
        Some(seq)
    }

    /// Nowa konferencja z właściwościami i uczestnikami (`CliConferenceCreateInvite`).
    pub fn create_conference(
        &mut self,
        properties: &[(&str, &str)],
        members: &[u32],
    ) -> Option<u32> {
        self.online()?;
        let seq = self.next_seq();
        self.send(
            client::CONFERENCE_CREATE_INVITE,
            &msg::cli_conference_create_invite(seq, properties, members),
        );
        Some(seq)
    }

    /// Zaproszenie do konferencji: identyfikator, numer, liczba, (numer, 0x1e)…
    pub fn invite(&mut self, conference: u64, uins: &[u32]) -> Option<u32> {
        self.online()?;
        let seq = self.next_seq();
        let mut body = conference.to_le_bytes().to_vec();
        body.extend_from_slice(&seq.to_le_bytes());
        body.extend_from_slice(&(uins.len() as u32).to_le_bytes());
        for u in uins {
            body.extend_from_slice(&u.to_le_bytes());
            body.extend_from_slice(&0x1eu32.to_le_bytes());
        }
        self.send(client::CONFERENCE_INVITE, &body);
        Some(seq)
    }

    /// Dołączenie do konferencji (klient GG po zalogowaniu i przy otwarciu: identyfikator,
    /// własny numer).
    pub fn join_conference(&mut self, conference: u64) -> Option<()> {
        self.online()?;
        let mut body = conference.to_le_bytes().to_vec();
        body.extend_from_slice(&self.own_uin.to_le_bytes());
        self.send(client::CONFERENCE_JOIN, &body);
        Some(())
    }

    /// Wyjście z konferencji (identyfikator, własny numer).
    pub fn leave_conference(&mut self, conference: u64) -> Option<()> {
        self.online()?;
        let mut body = conference.to_le_bytes().to_vec();
        body.extend_from_slice(&self.own_uin.to_le_bytes());
        self.send(client::CONFERENCE_LEAVE, &body);
        Some(())
    }

    /// Usunięcie uczestnika: identyfikator, numer pakietu, numer, tekst (długość + UTF-8).
    pub fn remove_from_conference(
        &mut self,
        conference: u64,
        uin: u32,
        reason: &str,
    ) -> Option<u32> {
        self.online()?;
        let seq = self.next_seq();
        let mut body = conference.to_le_bytes().to_vec();
        body.extend_from_slice(&seq.to_le_bytes());
        body.extend_from_slice(&uin.to_le_bytes());
        body.extend_from_slice(&(reason.len() as u32).to_le_bytes());
        body.extend_from_slice(reason.as_bytes());
        self.send(client::CONFERENCE_REMOVE, &body);
        Some(seq)
    }

    /// Wylogowanie innej sesji tego numeru (identyfikator z [`Event::MultilogonInfo`];
    /// pakiet z libgadu – klient GG na Androida go nie wysyła).
    pub fn multilogon_disconnect(&mut self, id: u64) -> Option<()> {
        self.online()?;
        self.send(0x62, &id.to_le_bytes());
        Some(())
    }

    /// Własny obrazek – wysyłany, gdy rozmówca o niego poprosi (czeka do
    /// [`richtext::OWN_TTL_MS`]; ponad [`richtext::MAX_OWN`] najstarszy jest zapominany). Pusty
    /// albo większy niż [`richtext::MAX_IMAGE`] – `None`.
    pub fn register_image(&mut self, name: &str, data: Vec<u8>) -> Option<ImageKey> {
        self.images.register(name, data, self.now)
    }

    /// Wiadomość z formatowaniem (pogrubienie, kursywa, podkreślenie, kolor – flagi
    /// [`richtext::flag`]; pozycje w znakach tekstu) do osoby. Zwraca numer pakietu.
    pub fn send_formatted(
        &mut self,
        to: u32,
        text: &str,
        formats: &[richtext::Format],
    ) -> Option<u32> {
        self.send_rich(Some(to), None, text, formats, &[])
    }

    /// Wiadomość z formatowaniem w konferencji.
    pub fn send_conference_formatted(
        &mut self,
        conference: u64,
        text: &str,
        formats: &[richtext::Format],
    ) -> Option<u32> {
        self.send_rich(None, Some(conference), text, formats, &[])
    }

    /// Wiadomość z obrazkiem do osoby: zapowiedź w treści (pole 7, XHTML), dane – porcjami,
    /// gdy odbiorca o nie poprosi (raz). Obrazek stoi za tekstem. Zwraca numer pakietu i klucz.
    pub fn send_image(
        &mut self,
        to: u32,
        text: &str,
        file_name: &str,
        data: Vec<u8>,
    ) -> Option<(u32, ImageKey)> {
        self.online()?;
        if to == 0 {
            return None;
        }
        let key = self.images.register(file_name, data, self.now)?;
        let position = u16::try_from(text.chars().count()).ok()?;
        let refs = [richtext::ImageRef { position, key }];
        Some((self.send_rich(Some(to), None, text, &[], &refs)?, key))
    }

    /// Wiadomość z obrazkiem w konferencji: dane dostaje każdy uczestnik, który o nie poprosi
    /// (raz), przez [`richtext::OWN_TTL_MS`].
    pub fn send_conference_image(
        &mut self,
        conference: u64,
        text: &str,
        file_name: &str,
        data: Vec<u8>,
    ) -> Option<(u32, ImageKey)> {
        self.online()?;
        let key = self.images.register_shared(file_name, data, self.now)?;
        let position = u16::try_from(text.chars().count()).ok()?;
        let refs = [richtext::ImageRef { position, key }];
        Some((
            self.send_rich(None, Some(conference), text, &[], &refs)?,
            key,
        ))
    }

    /// Wiadomość z kilkoma obrazkami (album) do osoby albo do konferencji (`conference`):
    /// zapowiedzi wszystkich za tekstem, w kolejności; dane każdego – na prośbę odbiorcy, jak
    /// w [`Session::send_image`] i [`Session::send_conference_image`]. Obrazek pusty, za duży
    /// albo więcej niż [`richtext::MAX_SEND_IMAGES`] obrazków – `None` i nic nie idzie. Zwraca
    /// numer pakietu i klucze.
    ///
    /// **Uwaga:** klient GG nie wysyła własnych obrazków starym formatem – każdy obrazek to
    /// setki pakietów porcji, a kilkadziesiąt zdjęć serwer GG bierze za zalew i zrywa
    /// połączenie (mimo ograniczenia tempa). Nowe wysyłki – przez Dysk GG
    /// ([`crate::services::outbox::Outbox`]); ta funkcja zostaje dla odbiorców bez podglądu
    /// odnośników.
    pub fn send_images(
        &mut self,
        to: Option<u32>,
        conference: Option<u64>,
        text: &str,
        images: Vec<(String, Vec<u8>)>,
    ) -> Option<(u32, Vec<ImageKey>)> {
        self.online()?;
        let shared = match (to, conference) {
            (Some(to), None) if to != 0 => false,
            (None, Some(_)) => true,
            _ => return None,
        };
        if images.len() > richtext::MAX_SEND_IMAGES {
            return None;
        }
        let position = u16::try_from(text.chars().count()).ok()?;
        let keys = self.images.register_many(images, shared, self.now)?;
        let refs: Vec<richtext::ImageRef> = keys
            .iter()
            .map(|&key| richtext::ImageRef { position, key })
            .collect();
        Some((self.send_rich(to, conference, text, &[], &refs)?, keys))
    }

    fn send_rich(
        &mut self,
        to: Option<u32>,
        conference: Option<u64>,
        text: &str,
        formats: &[richtext::Format],
        images: &[richtext::ImageRef],
    ) -> Option<u32> {
        self.online()?;
        let len = text.chars().count();
        let fits = |p: u16| usize::from(p) <= len;
        if !formats.iter().all(|f| fits(f.position)) || !images.iter().all(|i| fits(i.position)) {
            return None;
        }
        let rich = msg::Rich {
            text,
            formats,
            images,
        };
        let seq = self.next_seq();
        let uid = self.next_uid();
        match (to, conference) {
            (Some(to), _) if to != 0 => self.send(
                client::TEXT,
                &msg::cli_text_rich(&UserId::Uin(to), seq, &rich, uid),
            ),
            (None, Some(c)) => self.send(
                client::CONFERENCE_TEXT,
                &msg::cli_conference_text_rich(c, seq, &rich, uid),
            ),
            _ => return None,
        }
        Some(seq)
    }

    /// Prośba o obrazek z odebranej wiadomości (oczekiwany już z treści wiadomości).
    pub fn request_image(&mut self, from: u32, key: ImageKey) -> Option<()> {
        self.online()?;
        self.images.expect(key, self.now);
        self.actions
            .push_back(Action::Send(richtext::image_request(from, key)));
        Some(())
    }

    /// Porcje obrazka do kolejki (pełna – `false`, nic nie dodane); pierwsza paczka pakietów
    /// wychodzi od razu, gdy kolejka stała.
    fn queue_image(&mut self, packets: Vec<Vec<u8>>) -> bool {
        let size: usize = packets.iter().map(Vec::len).sum();
        if self.image_out_bytes + size > MAX_IMAGE_QUEUE {
            return false;
        }
        self.image_out_bytes += size;
        self.image_out.extend(packets);
        if self.image_at.is_none() {
            self.pump_images(self.now);
        }
        true
    }

    /// Następna paczka porcji obrazków (do [`IMAGE_BURST`] pakietów) i chwila kolejnej.
    fn pump_images(&mut self, now: u64) {
        let mut sent = false;
        for _ in 0..IMAGE_BURST {
            let Some(p) = self.image_out.pop_front() else {
                break;
            };
            self.image_out_bytes = self.image_out_bytes.saturating_sub(p.len());
            self.actions.push_back(Action::Send(p));
            sent = true;
        }
        self.image_at = sent.then_some(now + IMAGE_SLOT_MS);
    }

    /// Pakiety porcji obrazków czekające w kolejce.
    pub fn queued_image_packets(&self) -> usize {
        self.image_out.len()
    }

    /// Dowolny pakiet (rozszerzenia programu).
    pub fn send_raw(&mut self, kind: u32, body: &[u8]) {
        self.send(kind, body);
    }
}

/// Rekord stanu (`STATUS80`): numer, stan, funkcje, adres, port (`u16`), rozmiar obrazka,
/// bajt nieznany, flagi, długość opisu, opis.
fn read_status(b: &[u8], at: usize) -> Option<(ContactStatus, usize)> {
    let dlen = le32(b, at + 24)? as usize;
    let d = b.get(at + 28..(at + 28).checked_add(dlen)?)?;
    Some((
        ContactStatus {
            uin: le32(b, at)?,
            status: le32(b, at + 4)?,
            features: le32(b, at + 8)?,
            remote_ip: le32(b, at + 12)?,
            remote_port: le16(b, at + 16)?,
            image_size: *b.get(at + 18)?,
            flags: le32(b, at + 20)?,
            description: String::from_utf8_lossy(d).trim_end_matches('\0').to_owned(),
        },
        28 + dlen,
    ))
}

/// `MULTILOGON_INFO`: liczba, rekordy (adres, flagi, funkcje, czas, identyfikator 8 B,
/// nieznane, długość nazwy, nazwa).
fn read_multilogon(b: &[u8]) -> Option<Vec<OtherSession>> {
    let count = le32(b, 0)? as usize;
    let mut at = 4;
    let mut out = Vec::new();
    for _ in 0..count.min(msg::MAX_LIST) {
        let nlen = le32(b, at + 28)? as usize;
        let name = b.get(at + 32..(at + 32).checked_add(nlen)?)?;
        out.push(OtherSession {
            addr: b.get(at..at + 4)?.try_into().ok()?,
            flags: le32(b, at + 4)?,
            features: le32(b, at + 8)?,
            logon_time: le32(b, at + 12)?,
            id: le64(b, at + 16)?,
            name: String::from_utf8_lossy(name)
                .chars()
                .filter(|c| !c.is_control())
                .collect(),
        });
        at += 32 + nlen;
    }
    Some(out)
}

/// `USER_DATA`: rodzaj, liczba osób, osoby (numer, liczba atrybutów, atrybuty: długość
/// nazwy, nazwa, rodzaj, długość wartości, wartość).
type UserData = (u32, Vec<(u32, Vec<(String, String)>)>);

fn read_user_data(b: &[u8]) -> Option<UserData> {
    let kind = le32(b, 0)?;
    let users = le32(b, 4)? as usize;
    let mut at = 8;
    let mut out = Vec::new();
    for _ in 0..users.min(msg::MAX_LIST * 4) {
        let uin = le32(b, at)?;
        let attrs = le32(b, at + 4)? as usize;
        at += 8;
        let mut list = Vec::new();
        for _ in 0..attrs.min(256) {
            let n = le32(b, at)? as usize;
            let name = b.get(at + 4..(at + 4).checked_add(n)?)?;
            at += 4 + n + 4;
            let v = le32(b, at)? as usize;
            let value = b.get(at + 4..(at + 4).checked_add(v)?)?;
            at += 4 + v;
            list.push((
                String::from_utf8_lossy(name).into_owned(),
                String::from_utf8_lossy(value).into_owned(),
            ));
        }
        out.push((uin, list));
    }
    Some((kind, out))
}

/// `CONFERENCE_INFO` (0x93): identyfikator, 2 × u32, właściwości (liczba, klucz, wartość,
/// liczba), uczestnicy (liczba, numer, flagi).
fn read_conference_info(b: &[u8]) -> Option<Event> {
    let id = le64(b, 0)?;
    let mut at = 16;
    let n = le32(b, at)? as usize;
    at += 4;
    let mut properties = Vec::new();
    for _ in 0..n.min(256) {
        let kl = le32(b, at)? as usize;
        let key = b.get(at + 4..(at + 4).checked_add(kl)?)?;
        at += 4 + kl;
        let vl = le32(b, at)? as usize;
        let value = b.get(at + 4..(at + 4).checked_add(vl)?)?;
        at += 4 + vl + 4;
        properties.push((
            String::from_utf8_lossy(key).into_owned(),
            String::from_utf8_lossy(value).into_owned(),
        ));
    }
    let count = le32(b, at)? as usize;
    at += 4;
    let mut participants = Vec::new();
    for i in 0..count.min(msg::MAX_LIST) {
        participants.push((le32(b, at + i * 8)?, le32(b, at + i * 8 + 4)?));
    }
    Some(Event::ConferenceInfo {
        id,
        properties,
        participants,
    })
}

/// Dla testów i narzędzi: pakiet jako ramka.
pub fn frame(kind: u32, body: &[u8]) -> Vec<u8> {
    packet::encode(kind, body)
}
