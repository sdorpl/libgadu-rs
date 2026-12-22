# Plan rozwoju libgadu-rs

Stan: ✅ zrobione · ◐ częściowo · ☐ do zrobienia · ✖ odrzucone.

## Zrobione (skrót)

- ✅ Rdzeń bez wejścia-wyjścia (`Session`): logowanie GG 11, wiadomości, konferencje, lista kontaktów,
  stany, powiadomienia; warstwa tokio (`net`, funkcja `tokio`).
- ✅ Usługi HTTP z tokenem sesji (`services`): Dysk GG, katalog, profil, awatar, prywatność, GG Premium,
  losowanie rozmówcy, powiadomienia i zaproszenia.
- ✅ Obrazki: odbiór starego formatu (porcje na prośbę), wysyłka jak klient GG na Androida – przez Dysk GG
  (`services::outbox::Outbox`), bez metadanych zdjęć (`media::strip_metadata`, zostaje orientacja).
- ✅ HTTP na reqwest: utrzymywane połączenia, limity bezczynności, wysyłanie i pobieranie strumieniowe.
- ✅ Zestaw rozszerzony „GG12” (nazwa robocza, protokół nadal GG 11; opis w `PROTOKOL.md`): odcinki formatowania
  (`richtext::Span`, `TextMessage::spans`), historia rozmowy z serwera (`services::archive`), lista galerii profilu
  (`misc::parse_gallery`). ☐ Sprawdzenie na prawdziwym serwerze.

## Etap C1 – interfejs C (`capi`)

Cel: biblioteka do użycia w programach w C (i innych językach z FFI) bez znajomości Rusta.

- ☐ Osobna skrzynka `capi/` (`crate-type = ["cdylib", "staticlib"]`), budująca `libgadu_rs.so` / `.dylib` / `.dll`
  i `.a`; nagłówek `gadu.h` generowany przez `cbindgen`, plik `gadu-rs.pc` dla `pkg-config`.
- ☐ Nieprzezroczyste uchwyty: `gadu_session`, `gadu_outbox`; tworzenie i zwalnianie (`*_new`, `*_free`).
- ☐ Model bez wejścia-wyjścia jak w rdzeniu: program w C sam obsługuje gniazdo i HTTP –
  `gadu_session_feed` (bajty z gniazda), `gadu_session_tick` (zegar), `gadu_session_next_timeout`,
  `gadu_session_poll_send` (bajty do wysłania), `gadu_session_poll_event` (zdarzenia), żądania HTTP usług
  jako struktura (metoda, adres, nagłówki, treść) i odpowiedź z powrotem.
- ☐ Zdarzenia: struktury C dla najczęstszych (wiadomość, stan kontaktu, obrazek, rozłączenie) i wariant
  JSON (`gadu_event_json`) dla pozostałych – zgodność przy dodawaniu pól bez zmiany ABI.
- ☐ Opcjonalnie gotowa pętla sieciowa w bibliotece (`gadu_client_*` na tokio w osobnym wątku, wywołania
  zwrotne albo deskryptor do `poll`/`select`) – dla programów, które nie chcą pisać własnej.
- ☐ Bezpieczeństwo granicy FFI: brak paniki przez granicę (`catch_unwind`), sprawdzanie wskaźników `NULL`,
  długości buforów, ciągi UTF-8 z `\0`, pamięć zwalniana tylko funkcjami biblioteki (`gadu_free_*`), kody
  błędów i `gadu_last_error`.
- ☐ Wersjonowanie ABI: `gadu_version()`, numer ABI w nazwie biblioteki (soname), zasady zgodności wstecz.
- ☐ Przykład w C (`capi/examples/echo.c`: logowanie, odebranie i odesłanie wiadomości) i test w CI
  (kompilacja przykładu `cc` + uruchomienie na serwerze testowym), test pod Valgrind/ASan.
- ☐ Dokumentacja `docs/C.md` (po polsku i angielsku).

## Etap C2 – podmiana libgadu na libgadu-rs (zgodność z `libgadu.h`)

Cel: istniejące programy napisane dla libgadu w C (np. komunikatory i wtyczki GG) działają z libgadu-rs
po podmianie biblioteki, bez zmian w kodzie albo z niewielkimi – i dostają protokół GG 11.

- ☐ Skrzynka `compat/` budująca `libgadu.so.3` (ten sam soname co libgadu) i `libgadu.a`, plik
  `libgadu.pc`, nagłówek `libgadu.h` zgodny ze strukturami i stałymi libgadu 1.12 (licencja LGPL-2.1 jak
  libgadu – podmiana dozwolona).
- ☐ Model libgadu: `gg_login` (asynchronicznie, `gg_login_params`), `gg_watch_fd` + `struct gg_event`,
  deskryptor `fd` i flagi `check` (odczyt/zapis), `timeout`, `gg_ping`, `gg_logoff`, `gg_free_session`,
  `gg_event_free`. Pod spodem `Session` i własne gniazdo TLS; hub (`appmsg`) jak w rdzeniu.
- ☐ Wiadomości i stany: `gg_send_message`, `gg_send_message_html`, `gg_send_message_confer`,
  `gg_change_status`, `gg_change_status_descr`, `gg_notify_ex`, `gg_add_notify_ex`, `gg_remove_notify_ex`,
  zdarzenia `GG_EVENT_MSG`, `GG_EVENT_NOTIFY*`, `GG_EVENT_STATUS60`, `GG_EVENT_ACK`, `GG_EVENT_TYPING_NOTIFICATION`,
  `GG_EVENT_MULTILOGON_*`, `GG_EVENT_USERLIST100_*`.
- ☐ Obrazki: `gg_image_request`, `gg_image_reply`, `GG_EVENT_IMAGE_REQUEST`/`REPLY` – odbiór starym formatem;
  wysyłka nowych obrazków przez Dysk GG (`Outbox`) z odnośnikiem w treści, bo serwer GG nie przyjmuje
  dużych ilości starego formatu.
- ☐ Lista kontaktów (`gg_userlist100_request`), katalog publiczny (`gg_pubdir50*`), pisanie
  (`gg_typing_notification`), wielologowanie (`gg_multilogon_disconnect`).
- ☐ Funkcje bez odpowiednika w GG 11 (DCC 6/7, `gg_dcc_*`, rejestracja i przypomnienie hasła przez HTTP
  starego typu, tokeny obrazkowe): zwracają błąd `ENOSYS` z czytelnym komunikatem; lista w `docs/ZGODNOSC.md`.
  Pliki – Dysk GG zamiast DCC (odnośnik w wiadomości).
- ☐ Tabela zgodności funkcja po funkcji (`docs/ZGODNOSC.md`): ✅/◐/✖ dla każdej funkcji `libgadu.h`.
- ☐ Testy: przykłady z libgadu (`examples/`) i własne programy testowe zbudowane na naszym `libgadu.h`;
  sprawdzenie z co najmniej jednym istniejącym klientem korzystającym z libgadu (wtyczka GG libpurple,
  Kadu albo ekg2) przez `LD_LIBRARY_PATH` na serwerze testowym, potem na prawdziwym.
- ☐ Paczki: instrukcja podmiany w systemie (alternatywa pakietu `libgadu3`), bez nadpisywania plików
  systemowych domyślnie.

## Inne

- ☐ Drugi obraz doklejony w JPEG (MPF, np. mapa głębi) – usuwanie także jego metadanych.
- ☐ Rozmowy głosowe GG (jeśli serwer nadal je obsługuje).
- ☐ Sprawdzenie na prawdziwym serwerze: losowe `X-Gged-Upload-Id`, keep-alive z Dyskiem GG, pobieranie
  z `p.gg.pl` z ciasteczkiem, ponowne użycie odnośnika do tego samego obrazka.
