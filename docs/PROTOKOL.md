# Protokół GG 11 w gadu (libgadu-rs)

Opis zachowania, które biblioteka odtwarza 1:1 z klienta GG na Androida 4.39.16
(identyfikator `GG-Android/4.39.16 (OS;…) (HWD;…)`, transport TCP/TLS, komunikaty protobuf) – numery pakietów
i pól, typy, kolejność kroków, stałe; kod jest własny. Usługi HTTP – [`USLUGI.md`](USLUGI.md).

Stan sprawdzenia: **prawdziwy serwer, numer testowy, 2026-12-11** (`examples/live.rs`): hub
(`mobile.gadu-gadu.pl`, odpowiedź – serwer TLS na porcie 443), połączenie TLS, logowanie `CliLogin`
z hasłem jawnym tekstem w TLS i odpowiedzią `SrvLoginOkGeneric`, `SrvAccessToken`, `SrvAccountSettings`,
`STATUS80` z własnym numerem, `NOTIFY_REPLY80`, `USER_DATA`, informacja o konferencjach (pusta lista),
wiadomości zaległe z potwierdzeniem, `MULTILOGON_INFO`, zdarzenie `SrvEvent` z wynikiem losowania,
wylogowanie `CliStatusChange`. Reszta pakietów – tylko testy (serwer w pamięci i przez TCP).

## 1. Połączenie

| Krok | Klient GG | W bibliotece |
|------|-----------|--------------|
| Hub | `GET http://mobile.gadu-gadu.pl/appmsg/appsvc/appmsg_mgg.asp?tls=1&fmnumber=` + `&tls2=1&version=<identyfikator>&fmnumber=<numer>` | `Action::HubRequest`, [`hub`](../src/hub.rs) |
| Odpowiedź hubu | „`<kod> <tls> <host[:port]> …`”: pusta albo z „notoperating” – błąd; mniej niż 4 pola – błąd; pole 2 `1` – TLS; port domyślny 8074 | `hub::parse_reply` |
| Serwer zapamiętany | następne łączenie bez hubu; nieudane połączenie – serwer zapomniany | `Session::server` |
| Gniazdo | TLS od razu (bez STARTTLS), limit 60 s, `TCP_NODELAY` | `Action::Connect`, `net::open` |
| Ramki | nagłówek 8 B: typ i długość (`u32` LE), treść | [`packet`](../src/packet.rs) (limit 10 MiB) |

Ponowne łączenie: po zerwaniu, gdy stan docelowy jest „dostępny”, za 5 s; każde kolejne nieudane – odstęp
×2, najwyżej 15 min; powitanie serwera wraca do 5 s. Ponowne łączenie idzie ze stanem „bez zmiany”
(`0x2400 | stan`, bez opisu). Odmowa logowania, `DISCONNECTING` i `DISCONNECT_ACK` wyłączają ponawianie.

Ping: pakiet `0x08` (pusty). Klient GG wysyła go z zegara systemu (odstęp zależny od Androida – tu wybiera
program, `Session::ping`); jeśli przez **40 s** nie przyjdzie żaden pakiet – rozłączenie.

## 2. Logowanie

Serwer wita `0x01` (ziarno 4 B) albo `0x9c` `SrvWelcome` (1 ziarno, 2 klucz). Klient odpowiada `0x83`
`CliLogin`:

| Pole | Typ | Wartość w kliencie GG |
|-----:|-----|-----------------------|
| 1 `zoneId` | tekst | `pl` |
| 2 `userId` | bajty | numer: `00`, długość, cyfry; login tekstowy (e-mail, telefon – pole „login” klienta): `01`, długość, tekst UTF-8 – wtedy hub dostaje `fmnumber=0`, numer przychodzi w `0x9d` (`Config::with_login`). **Serwer 2026-12-13:** numer telefonu – z `+48` i bez – logowanie przyjęte, numer GG w `0x9d`; adres e-mail konta – odmowa powód 1 (jak złe hasło), inne rodzaje identyfikatora (2–4) – serwer zrywa połączenie |
| 4 `hashAlgorithm` | varint | **5 – hasło jawnym tekstem** (pole 35, tylko przez TLS) |
| 7 `userAgent` | tekst | `GG-Android/4.39.16 (OS;<system>;0) (HWD;<urządzenie>;<system>;0)` – ten sam co w nagłówku `User-Agent` usług HTTP; system prawdziwy (lista sesji numeru); klient GG: `(OS;Android;<API>) (HWD;<producent>;<model>;<wersja>)`. Serwer wysyła zdarzenia powiadomień i zaproszeń tylko sesjom z tym formatem (sprawdzone 2026-12-12; z dawnym `Wasky's GGProtocol/…` – żadnych) |
| 8 `status` | fixed32 | stan z wariantem opisu i flagą `0x4000`; „bez zmiany” – `0x2400 \| stan` |
| 9 `description` | tekst | opis (pomijany przy „bez zmiany”) |
| 18 `loginToken` | tekst | token logowania (klient GG go nie ustawia; pole obsługiwane) |
| 21 `magicResponse` | varint | `klucz ^ ziarno ^ 0xfb15dead` (tylko po `0x9c` z kluczem) |
| 26 `version64` | fixed64 | 431234510420, przy TLS `\| 0x200000` |
| 27 `capabilities64` | fixed64 | 262160 |
| 28 `lastKnownMsgId` | fixed64 | największy `mid` z odebranych wiadomości |
| 29 `installationId` | tekst | identyfikator instalacji |
| 31 `pushSettings` | komunikat | `pushId`, `state` (2), `environment`, `platform` |
| 33 `language` | tekst | język |
| 34 `uid` | tekst | identyfikator urządzenia (`android_id`) |
| 35 `password` | tekst | hasło |

Odpowiedzi: `0x9d` `SrvLoginOkGeneric` (możliwości serwera, klucz szyfrowania profilu, **numer**, czas) –
klient bierze numer z serwera i od razu wysyła `0xa2` `CliNotify` (flagi 0, kontakty: numer + rodzaj kontaktu),
jeśli lista nie jest pusta. Odmowa: `0x43` (powód 4 B) albo `0xb2` `SrvLoginFailedGeneric` (powód, numer,
dane); powody: 1 hasło, 3 konto zablokowane, 5 konto usunięte, -1 problem z kontem.

## 3. Stany

Kod stanu (młodszy bajt) zależy od opisu – klient zawsze wybiera wariant według tego, czy opis jest
pusty: 1/0x15 niedostępny, 2/4 dostępny, 3/5 zajęty, 0x14/0x16 niewidoczny, 0x17/0x18 „poGGadaj”,
0x19/0x20 (para bez nazwy), 0x21/0x22 nie przeszkadzać; przy opisie flaga `0x4000`; `0x8000` – tylko dla
znajomych; 0x23 – bez zmiany. Zmiana stanu po zalogowaniu – `0xa7` `CliStatusChange` (1 stan z opisem:
`fixed32` + tekst, 2 możliwości `fixed64`, 4 flagi wylogowania `fixed64`). Przejście na „niedostępny” –
`CliStatusChange`, potem rozłączenie (tu po 1 s). `STATUS80` z własnym numerem – stan zmieniony w innej
sesji.

## 4. Pakiety serwer → klient i potwierdzenia

Potwierdzenie `0x86` `CliAck`: 1 rodzaj, 2 numer, 3 „zrozumiane” (bool).

| Typ | Komunikat | Obsługa | `CliAck` |
|-----|-----------|---------|----------|
| 0x01, 0x9c | powitanie | logowanie | – |
| 0x07, 0xa1 | pong (0xa1: czas) | zdarzenie | – |
| 0x0b | `DISCONNECTING` | koniec bez ponawiania | – |
| 0x0d | `DISCONNECT_ACK` | koniec bez ponawiania | – |
| 0x20 | zaproszenie DCC7 | od razu `0x22`: numer (z pozycji 8), identyfikator, powód 6 | – |
| 0x36, 0x37 | stan / stany kontaktów (rekord 28 B + opis) | zdarzenie; własny numer – własny stan | – |
| 0x43, 0xb2 | odmowa logowania | zdarzenie, rozłączenie | – |
| 0x44 | `USER_DATA` | zdarzenie | – |
| 0x45 | konferencja utworzona (id, numer pakietu) | zdarzenie | – |
| 0x46 | liczba 4 B (znaczenie nieopisane) | zdarzenie | – |
| 0x47 | wynik zaproszenia: id, 4 B, **kod** (1 uprawnienia, 2 klient, 3 serwer, 16 brak wzajemnej znajomości, 32 już zaproszony) | zdarzenie | – |
| 0x59 | pisanie (`u16`, numer) | zdarzenie | – |
| 0x5b | inne sesje numeru | zdarzenie | – |
| 0x5c | wersja listy kontaktów | zdarzenie | – |
| 0x66 | wyszedłem z konferencji (id) | zdarzenie | – |
| 0x7a | `UIN_INFO` | pomijany | – |
| 0x7e, 0x82 | `SrvText`, `SrvForwardedText` | wiadomość (pole 5 – tekst, 7 – stary format, 12 – załączniki; flaga `0x08000000` – „Message deleted”) | 1, „zrozumiane”; pusta bez obrazków – 0 i bez zdarzenia |
| 0x88, 0x8e | `SrvConferenceText`, `…Forwarded…` | wiadomość konferencji | 2 |
| 0x80, 0x81, 0x89, 0x8a | `Srv…UserApp` (dane aplikacji, np. JSON rozmowy wideo) | zdarzenie | 4, zawsze 0 |
| 0x84 | `SrvEvent` (rodzaj, numer, dane, typ, id) | zdarzenie | 6, „zrozumiane” = JSON (rodzaj 2) |
| 0x87 | `SrvAck` (rodzaj, numer, czas, `mid`, `cid`, załączniki) | zdarzenie | – |
| 0x8c | `SrvAccessToken` | token usług HTTP | – |
| 0x93 | informacja o konferencji (id, 2×4 B, właściwości, uczestnicy) | zdarzenie | – |
| 0x9a, 0xb1 | `SrvForwardedMessageRead`, `SrvMessageRead` | zdarzenie | – |
| 0x9b | `SrvAccountSettings` (nazwa, wartość, zmienione) | zdarzenie | – |
| 0x9e | `SrvConferenceMembership` | zdarzenie | 3, numer z pola 7 |
| 0x9f | `SrvError` (rodzaj, numer, typ i numer pakietu, numery, dane) | zdarzenie | 5 |
| 0xa3, 0xa5 | `SrvSms`, `SrvForwardedSms` (rozmówca z telefonem) | zdarzenie | 8 |
| 0xa9, 0xaa | `SrvMedia`, `SrvForwardedMedia` (plik z Dysku GG) | zdarzenie | 9, zawsze 0 |
| 0xad | `SrvEndpointControl` (dźwięki, czyszczenie okien) | zdarzenie | – |
| 0xb3–0xb6 | `Srv…TextDelete` | zdarzenie | 10 |
| 0x32, 0x35, 0x52, 0x53, 0x54, 0x94, 0x95 | nazwane w kliencie, bez obsługi | `Unknown` z nazwą | – |

Pola komunikatów – [`src/messages.rs`](../src/messages.rs) (każdy z opisem numerów pól).

## 5. Pakiety klient → serwer

| Typ | Komunikat | Funkcja `Session` |
|-----|-----------|-------------------|
| 0x08 | ping | `ping` |
| 0x0b | stary pakiet wiadomości z obrazkiem (klasa 0x28) | odpowiedź na prośbę – sama |
| 0x22 | odrzucenie DCC7 | samo |
| 0x48 | dołączenie do konferencji (id, własny numer) | `join_conference` |
| 0x52 | wyjście z konferencji (id, własny numer) | `leave_conference` |
| 0x0d, 0x0e | dopisanie / zdjęcie bitów rodzaju kontaktu (numer 4 B LE, rodzaj 1 B: 0x01 kontakt, 0x02 przyjaciel, 0x04 ignorowany, 0x08 zawsze, 0x40 nieustalony) | `add_notify`, `remove_notify`, `set_ignored` |
| 0x53 | usunięcie uczestnika (id, numer pakietu, numer, długość + tekst) | `remove_from_conference` |
| 0x59 | pisanie | `typing` |
| 0x7d | `CliText` (adresat, flagi 0x08 – przy numerze 0 0x28, numer, tekst, `uid`) | `send_text` |
| 0x7f, 0x8b | `CliUserApp`, `CliConferenceUserApp` | `user_app`, `conference_user_app` |
| 0x83 | `CliLogin` | samo |
| 0x86 | `CliAck` | samo |
| 0x8d | `CliConferenceText` | `send_conference_text` |
| 0x90 | zaproszenie (id, numer pakietu, liczba, numer + 0x1e) | `invite` |
| 0x99 | `CliMessageRead` (1 osoba / 2 konferencja / 6 wszystko, `mid`, rozmówca) | `mark_read`, `mark_conference_read`, `mark_all_read` |
| 0xa2 | `CliNotify` (numer + rodzaj kontaktu – bity jak przy 0x0d; z listy kontaktów: `ContactList::notify_list`) | `notify` (i po zalogowaniu) |
| 0xa7 | `CliStatusChange` | `set_status` |
| 0xac | `CliUserAction` (pusty) | `user_action` |
| 0xaf | `CliPushSettings` | `push_settings` |
| 0xb0 | `CliConferenceCreateInvite` (numer, właściwości: nazwa, wartość, uprawnienia 4; uczestnicy: numer, uprawnienia 30) | `create_conference` |
| 0xb1, 0xb2 | `CliTextDelete`, `CliConferenceTextDelete` | `delete_text`, `delete_conference_text` |
| 0x62 | wylogowanie innej sesji (z libgadu) | `multilogon_disconnect` |

## 6. Stary format danych i obrazki

Pole 7 wiadomości: blok 2 – atrybuty (pozycja, flagi; 0x80 obrazek: rozmiar + CRC32, 0x08 kolor RGB),
blok 4 – prośba o obrazek, bloki 5/6 – porcje obrazka (5 z nazwą pliku w CP1250). Klient GG na Androida
od razu prosi o każdy obrazek zapowiedziany w odebranej wiadomości (do 1 MiB, bez limitu liczby), wiadomość
pokazuje od razu, a obrazki dokłada, gdy przyjdą; własnych obrazków tą drogą nie wysyła (idą przez Dysk GG).
Biblioteka czeka najwyżej na `MAX_EXPECTED` (256) obrazków naraz, razem do `MAX_EXPECTED_BYTES` (64 MiB)
– granica pamięci na dane z sieci; oczekiwany obrazek bez porcji przez `EXPECTED_TTL_MS` (10 min, czas sesji)
jest zapominany (`Images::prune` przy `expect` i `Session::tick`). Własne obrazki odsyła na prośbę porcjami po 1900 B (pierwsza krótsza
o nazwę) **kolejką z ograniczeniem tempa**: najwyżej `IMAGE_BURST` (8) pakietów co `IMAGE_SLOT_MS` (250 ms),
ok. 60 KB/s, kolejka do `MAX_IMAGE_QUEUE` (32 MiB). Wszystkie porcje kilku dużych obrazków naraz to tysiące
pakietów `SEND_MSG` – serwer zrywa wtedy połączenie, a ping utknięty za nimi budzi strażnika. Zegar kolejki
podaje `Session::next_timeout`, porcje wypuszcza `Session::tick`. Własny obrazek – `Session::send_image` (osoba) i `send_conference_image` (konferencja): tekst (pusty – spacja
nierozdzielająca), XHTML `<img name="<crc><rozmiar>">` i blok 2 z zapowiedzią (bajty 0x09 0x01 jak libgadu); dane
wychodzą na prośbę – w rozmowie raz, w konferencji raz każdemu uczestnikowi. Własny obrazek czeka na prośbę
`OWN_TTL_MS` (15 min) – potem jest zapominany; ponad `MAX_OWN` (64) czekających najstarszy ustępuje nowemu.
Obrazek do osoby jest zapominany dopiero, gdy jego porcje zmieszczą się w kolejce (`Images::request` niczego
nie zmienia, `Images::sent` po udanym dodaniu) – przy pełnej kolejce rozmówca może poprosić ponownie.
Kilka obrazków w jednej wiadomości (album) – `Session::send_images` (osoba albo konferencja): zapowiedzi
wszystkich za tekstem, w kolejności (kilka `<img name>` i wpisów bloku 2 na tej samej pozycji); obrazki
zapisane wszystkie albo żaden (pusty albo za duży – nic nie idzie); najwyżej `MAX_SEND_IMAGES` (4) obrazki
w wiadomości, więcej – `None`. **Stary format jest do odbioru i odpowiadania na prośby** – nowe wysyłki idą przez
Dysk GG (niżej); `send_image`/`send_images` zostają dla odbiorców, którzy nie pokażą odnośnika jako zdjęcia, i
każdą wiadomością dokładają setki pakietów porcji (wysyłający powinien je rozkładać w czasie).

**Wysyłanie własnych obrazków jak klient GG – `services::outbox::Outbox`.** Klient GG na Androida każdy
własny plik, także zdjęcie, wysyła przez Dysk GG: `PUT /me/sfpfile/OUTBOX/<nazwa>`, `PUT /me/publink`, potem
odnośnik `X-Gged-Publink-Managed-Link` **zwykłą wiadomością tekstową**, osobną dla każdego pliku (serwer dokleja
podgląd – załącznik `image` w polu 12 u odbiorcy; `CliText` nie ma pola załączników). Wykonawca żądań Dysku
w kliencie ma dwa stałe wątki – najwyżej dwa pliki w drodze. `Outbox` (bez wejścia-wyjścia): `push`/`push_batch`,
kroki `poll` (`Request` → odpowiedź do `on_reply`/`on_error`, `Link` → `send_text`/`send_conference_text`,
`Failed`), `MAX_PARALLEL` 2, odnośniki paczki (albumu) w kolejności dodania, chwilowe błędy (5xx bez 507, 429,
sieć) ponawiane do `MAX_ATTEMPTS` (3) co `RETRY_MS` × próba (budzik `next_timeout`), 507 – brak miejsca, kolejka
do `MAX_QUEUED` (64) plików i `MAX_QUEUED_BYTES` (128 MiB). Obrazki (`image/*`: JPEG, PNG, WebP) przed wysłaniem
tracą metadane – `media::strip_metadata`: klient GG kasuje z EXIF położenie, aparat, program, autora, numery
seryjne, opisy, daty i miniaturę; biblioteka zostawia w EXIF tylko `Orientation` i usuwa też XMP, APP13 (IPTC),
komentarze JPEG, teksty i `tIME` PNG oraz `XMP ` WebP (piksele bez zmian). `X-Gged-Upload-Id` klient GG losuje –
`Outbox::seeded(urls, token, ziarno)` (splitmix64; biblioteka nie sięga po losowość systemu, więc działa w WASM).
Ten sam plik (SHA-1 treści, rozmiar, nazwa, głosówka) wysłany ponownie dostaje zapamiętany odnośnik od razu, bez
żądań (`MAX_CACHED` – 256 ostatnich, na czas życia kolejki; plik z pustą treścią podstawianą przez wywołującego –
bez pamięci). Stary format (wyżej) zostaje do odbioru i dla
klientów, które nie mogą użyć Dysku – 20 zdjęć tą drogą (2026-12-19, prawdziwy serwer) skończyło się zerwaniem
połączenia mimo ograniczenia tempa, a klient GG na Androida nie pokazał ich jako zdjęć.

Formatowanie (wysyłanie – format libgadu, klient GG na Androida go nie wysyła): `send_formatted`,
`send_conference_formatted`; flagi 0x01 pogrubienie, 0x02 kursywa, 0x04 podkreślenie, 0x08 kolor (RGB). Atrybut
działa od swojej pozycji (w znakach) do następnego; gdy pierwszy nie stoi na 0, biblioteka dopisuje zwykły tekst na
0. Pole 6 dostaje odpowiadający XHTML (`<span style>`), pole 7 – blok 2.
Dla programów wygodniejsze są odcinki `richtext::Span` (początek, koniec, pogrubienie, kursywa, podkreślenie, kolor):
`richtext::formats` zamienia je na atrybuty, a `TextMessage::spans()` daje je z odebranej wiadomości – z atrybutów,
a bez nich z XHTML (tylko gdy jego tekst jest taki sam jak treść). Czarny `#000000` to domyślny kolor klientów na
komputer – nie jest stylem. Przekreślenia GG nie ma. Biblioteka sprawdza CRC32 i limit 4 MiB, przyjmuje tylko obrazki zapowiedziane w treści.

## Zestaw rozszerzony „GG12”

„GG12” to nazwa robocza tej biblioteki i dodatku Hejka GG, **nie wersja protokołu sieci** – połączenie i logowanie to
nadal GG 11. Obejmuje to, co klienty GG 11 mają ponad rozmowę:

| Co | Gdzie |
|----|-------|
| formatowanie wiadomości w obie strony (osoby i konferencje) | `richtext::Span`, `TextMessage::spans`, `send_formatted`, `send_conference_formatted` |
| historia rozmowy z serwera na żądanie | [`services::archive`](USLUGI.md) |
| usuwanie wiadomości w rozmowach i konferencjach (0xb1–0xb6) | `delete_text`, `delete_conference_text`, `Event::MessageDeleted` |
| usunięcie uczestnika konferencji (0x53) | `remove_from_conference` |
| SMS z bramki | `Event::Sms` |
| galeria zdjęć profilu – odczyt listy | `services::misc::parse_gallery` |

Stan: zgodne z zachowaniem klienta, sprawdzone testami; na prawdziwym serwerze jeszcze nie.

## Czego nie ma (względem libgadu)

Klient GG na Androida nie używa – więc nie ma tu – logowania skrótem SHA-1 (`GG105Login`), `USERLIST100`
(lista – przez HTTP, [`USLUGI.md`](USLUGI.md)), katalogu `PUBDIR50` (katalog – przez HTTP), starych wersji
protokołu, połączeń bezpośrednich DCC, `XHTML` w wysyłanych wiadomościach (pole 6 jest tylko czytane).
Te elementy ma libgadu.
