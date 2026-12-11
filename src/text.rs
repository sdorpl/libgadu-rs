//! Na podstawie dodatku Hejka GG (`src/text.rs`).
//!
//! Tekst wiadomości GG 11: zwykły tekst i jego postać XHTML (`<span>…</span>`), którą serwer
//! przyjmuje razem z tekstem. Wiadomości z sieci są obce: zamiana XHTML na tekst nie
//! interpretuje znaczników, tylko je usuwa (`<br>` → nowy wiersz) i rozwija encje.

/// Tekst → XHTML wysyłany razem z wiadomością (znaki specjalne jako encje).
pub fn to_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    out.push_str("<span>");
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' => out.push_str("<br>"),
            '\r' => {}
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
    out.push_str("</span>");
    out
}

/// Tekst do treści elementu XML (lista kontaktów): znaki specjalne jako encje, znaki sterujące
/// pominięte.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Rozwija encje XML/HTML (nazwane podstawowe i liczbowe). Nieznane zostają bez zmian.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // Szukanie w bajtach – cięcie tekstu w połowie znaku UTF-8 kończyło się paniką.
        let Some(end) = rest.bytes().take(12).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16)
                .ok()
                .and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Nazwa obrazka GG z atrybutu `<img name="…">`: 16 cyfr szesnastkowych (suma CRC32 i rozmiar).
fn img_name(tag: &str) -> Option<String> {
    let rest = tag.strip_prefix("img")?.trim_start();
    let rest = rest.strip_prefix("name=")?;
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let name = rest.get(1..17)?;
    (rest[17..].starts_with(quote) && name.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| name.to_ascii_lowercase())
}

/// Znacznik obrazka w treści dla programu (`{image:<nazwa>}`).
pub fn image_marker(name: &str) -> String {
    format!("{{image:{name}}}")
}

/// XHTML wiadomości → tekst: znaczniki usunięte, `<br>` i koniec akapitu → nowy wiersz, obrazek
/// GG (`<img name="…">`) → znacznik `{image:<nazwa>}`.
pub fn from_html(html: &str) -> String {
    // Tekst między obrazkami rozwijany osobno – znacznik nie powstanie z encji.
    let mut out = String::with_capacity(html.len());
    let mut text = String::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        text.push_str(&rest[..i]);
        let Some(end) = rest[i..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[i + 1..i + end]
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if tag == "br" || (tag == "p" && rest[i + 1..].starts_with('/')) {
            text.push('\n');
        } else if tag == "img"
            && let Some(name) = img_name(&rest[i + 1..i + end].to_ascii_lowercase())
        {
            out.push_str(&unescape(&text));
            text.clear();
            out.push_str(&image_marker(&name));
        }
        rest = &rest[i + end + 1..];
    }
    text.push_str(rest);
    out.push_str(&unescape(&text));
    out
}

/// Nazwy obrazków GG (`{image:<16 cyfr szesnastkowych>}`) w treści – bez powtórzeń.
pub fn image_names(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = body;
    while let Some(i) = rest.find("{image:") {
        rest = &rest[i + 7..];
        if let Some(name) = rest.get(..16)
            && rest[16..].starts_with('}')
            && name.bytes().all(|b| b.is_ascii_hexdigit())
            && !out.iter().any(|n| n == name)
        {
            out.push(name.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_become_markers() {
        let html = "<span>a&lt;b<IMG NAME=\"0123456789ABCDEF\"> c &#123;image:x}<img name='zz'><img name=\"0123\"></span>";
        let t = from_html(html);
        assert_eq!(t, "a<b{image:0123456789abcdef} c {image:x}");
        assert_eq!(image_names(&t), vec!["0123456789abcdef".to_owned()]);
        assert_eq!(
            image_names("{image:0123456789abcdef}{image:0123456789abcdef}{image:0123456789abcdeg}"),
            vec!["0123456789abcdef".to_owned()]
        );
        assert!(image_names("{image:0123456789abcde").is_empty());
    }

    #[test]
    fn text_to_html_escapes() {
        assert_eq!(
            to_html("a<b> & \"c\"\r\nd"),
            "<span>a&lt;b&gt; &amp; &quot;c&quot;<br>d</span>"
        );
    }

    #[test]
    fn html_to_text_strips_markup() {
        assert_eq!(
            from_html(
                "<span style=\"color:#000\">Cześć<br/>tu &lt;b&gt; &amp; &#261;&#x105;</span>"
            ),
            "Cześć\ntu <b> & ąą"
        );
        assert_eq!(from_html("<p>raz</p><p>dwa</p>"), "raz\ndwa\n");
        assert_eq!(from_html("ucięty <span"), "ucięty ");
        assert_eq!(unescape("a & b &bogus; &#xZZ;"), "a & b &bogus; &#xZZ;");
        // Znaki wielobajtowe tuż po „&” – bez paniki.
        assert_eq!(unescape("&zażółć gęślą;"), "&zażółć gęślą;");
        assert_eq!(unescape("&ąąąąąą&amp;"), "&ąąąąąą&");
    }

    #[test]
    fn round_trip() {
        let t = "Hej <ty>\n& \"ty\" 'też'";
        assert_eq!(from_html(&to_html(t)), t);
    }
}
