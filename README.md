# libgadu-rs (`gadu`)

Biblioteka protokołu **Gadu-Gadu (GG 11)** w Ruście. Obsługa protokołu odtworzona 1:1 z zachowania
klienta GG na Androida 4.39.16 (analiza zdekompilowanego klienta – tylko fakty o protokole, kod własny),
z uzupełnieniami znanymi z libgadu i forka C `libgadu-hejka`. Licencja **LGPL-2.1-or-later** (`LICENSE`).

- **Rdzeń bez wejścia/wyjścia** – `Session`: program podaje bajty, czas i odpowiedzi, dostaje akcje
  (hub, połączenie, wysłanie) i zdarzenia. Buduje się także do `wasm32-unknown-unknown`.
- **Warstwa tokio** (funkcja `tokio`): `net::Client` (TLS – rustls, certyfikaty `webpki-roots`),
  `net::https` dla usług HTTP.
- **Usługi HTTP z tokenem sesji**: losowanie rozmówcy (cały przebieg), stan GG Premium, Dysk GG
  (udostępnianie plików, załączniki, pobieranie), konto i nowe logowanie, edycja profilu, awatar, lista
  kontaktów, archiwum, powiadomienia, zgłaszanie nadużyć, galeria, podglądy… – adresy z konfiguracji
  klienta GG.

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

## Budowa i testy

```bash
cargo test --features tokio          # rdzeń, usługi, sesja w pamięci, sesja przez TCP
cargo clippy --all-targets --features tokio -- -D warnings
cargo build --target wasm32-unknown-unknown   # rdzeń bez tokio
```

Testy nie łączą się z serwerami GG. Biblioteka nie była jeszcze uruchomiona na prawdziwym serwerze –
opis pakietów sprawdził tam dodatek Hejka GG (inna implementacja).

## Pochodzenie kodu

- moduły `proto`, `sha1`, `text`, `cp1250` i losowanie rozmówcy – z dodatku Hejka GG i skrzynki
  `gg-roulette` (ten sam autor; tu na LGPL);
- reszta – kod własny według analizy klienta GG; z dekompilacji nie przeniesiono kodu.

Zależności: `flate2`, `serde_json`; z funkcją `tokio` – `tokio`, `tokio-rustls` (backend ring),
`webpki-roots`.
