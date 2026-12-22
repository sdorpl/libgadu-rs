# Usługi HTTP sieci GG w gadu

Żądania jak w kliencie GG na Androida 4.39.16. Moduł
[`services`](../src/services/mod.rs) buduje `HttpRequest`, program wysyła je przez HTTPS (z funkcją
`tokio` – `net::https`). Token z sesji (`Event::AccessToken`) idzie w nagłówku
`Authorization: IMToken <token>` **tylko przez HTTPS**; `net::http` odmawia wysłania go zwykłym HTTP.
Klient `net::Http` (reqwest/hyper na rustls) trzyma połączenia keep-alive (do 4 bezczynnych na host, 60 s),
limit braku postępu to 30 s na porcję (`HTTP_TIMEOUT`), całe żądanie – 60 s + rozmiar przy 16 KiB/s
(`total_timeout`, najwyżej 2 h); `User-Agent: gadu-rs` tylko w żądaniu bez własnego (Dysk GG dostaje
`User-Agent` klienta GG od wywołującego). Duże pliki: `Http::send_file` (treść z pliku) i
`Http::download_file` (do pliku `.part` → `fsync` → zmiana nazwy, do 100 MiB).
Dłuższe przebiegi mają śledzenie bez wejścia/wyjścia: `roulette::Roulette`, `drive::Share`.

## Adresy i konfiguracja

Klient pobiera publiczną konfigurację `https://configs.mpa.gg.pl/configs?platformType=mobile&platform=Android&…`
(`services::config_request`). Format: `result.configs[0]`:

- `apis.<usługa>.<pole>` – adresy, np. `avatars.res` (obrazki) i `avatars.url` (wysyłanie), `peeks.media`,
  `authcenter.tokenUrl` (szablon `%USER%`) – `Urls::from_config` tłumaczy je na klucze klienta GG
  (`avatarsDownloadUrl`…);
- `iapps.authcenter.<język>` (brak – `en`) – strony konta: `editProfileUrl` (szablon `%TOKEN%`, `%UIN%`),
  `registrationUrl`, `remindPasswordUrl`, `englandMigrationUrl` (`%UIN%`), regulamin, prywatność;
- `iapps.babilon` – potwierdzanie telefonu i synchronizacja książki adresowej (włączone, odstęp),
  `iapps.wosp`, `apis.minfo.version.minimal`, `reviewDelayDays`, `ggPremiumBenefits` –
  `ClientSettings::from_config`.

Sprawdzone na serwerze (gadu, 2026-12-11): konfiguracja pobiera się bez tokenu, `Urls::from_config`
czyta 36 adresów; od wbudowanych różnią się tylko końcowym „/” i adresem `iapps.wosp`.

`Urls::default()` ma domyślne adresy klienta (także `premium-api.gg.pl`, `mobile.gadu-gadu.pl`,
`login.gg.pl`).

## Usługi

Stan: **serwer** – sprawdzone na prawdziwym serwerze (przez dodatek Hejka GG); **klient** – zgodne z zachowaniem klienta, niesprawdzone na serwerze.

| Moduł | Usługa | Co | Stan |
|-------|--------|----|------|
| `roulette` | `vegas.mpa.gg.pl` | losowanie rozmówcy: żądanie (`lat`, `lng`, `gender`, `age_ranges[]`), odmowy (`appStatus` tylko przy 403: 201 limit, 202 konto zawieszone, 203 wersja, inny – kod; inne HTTP – sam kod; 401 token; 200 bez `roulette_id` – błąd), wynik ze zdarzenia sesji `vegas/roulette_result` (numer tekstem), **`Roulette`** – cały przebieg: wynik tylko z `roulette_id` z odpowiedzi (wcześniejszy czeka na nią), cudze losowania pomijane, 40 s od wysłania bez wyniku – nikogo, anulowanie; przed losowaniem klient GG sprawdza ustawienie konta `im_text_message` (`misc::read_setting`, zgoda – `misc::allow_strangers`) | **serwer – gadu 2026-12-11** (200, wynik zdarzeniem po kilku s) |
| `privacy` | `account-settings.mpa.gg.pl` | **ustawienia prywatności** (slot `mobile-settings-england`): stan dla nieznajomych `im_read_status`, wiadomości od nieznajomych `im_text_message`, odnośniki od nieznajomych `im_links_in_message`, potwierdzenia przeczytania `message_delivery_report_enabled`, odznaka GG Premium `ggpremium_trophy_enabled`, archiwum `aol_enabled`, zgody `terms_*_england`; odczyt z rozwinięciem `items`, `ON` = włączone; zapis `PUT` formularzem tylko zmienionych pól; domyślnie wszystko włączone; „Poznaj nowych znajomych” – tylko lokalnie (`LocalOptions`, zaproszenie do ruletki) | klient |
| `premium` | `premium-api.gg.pl` | **stan GG Premium**: `GET /v1/gg/ggPremiumStatus/<numer>` → `ggPremiumActive`, `ggPremiumEndTime` (ms od 1970) | **serwer – gadu 2026-12-11** |
| `premium` | `passer.mpa.gg.pl` | limit GG Premium `POST pass/ggpremiumLimit/gg/pl:<numer>` (`step`; odpowiedź bez interpretacji) | klient |
| `premium` | konfiguracja | korzyści GG Premium (`ggPremiumBenefits`) | klient |
| `drive` | `drive.mpa.gg.pl` | **Dysk GG**: wysłanie pliku/głosówki do `OUTBOX`, publiczny odnośnik, **`Share`** – wysłanie → odnośnik → (program) wiadomość; brak miejsca (507); załączniki wiadomości (`parse_attachment`: rodzaj, odnośnik, nazwa, rozmiar, bezpośrednie pobranie, głosówka, możliwość zapisu na Dysku); pobranie z `directDownloadLink`; **`PublicFile`** – odnośnik z treści (`www.gg.pl/dysk/<id>/<nazwa>`) → `p.gg.pl/p/d/<id>/<nazwa>` z ciasteczkiem `<id>=1` (bez niego 403 „publink managed page not visited”; `download_request` robi to sam) | klient (401 bez tokenu – serwer) |
| `account` | `login.mpa.gg.pl`, `login.gg.pl` | jednorazowy kod i zalogowana strona konta (`profile`, `restore`, `migration`), strona migracji, rejestracji i przypomnienia hasła z konfiguracji | kod – **serwer – gadu 2026-12-11** |
| `account` | `login.mpa.gg.pl` | zakładanie konta `/api/account`, kod potwierdzenia, potwierdzenie z reCAPTCHA, telefon (`addPhone`, `confirmPhone`), potwierdzanie numeru telefonu `/users/gg/pl:<numer>/channels/phoneNumber/…` | klient; host `/api/account` przyjęty jak centrum logowania |
| `profile` | `pubdir.mpa.gg.pl` | wizytówka, wyszukiwanie (`features=statusAIBot`, `uins[]`, `limit`, `withRestricted`), **edycja profilu** `PUT /persons/user,<numer>` (scalenie ze świeżym odczytem) | odczyt – **serwer – gadu 2026-12-11**; zapis – klient |
| `profile` | `avatars.mpa.gg.pl`, `avatars.gg.pl` | awatar: `PUT`/`DELETE`, obrazek `/<numer>/s,<szer>x<wys>` albo `s,big` | odczyt – serwer; zapis – klient |
| `contacts` | `contacter.mpa.gg.pl` | lista kontaktów (wersje `x-contactlist-version`), zmiany, usuwanie, eksport książki adresowej (gzip) | odczyt (200, JSON `result`) – **serwer – gadu 2026-12-11**; zapis – klient |
| `contacts` | `invitations.mpa.gg.pl` | zaproszenia do GG; odmowa (`invite_result`): 401 token, inaczej kod `result.errorData.systemCode` – 4 już wysłane, 6 zaproszenie siebie, 21 bez komunikatu, 24 zablokowanie przez odbiorcę, 26 limit (zachęta do GG Premium), inny – kod; bez kodu w treści – sam kod HTTP (np. 409) | klient (niesprawdzone na serwerze) |
| `notifications` | `notifications.mpa.gg.pl`, `invitations.mpa.gg.pl` | **powiadomienia i zaproszenia do znajomych**: zdarzenia sesji `notifications/new`, `…/list`, `…/state`, `invitations/new`, `invitations/state-change` (`parse_event`); stany `NS_*` tylko naprzód; odznaczenie jako przeczytane (`mark_read`, `postpone_all`); przyjęcie (dodanie do listy + `NS_READ`), odrzucenie i ukrycie (stan zaproszenia z kodem przycisku + `NS_DELETED`), zaproszenie kontaktu z listy (`user,cid:<cid>`, `contacts,<numer>`), anulowanie | klient |
| `notifications` | `notificationsTemplatesUrl`, `dictionariesUrl` | **treść powiadomień**: szablony (`parse_templates`; tekst `body.pl[0].template.plain` z polami `%nazwa.N%`, ikona), pola `text` (z powiadomienia, `wordsLimit`), `user` (nazwa z listy, inaczej nick z `args`, inaczej numer), `dict` (etykieta ze słownika `result.items[id,label]`, `parse_dictionary`; bez niej powiadomienia się nie pokazuje); `Template::render` z danymi programu (`Lookup`) | klient |
| `contact_list` | `contacter.mpa.gg.pl` | **model listy kontaktów**: odczyt `result` (wersja, grupy `gid`/`name`/`type`/`expanded`, kontakty i konferencje z atrybutami `aid`/`type`/`value`); odpowiedź `GET` 200 to pełny stan – `merge` usuwa zapisane wpisy, których nie ma, niezapisane łączy z serwerowymi po numerze GG; zapis `Changes` (grupa nowa `gid` −1, kontakt nowy bez `cid`, atrybut nowy z `type`) i `apply_saved` – nadane `gid`/`cid`/`aid` z odpowiedzi według pozycji; `Removal` (`DELETE`: `cid` + `gids` wypisania z grup + `aids` usuwanych atrybutów, top-level `gids` zawsze puste jak w kliencie) i `apply_removed`; grupy specjalne 1 Ignorowani, 2 Moje kontakty, 3 Ulubione, 4 Boty (typ `special`); grupy: `create_group`, `rename_group`, `add_to_group`, `empty_group`; ignorowani: `ignored`, `ignore` (do grupy 1), `unignore` (`DELETE` z grupy 1), `notify_list` (rodzaj kontaktu do `CliNotify`); nowe wpisy jak klient (`FlagFriend` 1, `NoArchive` 0; konferencja z `ConferenceID` szesnastkowo; kontakt telefoniczny bez numeru GG); 409 – `next_step`/`refetch` (pobranie od 0); `mErrorMsg`; limit klienta – więcej niż 9990 kontaktów i konferencji razem: bez dodawania (`MAX_ENTRIES`, `is_full`) | klient; typ grup użytkownika i usuwanie samych grup – nieustalone |
| `archive` | `aol.mpa.gg.pl` | **historia rozmowy na żądanie**: `init_view` (raz na sesję), `last_messages` – najnowsze albo starsze od wiadomości (`cid`, `mid` z sesji; osoba – numer dziesiętnie, konferencja – szesnastkowo; klient GG prosi o 20), `parse` – wiadomości od najstarszej: nadawca, czas, treść z rozwiniętymi encjami, plik, zmiana składu konferencji, usunięta, załączniki z odnośnikami | klient |
| `misc` | `aol.mpa.gg.pl` | archiwum rozmów (żądania): indeks, rozmowy, rozmówcy, wyszukiwanie, ostatnie wiadomości, usuwanie | klient |
| `misc` | `conversations.mpa.gg.pl` | ostatnie rozmowy | klient |
| `misc` | `notifications…`, `notification-center.gg.pl`, `mobile.gadu-gadu.pl` | stan powiadomień, szablony, centrum powiadomień, potwierdzenie push | klient |
| `misc` | `nemesis.mpa.gg.pl` | zgłoszenie nadużycia (kategorie SPAM, CONTENT, PROFILE, OTHER; treść JSON od programu – nazw pól nie odtworzono) | klient |
| `misc` | `dictionaries.gg.pl`, `account-settings.mpa.gg.pl`, `peeks.mpa.gg.pl`, `i.gg.pl/peeks`, `gallery.gg.pl`, `login.gg.pl` | słowniki, ustawienia konta (sloty; odczyt wartości `read_setting`, zgoda na wiadomości od nieznajomych `allow_strangers`), podglądy odnośników i pomniejszone obrazki, galeria zdjęć profilu (wysyłka multipart; lista – `parse_gallery`: identyfikator, opis, widoczność, wymiary), podpowiedzi miast | klient |
| `misc` | `vc.gg.pl` | rozmowa wideo – dane startu do `CliUserApp` (`type`, `roomName`, `roomPassword`; w kliencie 4.39.16 jeszcze z wartościami zastępczymi) | klient |

## Czego nie ma

- reklamy, płatności (Google Play, zakup GG Premium), wyszukiwarka GIF-ów (klucz usługi zewnętrznej),
  wysyłanie dzienników klienta, analityka – klucze usług zewnętrznych nie są zapisywane ani używane;
- usługi tylko z adresem w konfiguracji, bez interfejsu w kliencie 4.39.16: gry (`p2p-games`,
  `sfgames.mpa.gg.pl`), `extapps`, `life`, `preferences`, `music`, `radio`, `pusher`, `minfo` –
  `Urls` przechowuje ich adresy, ale żądań nie ma, bo nie ma ich wzoru;
- monety za reklamy w losowaniu (`rouletteMaxCoinsAmount`) i limit wiadomości z reklamami
  (`chatLimit`) – mechanizmy reklamowe klienta.
