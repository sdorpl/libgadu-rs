//! Hub GG – wskazuje serwer dla numeru. Zachowanie klienta GG na Androida: `GET` na adres
//! z `fmnumber=` na końcu, do którego dochodzą parametry `tls2=1`, `version=<identyfikator
//! klienta>` i `fmnumber=<numer>`; odpowiedź „`<kod> <tls> <host[:port]> …`” (spacje, co
//! najmniej 4 pola), drugie pole `1` – TLS, port domyślny 8074; pusta odpowiedź albo
//! „notoperating” – serwery nie działają.

/// Adres hubu z klienta GG (zwykłe HTTP).
pub const DEFAULT_URL: &str =
    "http://mobile.gadu-gadu.pl/appmsg/appsvc/appmsg_mgg.asp?tls=1&fmnumber=";
/// Port domyślny serwera GG.
pub const DEFAULT_PORT: u16 = 8074;
/// Najdłuższa przyjmowana odpowiedź hubu.
pub const MAX_REPLY: usize = 4096;

/// Kodowanie wartości parametru adresu (znaki spoza zestawu bezpiecznego – `%XX`).
pub fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Adres zapytania.
pub fn request_url(base: &str, user_agent: &str, uin: u32) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!(
        "{base}{sep}tls2=1&version={}&fmnumber={uin}",
        encode_query(user_agent)
    )
}

/// Serwer wskazany przez hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

/// Odczyt odpowiedzi; `None` – serwery nie działają albo odpowiedź nieczytelna.
pub fn parse_reply(body: &str) -> Option<Server> {
    if body.is_empty() || body.len() > MAX_REPLY || body.contains("notoperating") {
        return None;
    }
    let parts: Vec<&str> = body.split(' ').collect();
    if parts.len() < 4 {
        return None;
    }
    let tls = parts[1] == "1";
    let (host, port) = match parts[2].split_once(':') {
        Some((h, p)) => (h, p.trim().parse::<u16>().ok()?),
        None => (parts[2], DEFAULT_PORT),
    };
    let host = host.trim();
    let valid = !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b));
    valid.then(|| Server {
        host: host.to_owned(),
        port,
        tls,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url() {
        assert_eq!(
            request_url(DEFAULT_URL, "Wasky's GGProtocol/Android", 123),
            "http://mobile.gadu-gadu.pl/appmsg/appsvc/appmsg_mgg.asp?tls=1&fmnumber=&tls2=1&version=Wasky%27s%20GGProtocol%2FAndroid&fmnumber=123"
        );
    }

    #[test]
    fn replies() {
        assert_eq!(
            parse_reply("0 1 91.214.237.10:443 91.214.237.10"),
            Some(Server {
                host: "91.214.237.10".into(),
                port: 443,
                tls: true
            })
        );
        assert_eq!(parse_reply("0 0 s1.gadu-gadu.pl x y").unwrap().port, 8074);
        assert_eq!(parse_reply("notoperating"), None);
        assert_eq!(parse_reply("0 1 host"), None);
        assert_eq!(parse_reply("0 1 ho;st 1"), None);
        assert_eq!(parse_reply(""), None);
    }
}
