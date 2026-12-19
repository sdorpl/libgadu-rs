//! # gadu – protokół Gadu-Gadu (GG 11) w Ruście
//!
//! Obsługa protokołu GG odtworzona 1:1 z zachowania klienta GG na Androida 4.39.16
//! (kod własny), z uzupełnieniami z libgadu. Opis – `README.md` i `docs/`.
//!
//! - [`session`] – sesja bez wejścia/wyjścia (hub, logowanie, wiadomości, konferencje,
//!   potwierdzenia, ponawianie, ping);
//! - [`messages`] – komunikaty protobuf; [`packet`] – ramki i numery pakietów;
//! - [`richtext`] – stary format danych wiadomości i obrazki;
//! - [`media`] – obrazki przed wysłaniem (usunięcie metadanych EXIF/XMP, zostaje orientacja);
//! - [`services`] – usługi HTTP sieci GG (token `IMToken`): losowanie rozmówcy, GG Premium,
//!   Dysk GG, konto, profil, awatary, lista kontaktów, archiwum, zgłoszenia…;
//! - `net` (funkcja `tokio`) – gotowa warstwa sieciowa (TLS – rustls).

pub mod cp1250;
pub mod hub;
pub mod media;
pub mod messages;
#[cfg(feature = "tokio")]
pub mod net;
pub mod packet;
pub mod proto;
pub mod richtext;
pub mod services;
pub mod session;
pub mod sha1;
pub mod status;
pub mod text;

pub use session::{Action, Config, Event, Session};
