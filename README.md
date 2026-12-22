# libgadu-rs (`gadu`)

**English** · [Polski](#polski)

A **Gadu-Gadu (GG 11)** protocol library written in Rust. It reproduces the behaviour of the GG for Android
client 4.39.16 one to one (own code), with additions known from libgadu. License: **LGPL-2.1-or-later**
(`LICENSE`).

- **Sans-I/O core** – `Session`: the program feeds in bytes, time and responses and gets back actions
  (hub lookup, connect, send) and events. Also builds for `wasm32-unknown-unknown`.
- **tokio layer** (feature `tokio`): `net::Client` (TLS via rustls, `webpki-roots` certificates) and
  `net::Http` / `net::https` for the HTTP services (keep-alive pool, idle timeouts, streaming
  upload from a file and download to a file).
- **Protocol**: hub, login, statuses and descriptions, contact notifications, messages (also rich text
  and images), conferences, acknowledgements, reconnecting with back-off, ping watchdog.
- **HTTP services with the session token**: random chat partner (the full flow), GG Premium status,
  GG Drive (file sharing, attachments, downloads), account and new login, profile editing, avatar,
  contact list, archive, notifications, abuse reports, gallery, link previews… – service addresses come
  from the GG client configuration.
- **Extended set, "GG12"** (our working name – the wire protocol is still GG 11): formatted messages as
  text spans both ways, conversation history from the server on demand, message deletion also in
  conferences, removing conference participants, SMS, profile gallery listing. Covered by tests, not yet
  checked on the real server.

The library never touches the network by itself in the core; tests run against in-memory and local TCP
servers. Login, session, the random chat and read-only services were checked on the real GG server
(2026-12-11). Protocol and service descriptions (in Polish): [`docs/PROTOKOL.md`](docs/PROTOKOL.md),
[`docs/USLUGI.md`](docs/USLUGI.md).

Planned: a C API (`capi`) and a drop-in replacement for libgadu (`libgadu.so.3` with a compatible
`libgadu.h`, speaking GG 11) – see [`docs/PLAN.md`](docs/PLAN.md).

```bash
cargo test --features tokio
cargo build --target wasm32-unknown-unknown   # core without tokio
```

Using unofficial clients may be against the Gadu-Gadu terms of service.

## Thank you, libgadu

This library would not exist without **[libgadu](https://github.com/wojtekka/libgadu)** – the C library
that for almost two decades let free software talk to Gadu-Gadu. It was created by **Wojtek Kaniewski**
as part of ekg (Eksperymentalny Klient Gadu-Gadu) and grew into a project of its own, reverse engineering
a closed protocol in the open and powering ekg, Kadu, Pidgin, Miranda and many other clients. Over the
years it was developed and maintained by many people – among them Tomasz Chiliński, Robert J. Woźny,
Adam Wysocki, Piotr Domagalski, Arkadiusz Miśkiewicz, Marcin Ślusarz, Jakub Zawadzki, Tomasz Wasilczyk
and everyone listed in its `AUTHORS` file. In 2025 the project was officially closed and archived, with
thanks to all who took part.

To all of you: thank you. The packet layouts, the old image and rich text formats and much of the
knowledge of how GG works came from your work and your documentation. libgadu-rs carries the name with
respect and keeps the LGPL-2.1 license in the same spirit. *Cześć, i dzięki za ryby!*

---

<a id="polski"></a>
# libgadu-rs (`gadu`) – po polsku

[English](#libgadu-rs-gadu) · **Polski**

Biblioteka protokołu **Gadu-Gadu (GG 11)** w Ruście. Obsługa protokołu odtworzona 1:1 z zachowania
klienta GG na Androida 4.39.16 (kod własny), z uzupełnieniami znanymi z libgadu. Licencja
**LGPL-2.1-or-later** (`LICENSE`).

- **Rdzeń bez wejścia/wyjścia** – `Session`: program podaje bajty, czas i odpowiedzi, dostaje akcje
  (hub, połączenie, wysłanie) i zdarzenia. Buduje się także do `wasm32-unknown-unknown`.
- **Warstwa tokio** (funkcja `tokio`): `net::Client` (TLS – rustls, certyfikaty `webpki-roots`),
  `net::Http` i `net::https` dla usług HTTP (pula połączeń keep-alive, limit braku postępu,
  wysyłanie treści z pliku i pobieranie do pliku – `send_file`, `download_file`).
- **Usługi HTTP z tokenem sesji**: losowanie rozmówcy (cały przebieg), stan GG Premium, Dysk GG
  (kolejka wysyłki `services::outbox` jak w kliencie GG – zdjęcia bez metadanych EXIF przez
  `media::strip_metadata`, ten sam plik bez ponownej wysyłki; załączniki, pobieranie z odnośników
  publicznych), konto i nowe logowanie, edycja profilu, awatar, lista
  kontaktów, archiwum, powiadomienia, zgłaszanie nadużyć, galeria, podglądy… – adresy z konfiguracji
  klienta GG.
- **Zestaw rozszerzony „GG12”** (nazwa robocza – protokół sieci to nadal GG 11): formatowanie wiadomości
  jako odcinki tekstu w obie strony, historia rozmowy z serwera na żądanie, usuwanie wiadomości także
  w konferencjach, usuwanie uczestników konferencji, SMS, lista galerii profilu. Sprawdzone testami,
  na prawdziwym serwerze jeszcze nie.

Opis: [`docs/PROTOKOL.md`](docs/PROTOKOL.md) (połączenie, logowanie, stany, wszystkie pakiety
i potwierdzenia) i [`docs/USLUGI.md`](docs/USLUGI.md) (usługi HTTP, stan sprawdzenia).

```rust
use gadu::{net::Client, status, Config, Event};

# async fn f() {
let mut cfg = Config::new(123456, "hasło");
cfg.contacts = vec![(654321, 0)];
let (client, mut events) = Client::start(cfg);
client.with(|s, now| s.set_status(u32::from(status::AVAIL), "Hej", false, 0, now));
while let Some(e) = events.recv().await {
    if let Event::Message(m) = e {
        println!("{:?}: {:?}", m.user, m.text);
    }
}
# }
```

### Budowa i testy

```bash
cargo test --features tokio          # rdzeń, usługi, sesja w pamięci, sesja przez TCP
cargo clippy --all-targets --features tokio -- -D warnings
cargo build --target wasm32-unknown-unknown   # rdzeń bez tokio
```

Testy nie łączą się z serwerami GG. Na prawdziwym serwerze sprawdzono (2026-12-11) logowanie, sesję,
losowanie rozmówcy i usługi do odczytu – szczegóły w `docs/`.

Plan rozwoju – interfejs C (`capi`) i podmiana libgadu na libgadu-rs (`libgadu.so.3` ze zgodnym
`libgadu.h`, protokół GG 11): [`docs/PLAN.md`](docs/PLAN.md).

### Pochodzenie kodu

- moduły `proto`, `sha1`, `text`, `cp1250` i losowanie rozmówcy – z dodatku Hejka GG i skrzynki
  `gg-roulette` (ten sam autor; tu na LGPL);
- reszta – kod własny według zachowania klienta GG.

Zależności: `flate2`, `serde_json`, `img-parts` (MIT/Apache-2.0) i `kamadak-exif` (BSD-2-Clause) – usuwanie
metadanych zdjęć (`media`); z funkcją `tokio` – `tokio`, `tokio-rustls` (backend ring),
`webpki-roots`, `reqwest` (bez domyślnych funkcji, rustls bez własnego dostawcy, `stream`),
`tokio-util`, `futures-util` (MIT/Apache-2.0).

### Próba na prawdziwym serwerze

Tylko numerem testowym; hasło wyłącznie w środowisku procesu (nie w plikach ani w dzienniku):

```bash
GG_UIN=… GG_PASSWORD=… cargo run --features tokio --example live          # logowanie, usługi do odczytu
GG_UIN=… GG_PASSWORD=… GG_ROULETTE=1 cargo run --features tokio --example live   # i jedno losowanie
```

Program nie wysyła wiadomości i niczego nie zmienia na koncie, ale potwierdza wiadomości zaległe, które
serwer dośle przy logowaniu.

### Hołd dla libgadu

Ta biblioteka nie powstałaby bez **[libgadu](https://github.com/wojtekka/libgadu)** – biblioteki w C,
dzięki której przez prawie dwadzieścia lat wolne oprogramowanie mogło rozmawiać z Gadu-Gadu. Stworzył ją
**Wojtek Kaniewski** jako część ekg (Eksperymentalnego Klienta Gadu-Gadu); później wydzielona, jawnie
rozszyfrowywała zamknięty protokół i napędzała ekg, Kadu, Pidgina, Mirandę i wiele innych programów.
Przez lata rozwijało ją i utrzymywało wiele osób – m.in. Tomasz Chiliński, Robert J. Woźny, Adam Wysocki,
Piotr Domagalski, Arkadiusz Miśkiewicz, Marcin Ślusarz, Jakub Zawadzki, Tomasz Wasilczyk i wszyscy
z pliku `AUTHORS`. W 2025 roku projekt oficjalnie zamknięto i zarchiwizowano, z podziękowaniem dla
wszystkich zaangażowanych.

Wszystkim Wam – dziękujemy. Układy pakietów, stare formaty obrazków i tekstu sformatowanego i duża część
wiedzy o tym, jak działa GG, pochodzą z Waszej pracy i dokumentacji. libgadu-rs nosi tę nazwę z szacunku
i w tym samym duchu zostaje na licencji LGPL-2.1. *Cześć, i dzięki za ryby!*

Używanie nieoficjalnych klientów może być niezgodne z regulaminem Gadu-Gadu.
