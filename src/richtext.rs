//! Stary format danych wiadomości (pole 7 `richText`) i obrazki przesyłane w sesji – jak
//! w kliencie GG na Androida:
//!
//! - blok **2** – atrybuty tekstu: długość (`u16`), wpisy: pozycja (`u16`), flagi (`u8`);
//!   flaga 0x80 – obrazek (dalej 2 bajty, rozmiar `u32`, CRC32 `u32`), flaga 0x08 – kolor
//!   (3 bajty RGB);
//! - blok **4** – prośba o obrazek: rozmiar, CRC32;
//! - blok **5** / **6** – pierwsza / dalsza porcja obrazka: rozmiar, CRC32, (w 5 nazwa pliku
//!   w CP1250 zakończona zerem), dane do końca.
//!
//! Obrazek wysyła się starym pakietem wiadomości `SEND_MSG` (0x0b) porcjami po 1900 bajtów
//! (pierwsza krótsza o nazwę pliku). Dane z sieci są obce: obrazek większy niż
//! [`MAX_IMAGE`] jest pomijany, porcje bez wcześniejszego wpisu – też.

use std::collections::HashMap;

use crate::cp1250;
use crate::packet::{client, encode, le16, le32};

/// Największy przyjmowany obrazek.
pub const MAX_IMAGE: u32 = 4 * 1024 * 1024;
/// Porcja danych obrazka (klient GG).
pub const CHUNK: usize = 1900;
/// Klasa wiadomości w starym pakiecie z obrazkiem (klient GG: 0x28).
pub const IMAGE_CLASS: u32 = 0x28;
/// Najwięcej własnych obrazków czekających na prośbę rozmówcy; nowy ponad limit wypiera
/// najstarszy.
pub const MAX_OWN: usize = 64;
/// Najwięcej obrazków w jednej nowej wiadomości starym formatem
/// ([`crate::Session::send_images`]). Stary format służy do odbioru i odpowiadania na prośby;
/// nowe wysyłki – przez Dysk GG ([`crate::services::outbox`]).
pub const MAX_SEND_IMAGES: usize = 4;
/// Tyle (ms czasu sesji) własny obrazek czeka na prośbę rozmówcy – potem jest zapominany.
pub const OWN_TTL_MS: u64 = 15 * 60_000;
/// Tyle (ms) czekamy na dane zapowiedzianego obrazka (od zapowiedzi albo ostatniej porcji).
pub const EXPECTED_TTL_MS: u64 = 10 * 60_000;
/// Najwięcej obrazków oczekiwanych naraz i ich łączny rozmiar (klient GG nie ogranicza liczby
/// obrazków w wiadomości – prosi o każdy; tu granica pamięci na dane z sieci).
pub const MAX_EXPECTED: usize = 256;
pub const MAX_EXPECTED_BYTES: u64 = 64 * 1024 * 1024;

/// Bloki danych.
pub const BLOCK_ATTRIBUTES: u8 = 2;
pub const BLOCK_IMAGE_REQUEST: u8 = 4;
pub const BLOCK_IMAGE_REPLY: u8 = 5;
pub const BLOCK_IMAGE_REPLY_MORE: u8 = 6;

/// Obrazek GG: rozmiar i CRC32.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageKey {
    pub size: u32,
    pub crc: u32,
}

impl ImageKey {
    /// Nazwa obrazka w XHTML (`<img name>`): CRC32 i rozmiar szesnastkowo, jak w libgadu.
    pub fn name(&self) -> String {
        format!("{:08x}{:08x}", self.crc, self.size)
    }

    pub fn of(data: &[u8]) -> Self {
        let mut c = flate2::Crc::new();
        c.update(data);
        Self {
            size: data.len() as u32,
            crc: c.sum(),
        }
    }
}

/// Obrazek w treści wiadomości (pozycja w tekście).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageRef {
    pub position: u16,
    pub key: ImageKey,
}

/// Atrybut tekstu (pozycja, flagi, kolor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub position: u16,
    pub flags: u8,
    pub color: Option<[u8; 3]>,
}

/// Wynik odczytu pola 7.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RichText {
    pub formats: Vec<Format>,
    pub images: Vec<ImageRef>,
    /// Prośba rozmówcy o obrazek (blok 4).
    pub image_request: Option<ImageKey>,
    /// Porcja obrazka (blok 5/6): klucz, nazwa pliku (tylko w pierwszej), dane.
    pub image_part: Option<(ImageKey, Option<String>, Vec<u8>)>,
}

/// Odczyt pola 7. Uszkodzony blok kończy odczyt (to, co już odczytane, zostaje).
pub fn parse(b: &[u8]) -> RichText {
    let mut out = RichText::default();
    let mut at = 0;
    while at < b.len() {
        let kind = b[at];
        match kind {
            BLOCK_ATTRIBUTES => {
                let Some(len) = le16(b, at + 1) else { break };
                let len = usize::from(len);
                if len == 0 {
                    break;
                }
                let end = (at + 3 + len).min(b.len());
                let mut i = at + 3;
                while i + 3 <= end {
                    let (Some(position), flags) = (le16(b, i), b[i + 2]) else {
                        break;
                    };
                    if flags & 0x80 != 0 {
                        let (Some(size), Some(crc)) = (le32(b, i + 5), le32(b, i + 9)) else {
                            break;
                        };
                        out.images.push(ImageRef {
                            position,
                            key: ImageKey { size, crc },
                        });
                        i += 13;
                    } else if flags & 0x08 != 0 {
                        let color = b.get(i + 3..i + 6).map(|c| [c[0], c[1], c[2]]);
                        out.formats.push(Format {
                            position,
                            flags,
                            color,
                        });
                        i += 6;
                    } else {
                        out.formats.push(Format {
                            position,
                            flags,
                            color: None,
                        });
                        i += 3;
                    }
                }
                at = at + 3 + len;
            }
            BLOCK_IMAGE_REQUEST => {
                if let (Some(size), Some(crc)) = (le32(b, at + 1), le32(b, at + 5)) {
                    out.image_request = Some(ImageKey { size, crc });
                }
                break;
            }
            BLOCK_IMAGE_REPLY | BLOCK_IMAGE_REPLY_MORE => {
                let (Some(size), Some(crc)) = (le32(b, at + 1), le32(b, at + 5)) else {
                    break;
                };
                let mut data_at = at + 9;
                let mut name = None;
                if kind == BLOCK_IMAGE_REPLY {
                    let Some(nul) = b[data_at.min(b.len())..].iter().position(|&c| c == 0) else {
                        break;
                    };
                    name = Some(cp1250::from_cp1250(&b[data_at..data_at + nul]));
                    data_at += nul + 1;
                }
                out.image_part = Some((
                    ImageKey { size, crc },
                    name,
                    b[data_at.min(b.len())..].to_vec(),
                ));
                break;
            }
            _ => break,
        }
    }
    out
}

/// Flagi atrybutu tekstu (jak w libgadu).
pub mod flag {
    pub const BOLD: u8 = 0x01;
    pub const ITALIC: u8 = 0x02;
    pub const UNDERLINE: u8 = 0x04;
    pub const COLOR: u8 = 0x08;
    pub const IMAGE: u8 = 0x80;
}

/// Blok 2: atrybuty tekstu i zapowiedzi obrazków, posortowane według pozycji (obrazek:
/// flaga 0x80, bajty 0x09 0x01 jak w libgadu, rozmiar, CRC32). Atrybut działa od swojej
/// pozycji do następnego; gdy pierwszy nie stoi na 0, na początku – zwykły tekst. Flaga
/// obrazka w `formats` jest pomijana. `None`, gdy nie ma czego zapisać albo blok nie mieści
/// się w długości `u16`.
pub fn attributes(formats: &[Format], images: &[ImageRef]) -> Option<Vec<u8>> {
    if formats.is_empty() && images.is_empty() {
        return None;
    }
    let mut entries: Vec<(u16, u8, Vec<u8>)> = Vec::new();
    let mut fs: Vec<Format> = formats.to_vec();
    fs.sort_by_key(|f| f.position);
    fs.dedup_by_key(|f| f.position);
    if !fs.is_empty() && fs[0].position != 0 {
        entries.push((0, 0, Vec::new()));
    }
    for f in fs {
        let mut flags = f.flags & !flag::IMAGE & !flag::COLOR;
        let mut extra = Vec::new();
        if let Some(c) = f.color {
            flags |= flag::COLOR;
            extra.extend_from_slice(&c);
        }
        entries.push((f.position, flags, extra));
    }
    for i in images {
        let mut extra = vec![0x09, 0x01];
        extra.extend_from_slice(&i.key.size.to_le_bytes());
        extra.extend_from_slice(&i.key.crc.to_le_bytes());
        entries.push((i.position, flag::IMAGE, extra));
    }
    // Stabilnie: przy tej samej pozycji format przed obrazkiem.
    entries.sort_by_key(|e| e.0);
    let mut body = Vec::new();
    for (pos, flags, extra) in entries {
        body.extend_from_slice(&pos.to_le_bytes());
        body.push(flags);
        body.extend_from_slice(&extra);
    }
    let len = u16::try_from(body.len()).ok()?;
    let mut d = vec![BLOCK_ATTRIBUTES];
    d.extend_from_slice(&len.to_le_bytes());
    d.extend_from_slice(&body);
    Some(d)
}

/// Blok 2 z samymi zapowiedziami obrazków.
pub fn image_attributes(images: &[ImageRef]) -> Option<Vec<u8>> {
    if images.is_empty() {
        return None;
    }
    attributes(&[], images)
}

fn escape(out: &mut String, c: char) {
    match c {
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '&' => out.push_str("&amp;"),
        '"' => out.push_str("&quot;"),
        '\n' => out.push_str("<br>"),
        '\r' => {}
        c => out.push(c),
    }
}

/// XHTML (pole 6) dla klientów GG na komputer: tekst ze znakami ucieczki, odcinki
/// z formatowaniem w `<span style>`, obrazki `<img name>` na swoich pozycjach (pozycje
/// liczone w znakach tekstu).
pub fn xhtml(text: &str, formats: &[Format], images: &[ImageRef]) -> String {
    let mut fs: Vec<Format> = formats.to_vec();
    fs.sort_by_key(|f| f.position);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut open = false;
    let mut next_format = 0;
    for pos in 0..=chars.len() {
        let mut fmt = None;
        while next_format < fs.len() && usize::from(fs[next_format].position) <= pos {
            fmt = Some(fs[next_format]);
            next_format += 1;
        }
        if let Some(f) = fmt {
            if open {
                out.push_str("</span>");
                open = false;
            }
            let mut style = String::new();
            if f.flags & flag::BOLD != 0 {
                style.push_str("font-weight:bold;");
            }
            if f.flags & flag::ITALIC != 0 {
                style.push_str("font-style:italic;");
            }
            if f.flags & flag::UNDERLINE != 0 {
                style.push_str("text-decoration:underline;");
            }
            if let Some([r, g, b]) = f.color {
                style.push_str(&format!("color:#{r:02x}{g:02x}{b:02x};"));
            }
            if !style.is_empty() && pos < chars.len() {
                out.push_str(&format!("<span style=\"{style}\">"));
                open = true;
            }
        }
        for i in images.iter().filter(|i| usize::from(i.position) == pos) {
            out.push_str(&format!("<img name=\"{}\">", i.key.name()));
        }
        if let Some(&c) = chars.get(pos) {
            escape(&mut out, c);
        }
    }
    if open {
        out.push_str("</span>");
    }
    out
}

/// Styl odcinka tekstu – postać wygodna dla programów. Atrybuty GG ([`Format`]) działają od
/// pozycji do następnego atrybutu, odcinek ma początek i koniec (w znakach tekstu, bez końca).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub color: Option<[u8; 3]>,
}

impl Span {
    fn style(&self) -> (bool, bool, bool, Option<[u8; 3]>) {
        (self.bold, self.italic, self.underline, self.color)
    }

    fn plain(&self) -> bool {
        self.style() == (false, false, false, None)
    }
}

/// Dopisuje odcinek: puste i bez stylu pomija, przylegający z tym samym stylem łączy.
fn push_span(out: &mut Vec<Span>, span: Span) {
    if span.start >= span.end || span.plain() {
        return;
    }
    match out.last_mut() {
        Some(l) if l.end == span.start && l.style() == span.style() => l.end = span.end,
        _ => out.push(span),
    }
}

/// Czarny to domyślny kolor tekstu klientów na komputer – nie styl (na ciemnym tle programu
/// byłby nieczytelny).
fn chosen(color: Option<[u8; 3]>) -> Option<[u8; 3]> {
    color.filter(|c| *c != [0, 0, 0])
}

/// Atrybuty wiadomości → odcinki tekstu o długości `len` znaków.
pub fn spans(formats: &[Format], len: usize) -> Vec<Span> {
    let mut fs: Vec<&Format> = formats.iter().collect();
    fs.sort_by_key(|f| f.position);
    let mut out = Vec::new();
    for (i, f) in fs.iter().enumerate() {
        push_span(
            &mut out,
            Span {
                start: usize::from(f.position),
                end: fs
                    .get(i + 1)
                    .map_or(len, |n| usize::from(n.position))
                    .min(len),
                bold: f.flags & flag::BOLD != 0,
                italic: f.flags & flag::ITALIC != 0,
                underline: f.flags & flag::UNDERLINE != 0,
                color: chosen(f.color),
            },
        );
    }
    out
}

/// Odcinki → atrybuty wiadomości o długości `len` znaków
/// ([`crate::Session::send_formatted`]). Nachodzące odcinki się sumują (kolor – z ostatniego);
/// za odcinkiem wraca zwykły tekst. Pozycje ponad zakres pola (65535) – bez stylu.
pub fn formats(spans: &[Span], len: usize) -> Vec<Format> {
    let spans: Vec<Span> = spans
        .iter()
        .map(|s| Span {
            end: s.end.min(len),
            ..*s
        })
        .filter(|s| s.start < s.end && !s.plain())
        .collect();
    let mut edges: Vec<usize> = spans.iter().flat_map(|s| [s.start, s.end]).collect();
    edges.sort_unstable();
    edges.dedup();
    let mut out: Vec<Format> = Vec::new();
    for at in edges.into_iter().filter(|e| *e < len) {
        let Ok(position) = u16::try_from(at) else {
            break;
        };
        let mut f = Format {
            position,
            flags: 0,
            color: None,
        };
        for s in spans.iter().filter(|s| s.start <= at && at < s.end) {
            for (on, bit) in [
                (s.bold, flag::BOLD),
                (s.italic, flag::ITALIC),
                (s.underline, flag::UNDERLINE),
            ] {
                if on {
                    f.flags |= bit;
                }
            }
            f.color = s.color.or(f.color);
        }
        if f.color.is_some() {
            f.flags |= flag::COLOR;
        }
        if out
            .last()
            .is_none_or(|l| (l.flags, l.color) != (f.flags, f.color))
        {
            out.push(f);
        }
    }
    out
}

/// Kolor CSS: `#rrggbb`, `#rgb`, `rgb(r, g, b)`.
fn css_color(v: &str) -> Option<[u8; 3]> {
    if let Some(h) = v.strip_prefix('#') {
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u32::from_str_radix(h, 16).ok()?;
        return match h.len() {
            6 => Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]),
            3 => Some([
                (n >> 8 & 15) as u8 * 17,
                (n >> 4 & 15) as u8 * 17,
                (n & 15) as u8 * 17,
            ]),
            _ => None,
        };
    }
    let mut it = v.strip_prefix("rgb(")?.strip_suffix(')')?.split(',');
    let mut next = || it.next()?.trim().parse::<u8>().ok();
    let c = [next()?, next()?, next()?];
    it.next().is_none().then_some(c)
}

/// Styl ze znacznika XHTML (małymi literami, bez `<>`) nałożony na styl otaczający.
fn tag_style(mut s: Span, name: &str, tag: &str) -> Span {
    match name {
        "b" | "strong" => s.bold = true,
        "i" | "em" => s.italic = true,
        "u" => s.underline = true,
        _ => {}
    }
    let css = tag.split_once("style=").and_then(|(_, r)| {
        let quote = r.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        r[1..].split(quote).next()
    });
    for (k, v) in css
        .unwrap_or_default()
        .split(';')
        .filter_map(|d| d.split_once(':'))
    {
        let v = v.trim();
        match k.trim() {
            "font-weight" => {
                s.bold = v.starts_with("bold") || v.parse::<u16>().is_ok_and(|w| w >= 600);
            }
            "font-style" => s.italic = v == "italic" || v == "oblique",
            "text-decoration" => s.underline |= v.contains("underline"),
            "color" => s.color = css_color(v),
            _ => {}
        }
    }
    s
}

/// Style z postaci XHTML wiadomości (pole 6) dla jej zwykłego tekstu `text`. Gdy tekst z XHTML
/// jest inny niż `text` (np. ma obrazki), pozycje by nie pasowały – wynik pusty.
pub fn xhtml_spans(html: &str, text: &str) -> Vec<Span> {
    const MAX_DEPTH: usize = 64;
    let mut plain = String::new();
    let mut count = 0;
    let mut out = Vec::new();
    let mut open: Vec<(String, Span)> = Vec::new();
    let mut rest = html;
    loop {
        let (chunk, tail) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
        if !chunk.is_empty() {
            let chunk = crate::text::unescape(chunk);
            let n = chunk.chars().count();
            let style = open.last().map(|o| o.1).unwrap_or_default();
            push_span(
                &mut out,
                Span {
                    start: count,
                    end: count + n,
                    color: chosen(style.color),
                    ..style
                },
            );
            count += n;
            plain.push_str(&chunk);
        }
        let Some(end) = tail.find('>') else {
            if !tail.is_empty() {
                return Vec::new();
            }
            break;
        };
        let tag = tail[1..end].to_ascii_lowercase();
        rest = &tail[end + 1..];
        let closing = tag.starts_with('/');
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or_default()
            .to_owned();
        if name == "br" || (name == "p" && closing) {
            plain.push('\n');
            count += 1;
        }
        if closing {
            if let Some(i) = open.iter().rposition(|o| o.0 == name) {
                open.truncate(i);
            }
        } else if !tag.ends_with('/') && !matches!(name.as_str(), "br" | "img" | "hr") {
            if open.len() == MAX_DEPTH {
                return Vec::new();
            }
            let outer = open.last().map(|o| o.1).unwrap_or_default();
            let style = tag_style(outer, &name, &tag);
            open.push((name, style));
        }
    }
    // Treść wiadomości ma obcięte brzegi (jak w [`crate::session`]) – pozycje liczone bez nich.
    let same = |s: &str| s.trim().replace('\u{a0}', " ");
    if same(&plain) != same(text) {
        return Vec::new();
    }
    let lead = |s: &str| s.chars().count() - s.trim_start().chars().count();
    let (cut, add, len) = (lead(&plain), lead(text), text.chars().count());
    out.retain_mut(|s| {
        s.start = s.start.saturating_sub(cut) + add;
        s.end = (s.end.saturating_sub(cut) + add).min(len);
        s.start < s.end
    });
    out
}

/// Stary pakiet wiadomości z danymi obrazka: adresat, numer 0, klasa 0x28, bajt 0, dane.
fn old_message(to: u32, data: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(13 + data.len());
    body.extend_from_slice(&to.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(&IMAGE_CLASS.to_le_bytes());
    body.push(0);
    body.extend_from_slice(data);
    encode(client::SEND_MSG, &body)
}

/// Prośba o obrazek do nadawcy (blok 4). Klient GG na Androida prosi od razu o każdy obrazek
/// zapowiedziany w wiadomości (do 1 MiB), bez limitu liczby; własne obrazki wysyła przez Dysk GG.
pub fn image_request(to: u32, key: ImageKey) -> Vec<u8> {
    let mut d = vec![BLOCK_IMAGE_REQUEST];
    d.extend_from_slice(&key.size.to_le_bytes());
    d.extend_from_slice(&key.crc.to_le_bytes());
    old_message(to, &d)
}

/// Obrazek porcjami do `to` (pierwsza z nazwą pliku, porcje 1900 bajtów, pierwsza krótsza
/// o długość nazwy bez jednego znaku – jak klient GG).
pub fn image_reply(to: u32, file_name: &str, data: &[u8]) -> Vec<Vec<u8>> {
    let key = ImageKey::of(data);
    // Nazwa – w CP1250 (tak ją czyta odbiorca), bez zera w środku.
    let name: Vec<u8> = cp1250::to_cp1250(file_name)
        .into_iter()
        .filter(|&b| b != 0)
        .collect();
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let first = offset == 0;
        let room = if first {
            CHUNK.saturating_sub(name.len().saturating_sub(1)).max(1)
        } else {
            CHUNK
        };
        let n = room.min(data.len() - offset);
        let mut d = vec![if first {
            BLOCK_IMAGE_REPLY
        } else {
            BLOCK_IMAGE_REPLY_MORE
        }];
        d.extend_from_slice(&key.size.to_le_bytes());
        d.extend_from_slice(&key.crc.to_le_bytes());
        if first {
            d.extend_from_slice(&name);
            d.push(0);
        }
        d.extend_from_slice(&data[offset..offset + n]);
        out.push(old_message(to, &d));
        offset += n;
        if offset >= data.len() {
            return out;
        }
    }
}

/// Obrazek w trakcie odbioru.
#[derive(Debug)]
struct Incoming {
    name: String,
    data: Vec<u8>,
}

/// Odebrany obrazek.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub key: ImageKey,
    pub name: String,
    pub data: Vec<u8>,
}

/// Obrazki jednej sesji: oczekiwane (z bloku 2 odebranych wiadomości) i własne do wysłania
/// na prośbę.
#[derive(Debug, Default)]
pub struct Images {
    expected: HashMap<ImageKey, Expected>,
    own: HashMap<ImageKey, Own>,
}

/// Oczekiwany obrazek: od kiedy (zapowiedź albo ostatnia porcja) i dane w trakcie odbioru.
#[derive(Debug)]
struct Expected {
    at: u64,
    incoming: Option<Incoming>,
}

/// Własny obrazek: nazwa, dane, czy z konferencji (wtedy odpowiadamy każdemu uczestnikowi
/// raz), komu już wysłany i od kiedy czeka ([`OWN_TTL_MS`]).
#[derive(Debug)]
struct Own {
    name: String,
    data: Vec<u8>,
    shared: bool,
    sent_to: Vec<u32>,
    at: u64,
}

impl Images {
    /// Obrazek z treści wiadomości – czekamy na jego dane (do [`EXPECTED_TTL_MS`]); `now` –
    /// czas sesji w ms.
    pub fn expect(&mut self, key: ImageKey, now: u64) {
        if key.size == 0 || key.size > MAX_IMAGE {
            return;
        }
        if let Some(e) = self.expected.get_mut(&key) {
            e.at = e.at.max(now);
            return;
        }
        self.prune(now);
        let bytes: u64 = self.expected.keys().map(|k| u64::from(k.size)).sum();
        if self.expected.len() < MAX_EXPECTED && bytes + u64::from(key.size) <= MAX_EXPECTED_BYTES {
            self.expected.insert(
                key,
                Expected {
                    at: now,
                    incoming: None,
                },
            );
        }
    }

    /// Zapomina przeterminowane: oczekiwane bez porcji od [`EXPECTED_TTL_MS`] i własne
    /// czekające na prośbę dłużej niż [`OWN_TTL_MS`].
    pub fn prune(&mut self, now: u64) {
        self.expected
            .retain(|_, e| now.saturating_sub(e.at) < EXPECTED_TTL_MS);
        self.own
            .retain(|_, o| now.saturating_sub(o.at) < OWN_TTL_MS);
    }

    /// Ile obrazków czekamy (zapowiedzianych, jeszcze niepełnych).
    pub fn expected_len(&self) -> usize {
        self.expected.len()
    }

    /// Porcja obrazka; pełny obrazek – zwrócony (i zapomniany).
    pub fn part(
        &mut self,
        key: ImageKey,
        name: Option<String>,
        chunk: &[u8],
        now: u64,
    ) -> Option<Image> {
        let slot = self.expected.get_mut(&key)?;
        if now.saturating_sub(slot.at) >= EXPECTED_TTL_MS {
            self.expected.remove(&key);
            return None;
        }
        if let Some(name) = name {
            slot.incoming = Some(Incoming {
                name,
                data: Vec::with_capacity(key.size as usize),
            });
        }
        slot.at = now.max(slot.at);
        let inc = slot.incoming.as_mut()?;
        let room = (key.size as usize).saturating_sub(inc.data.len());
        inc.data.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if inc.data.len() < key.size as usize {
            return None;
        }
        let inc = self.expected.remove(&key)?.incoming?;
        // Suma się nie zgadza – obrazek odrzucony.
        (ImageKey::of(&inc.data) == key).then_some(Image {
            key,
            name: inc.name,
            data: inc.data,
        })
    }

    /// Własny obrazek do wysłania na prośbę rozmówcy (czeka do [`OWN_TTL_MS`]; ponad
    /// [`MAX_OWN`] czekających najstarszy jest zapominany). Pusty albo większy niż
    /// [`MAX_IMAGE`] – `None`.
    pub fn register(&mut self, name: &str, data: Vec<u8>, now: u64) -> Option<ImageKey> {
        self.register_as(name, data, false, now)
    }

    /// Obrazek wysłany do konferencji – każdy uczestnik może poprosić raz.
    pub fn register_shared(&mut self, name: &str, data: Vec<u8>, now: u64) -> Option<ImageKey> {
        self.register_as(name, data, true, now)
    }

    /// Kilka własnych obrazków jednej wiadomości – wszystkie albo żaden (pusty, za duży albo
    /// więcej niż [`MAX_OWN`] – `None`, nic nie zapisane). Klucze w kolejności obrazków.
    pub fn register_many(
        &mut self,
        images: Vec<(String, Vec<u8>)>,
        shared: bool,
        now: u64,
    ) -> Option<Vec<ImageKey>> {
        if images.is_empty()
            || images.len() > MAX_OWN
            || images
                .iter()
                .any(|(_, d)| d.is_empty() || d.len() > MAX_IMAGE as usize)
        {
            return None;
        }
        let keys: Vec<ImageKey> = images.iter().map(|(_, d)| ImageKey::of(d)).collect();
        for (name, data) in images {
            self.register_as(&name, data, shared, now)?;
        }
        Some(keys)
    }

    fn register_as(
        &mut self,
        name: &str,
        data: Vec<u8>,
        shared: bool,
        now: u64,
    ) -> Option<ImageKey> {
        if data.is_empty() || data.len() > MAX_IMAGE as usize {
            return None;
        }
        let key = ImageKey::of(&data);
        self.prune(now);
        if !self.own.contains_key(&key) && self.own.len() >= MAX_OWN {
            // Najstarszy (najdawniej zapisany) ustępuje nowemu.
            if let Some(old) = self.own.iter().min_by_key(|(_, o)| o.at).map(|(k, _)| *k) {
                self.own.remove(&old);
            }
        }
        self.own.insert(
            key,
            Own {
                name: name.to_owned(),
                data,
                shared,
                sent_to: Vec::new(),
                at: now,
            },
        );
        Some(key)
    }

    /// Prośba rozmówcy: pakiety z obrazkiem (nic się nie zmienia – po udanym dodaniu porcji do
    /// kolejki wywołać [`Images::sent`]). Nieznany, przeterminowany albo już wysłany temu
    /// uczestnikowi konferencji – `None`.
    pub fn request(&self, from: u32, key: ImageKey, now: u64) -> Option<Vec<Vec<u8>>> {
        let own = self.own.get(&key)?;
        if now.saturating_sub(own.at) >= OWN_TTL_MS
            || (own.shared && (own.sent_to.contains(&from) || own.sent_to.len() >= 1000))
        {
            return None;
        }
        Some(image_reply(from, &own.name, &own.data))
    }

    /// Obrazek wysłany do `from`: zwykły jest zapominany (jak w kliencie GG), z konferencji –
    /// zapamiętany odbiorca (każdy uczestnik dostaje go raz).
    pub fn sent(&mut self, from: u32, key: ImageKey) {
        let Some(own) = self.own.get_mut(&key) else {
            return;
        };
        if own.shared {
            if !own.sent_to.contains(&from) {
                own.sent_to.push(from);
            }
        } else {
            self.own.remove(&key);
        }
    }

    pub fn clear(&mut self) {
        self.expected.clear();
        self.own.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::Decoder;

    #[test]
    fn spans_and_formats() {
        let bold = Span {
            start: 2,
            end: 5,
            bold: true,
            ..Span::default()
        };
        let red = Span {
            start: 4,
            end: 8,
            color: Some([255, 0, 0]),
            ..Span::default()
        };
        let f = formats(&[bold, red], 8);
        let got: Vec<_> = f.iter().map(|f| (f.position, f.flags, f.color)).collect();
        assert_eq!(
            got,
            [
                (2, 1, None),
                (4, 9, Some([255, 0, 0])),
                (5, 8, Some([255, 0, 0]))
            ]
        );
        // Odcinki rozłączne, w sumie to samo formatowanie.
        let back = spans(&f, 8);
        assert_eq!(back.len(), 3);
        assert_eq!(formats(&back, 8), f);
        // Przez pakiet: zwykły tekst na początku, koniec odcinka przed końcem tekstu.
        let f = formats(&[bold], 8);
        let r = super::parse(&super::attributes(&f, &[]).unwrap());
        assert_eq!(spans(&r.formats, 8), [bold]);
        // Czarny, puste i poza tekstem – bez stylu.
        let black = Format {
            position: 0,
            flags: flag::COLOR,
            color: Some([0, 0, 0]),
        };
        assert!(spans(&[black], 5).is_empty());
        assert!(formats(&[bold], 2).is_empty());
        assert!(
            formats(
                &[Span {
                    end: 9,
                    ..Span::default()
                }],
                9
            )
            .is_empty()
        );
        let far = Span {
            start: 70_000,
            end: 70_001,
            bold: true,
            ..Span::default()
        };
        assert!(formats(&[far], 80_000).is_empty());
    }

    #[test]
    fn styles_from_xhtml() {
        let html = "<span style=\"color:#000000; font-family:'Arial'\">a&lt;<b>gr<i>ub</i></b><br/>\
                    <span style=\"color:#ff0000;text-decoration:underline\">żó</span></span>";
        let s = xhtml_spans(html, "a<grub\nżó");
        assert_eq!(s.len(), 3);
        assert_eq!(
            (s[0].start, s[0].end, s[0].bold, s[0].italic),
            (2, 4, true, false)
        );
        assert_eq!(
            (s[1].start, s[1].end, s[1].bold, s[1].italic),
            (4, 6, true, true)
        );
        assert_eq!((s[2].start, s[2].end), (7, 9));
        assert_eq!((s[2].underline, s[2].color), (true, Some([255, 0, 0])));
        assert!(xhtml_spans(html, "co innego").is_empty());
        assert!(xhtml_spans("<b>x", "x").len() == 1);
        let s2 = xhtml_spans("<span> \n x<b>y</b></span>", "xy");
        assert_eq!((s2[0].start, s2[0].end), (1, 2));
        assert!(xhtml_spans("<b>x</b><", "x").is_empty());
        assert!(xhtml_spans(&"<b>".repeat(100), "").is_empty());
        // Własny XHTML biblioteki daje te same odcinki.
        let f = formats(&s, 9);
        assert_eq!(xhtml_spans(&xhtml("a<grub\nżó", &f, &[]), "a<grub\nżó"), s);
        assert_eq!(css_color("rgb(1, 2,3)"), Some([1, 2, 3]));
        assert_eq!(css_color("#f0a"), Some([255, 0, 170]));
        assert_eq!(css_color("#+12345"), None);
    }

    #[test]
    fn attributes() {
        let mut b = vec![2, 0, 0];
        b.extend_from_slice(&[0, 0, 0x01]); // pogrubienie od 0
        b.extend_from_slice(&[3, 0, 0x08, 1, 2, 3]); // kolor
        b.extend_from_slice(&[5, 0, 0x80, 9, 1]);
        b.extend_from_slice(&10u32.to_le_bytes());
        b.extend_from_slice(&0xabcdu32.to_le_bytes());
        let len = (b.len() - 3) as u16;
        b[1..3].copy_from_slice(&len.to_le_bytes());
        let r = parse(&b);
        assert_eq!(r.formats.len(), 2);
        assert_eq!(r.formats[1].color, Some([1, 2, 3]));
        assert_eq!(
            r.images,
            vec![ImageRef {
                position: 5,
                key: ImageKey {
                    size: 10,
                    crc: 0xabcd
                }
            }]
        );
    }

    #[test]
    fn image_round_trip() {
        let data: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        let packets = image_reply(7, "żółw.png", &data);
        assert_eq!(packets.len(), 3);
        let mut imgs = Images::default();
        let key = ImageKey::of(&data);
        imgs.expect(key, 0);
        let mut got = None;
        for p in packets {
            let mut d = Decoder::default();
            d.push(&p);
            let pkt = d.next_packet().unwrap().unwrap();
            assert_eq!(pkt.kind, client::SEND_MSG);
            assert_eq!(le32(&pkt.body, 8), Some(IMAGE_CLASS));
            let r = parse(&pkt.body[13..]);
            let (k, name, chunk) = r.image_part.unwrap();
            got = imgs.part(k, name, &chunk, 0).or(got);
        }
        let img = got.unwrap();
        assert_eq!((img.name.as_str(), img.data), ("żółw.png", data));
        // obrazek, o który nie proszono – pominięty
        assert!(imgs.part(key, Some("x".into()), &[1], 0).is_none());
    }

    #[test]
    fn image_attributes_round_trip() {
        let key = ImageKey::of(b"abc");
        let refs = [ImageRef { position: 0, key }, ImageRef { position: 7, key }];
        let block = image_attributes(&refs).unwrap();
        assert_eq!(parse(&block).images, refs);
        assert!(image_attributes(&[]).is_none());
        assert_eq!(key.name(), format!("{:08x}{:08x}", key.crc, 3));
    }

    #[test]
    fn formats_and_xhtml() {
        let key = ImageKey::of(b"abc");
        let f = [
            Format {
                position: 2,
                flags: flag::BOLD,
                color: Some([255, 0, 0]),
            },
            Format {
                position: 4,
                flags: 0,
                color: None,
            },
        ];
        let img = [ImageRef { position: 5, key }];
        let block = super::attributes(&f, &img).unwrap();
        let r = parse(&block);
        assert_eq!(r.images, img);
        assert_eq!(r.formats.len(), 3);
        assert_eq!(r.formats[0].position, 0);
        assert_eq!(r.formats[1].flags, flag::BOLD | flag::COLOR);
        assert_eq!(r.formats[1].color, Some([255, 0, 0]));
        assert_eq!(
            xhtml("a<bcd e", &f, &img),
            format!(
                "a&lt;<span style=\"font-weight:bold;color:#ff0000;\">bc</span>d<img name=\"{}\"> e",
                key.name()
            )
        );
        assert!(super::attributes(&[], &[]).is_none());
    }

    #[test]
    fn expected_limits() {
        let mut im = Images::default();
        im.expect(ImageKey { size: 0, crc: 1 }, 0);
        im.expect(
            ImageKey {
                size: MAX_IMAGE + 1,
                crc: 1,
            },
            0,
        );
        assert_eq!(im.expected_len(), 0);
        for crc in 0..MAX_EXPECTED as u32 + 10 {
            im.expect(ImageKey { size: 10, crc }, 0);
        }
        assert_eq!(im.expected_len(), MAX_EXPECTED);
        // Łączny rozmiar: duże obrazki do MAX_EXPECTED_BYTES.
        let mut big = Images::default();
        for crc in 0..100 {
            big.expect(
                ImageKey {
                    size: MAX_IMAGE,
                    crc,
                },
                0,
            );
        }
        assert_eq!(
            big.expected_len() as u64,
            MAX_EXPECTED_BYTES / u64::from(MAX_IMAGE)
        );
    }

    /// Prośba z kolejką: obrazek zapominany dopiero po [`Images::sent`].
    fn answer(im: &mut Images, from: u32, key: ImageKey) -> bool {
        let ok = im.request(from, key, 0).is_some();
        if ok {
            im.sent(from, key);
        }
        ok
    }

    #[test]
    fn shared_image_once_per_member() {
        let mut im = Images::default();
        let key = im.register_shared("k.gif", b"GIF89a".to_vec(), 0).unwrap();
        assert!(answer(&mut im, 1, key));
        assert!(!answer(&mut im, 1, key));
        assert!(answer(&mut im, 2, key));
    }

    #[test]
    fn register_limits_and_eviction() {
        let mut im = Images::default();
        assert!(im.register("a", Vec::new(), 0).is_none());
        assert!(
            im.register("a", vec![0; MAX_IMAGE as usize + 1], 0)
                .is_none()
        );
        for n in 0..MAX_OWN as u32 {
            assert!(
                im.register("a", n.to_le_bytes().to_vec(), u64::from(n))
                    .is_some()
            );
        }
        // Pełno – najstarszy (0) ustępuje nowemu.
        let new = im.register("a", vec![9; 9], 100).unwrap();
        assert_eq!(im.own.len(), MAX_OWN);
        assert!(
            im.request(1, ImageKey::of(&0u32.to_le_bytes()), 100)
                .is_none()
        );
        assert!(im.request(1, new, 100).is_some());
        // Więcej niż MAX_OWN w jednej wiadomości – nic.
        let many: Vec<(String, Vec<u8>)> = (0..=MAX_OWN as u32)
            .map(|n| ("x".to_owned(), (n + 1000).to_le_bytes().to_vec()))
            .collect();
        assert!(im.register_many(many, false, 100).is_none());
        assert!(im.register_many(Vec::new(), false, 100).is_none());
        let two = vec![("x".into(), vec![1; 9]), ("y".into(), vec![2; 9])];
        assert_eq!(im.register_many(two, true, 100).map(|k| k.len()), Some(2));
    }

    #[test]
    fn own_and_expected_images_expire() {
        let mut im = Images::default();
        let key = im.register("a.png", vec![1; 10], 0).unwrap();
        assert!(im.request(5, key, OWN_TTL_MS - 1).is_some());
        assert!(im.request(5, key, OWN_TTL_MS).is_none());
        im.prune(OWN_TTL_MS);
        assert!(im.own.is_empty());
        // Oczekiwany: porcja odnawia czas, cisza dłuższa niż EXPECTED_TTL_MS – zapomniany.
        let data = vec![7u8; 30];
        let k = ImageKey::of(&data);
        im.expect(k, 0);
        assert!(im.part(k, Some("x".into()), &data[..10], 1000).is_none());
        assert!(
            im.part(k, None, &data[10..20], 1000 + EXPECTED_TTL_MS)
                .is_none()
        );
        assert_eq!(im.expected_len(), 0);
        im.expect(k, 0);
        im.expect(ImageKey { size: 5, crc: 1 }, EXPECTED_TTL_MS);
        assert_eq!(im.expected_len(), 1);
    }

    #[test]
    fn request_keeps_image_until_sent() {
        let mut im = Images::default();
        let key = im.register("p.gif", b"GIF89a....".to_vec(), 0).unwrap();
        // Kolejka pełna (sent nie wywołane) – obrazek zostaje do następnej prośby.
        assert!(im.request(9, key, 0).is_some());
        assert!(im.request(9, key, 0).is_some());
        im.sent(9, key);
        assert!(im.request(9, key, 0).is_none());
    }

    #[test]
    fn requests_answered_once() {
        let mut imgs = Images::default();
        let key = imgs.register("p.gif", b"GIF89a....".to_vec(), 0).unwrap();
        let req = image_request(9, key);
        let r = parse(&req[8 + 13..]);
        assert_eq!(r.image_request, Some(key));
        assert!(answer(&mut imgs, 9, key));
        assert!(!answer(&mut imgs, 9, key));
    }
}
