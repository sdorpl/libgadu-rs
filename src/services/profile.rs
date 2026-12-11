//! Profil w katalogu (`pubdirUrl`) i awatar (`avatarsUploadUrl`, `avatarsDownloadUrl`).
//!
//! - `GET /persons/user,<numer>` (`Content-Language`) – wizytówka; odpowiedź
//!   `{"result":{"status":0,"users":[{…}]}}`, pola osoby wprost albo w `{"_content": …}`;
//! - `GET /persons?features=statusAIBot&uins[]=…&limit=…&withRestricted=…` i kryteria
//!   (wiek, płeć, miasto) – wyszukiwanie i dane wielu osób;
//! - `PUT /persons/user,<numer>` – **edycja własnego profilu** (formularz: `labelSrc`,
//!   `nick`, `name`, `surname`, `birth`, `gender`, `city`, `phone`, `email`, `wwwUrl`,
//!   `education`, `profession`; pola `None` klient GG pomija). Czy serwer zastępuje cały
//!   profil, czy tylko podane pola – nie wiadomo; [`ProfileUpdate::merged`] składa zapis
//!   bezpieczny w obu przypadkach (świeży odczyt + zmienione pola), jak dodatek Hejka GG;
//! - awatar: `PUT /avatars/user,<numer>` z obrazkiem w treści (typ w `Content-Type`),
//!   `DELETE` – usunięcie; obrazek: `<avatarsDownloadUrl>/<numer>/s,big`.

use serde_json::{Map, Value};

use super::{HttpRequest, Reply, Token, Urls, key, query};

/// Odczyt wizytówki.
pub fn get_person(urls: &Urls, token: &Token, uin: u32, language: &str) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "GET",
            urls.url(key::PUBDIR, &format!("/persons/user,{uin}"))?,
        )
        .token(token)
        .header("Content-Language", language),
    )
}

/// Wyszukiwanie albo dane wielu osób (`criteria` – np. `ageFrom`, `ageTo`, `gender`, `city`).
pub fn search_persons(
    urls: &Urls,
    token: &Token,
    criteria: &[(&str, String)],
    uins: &[u32],
    limit: u32,
    with_restricted: Option<bool>,
    language: &str,
) -> Option<HttpRequest> {
    let mut fields: Vec<(String, Option<String>)> =
        vec![("features".into(), Some("statusAIBot".into()))];
    fields.extend(
        criteria
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some(v.clone()))),
    );
    fields.extend(
        uins.iter()
            .map(|u| ("uins[]".to_owned(), Some(u.to_string()))),
    );
    fields.push(("limit".into(), Some(limit.to_string())));
    fields.push((
        "withRestricted".into(),
        with_restricted.map(|b| b.to_string()),
    ));
    Some(
        HttpRequest::new(
            "GET",
            urls.url(key::PUBDIR, &format!("/persons{}", query(fields)))?,
        )
        .token(token)
        .header("Content-Language", language),
    )
}

/// Osoby z odpowiedzi (`status` 0); pola z `_content` rozwinięte.
pub fn read_persons(r: &Reply) -> Option<Vec<Map<String, Value>>> {
    let v = r.json()?;
    let res = v.get("result")?;
    if res.get("status").and_then(Value::as_i64).unwrap_or(0) != 0 {
        return None;
    }
    let users = res.get("users")?.as_array()?;
    Some(
        users
            .iter()
            .filter_map(Value::as_object)
            .take(1000)
            .map(|u| {
                u.iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            v.get("_content").cloned().unwrap_or_else(|| v.clone()),
                        )
                    })
                    .collect()
            })
            .collect(),
    )
}

/// Pola zapisu profilu (klient GG).
pub const PROFILE_FIELDS: [&str; 12] = [
    "labelSrc",
    "nick",
    "name",
    "surname",
    "birth",
    "gender",
    "city",
    "phone",
    "email",
    "wwwUrl",
    "education",
    "profession",
];

/// Zapis profilu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileUpdate(pub Vec<(String, String)>);

impl ProfileUpdate {
    /// Zmienione pola (nazwa z [`PROFILE_FIELDS`], wartość); inne nazwy – pomijane.
    pub fn new(changes: &[(&str, &str)]) -> Self {
        Self(
            changes
                .iter()
                .filter(|(k, _)| PROFILE_FIELDS.contains(k))
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    /// Bezpieczny zapis: obecny profil (świeżo odczytany) z podmienionymi polami. Pola
    /// liczone przez serwer i złożone są pomijane; `None` – profil w nieoczekiwanej postaci.
    pub fn merged(&self, current: &Map<String, Value>) -> Option<Self> {
        let computed = [
            "id",
            "label",
            "age",
            "status",
            "statusDescription",
            "avatarTimestamp",
            "properties",
        ];
        let mut out: Vec<(String, String)> = Vec::new();
        for (k, v) in current {
            if computed.contains(&k.as_str()) {
                continue;
            }
            let s = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Null => continue,
                _ => return None,
            };
            out.push((k.clone(), s));
        }
        if out.len() > 64 {
            return None;
        }
        for (k, v) in &self.0 {
            match out.iter_mut().find(|(n, _)| n == k) {
                Some(slot) => slot.1 = v.clone(),
                None => out.push((k.clone(), v.clone())),
            }
        }
        Some(Self(out))
    }

    pub fn request(&self, urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
        Some(
            HttpRequest::new(
                "PUT",
                urls.url(key::PUBDIR, &format!("/persons/user,{uin}"))?,
            )
            .token(token)
            .form(self.0.iter().map(|(k, v)| (k.clone(), Some(v.clone())))),
        )
    }
}

/// Największy wysyłany awatar (wartość zachowawcza; limit serwera nieznany).
pub const MAX_AVATAR: usize = 100 * 1024;

/// Typ obrazka po treści (PNG, JPEG, GIF, WebP).
pub fn image_type(d: &[u8]) -> Option<&'static str> {
    if d.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if d.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if d.starts_with(b"GIF87a") || d.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if d.len() >= 12 && &d[..4] == b"RIFF" && &d[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Ustawienie własnego awatara (typ z treści).
pub fn avatar_upload(urls: &Urls, token: &Token, uin: u32, image: Vec<u8>) -> Option<HttpRequest> {
    let kind = image_type(&image).filter(|_| image.len() <= MAX_AVATAR)?;
    Some(
        HttpRequest::new(
            "PUT",
            urls.url(key::AVATARS_UPLOAD, &format!("/avatars/user,{uin}"))?,
        )
        .token(token)
        .bytes(kind, image),
    )
}

pub fn avatar_delete(urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "DELETE",
            urls.url(key::AVATARS_UPLOAD, &format!("/avatars/user,{uin}"))?,
        )
        .token(token),
    )
}

/// Awatar w zadanym rozmiarze, jak klient GG: `<avatarsDownloadUrl>/<numer>/s,<szer>x<wys>`
/// (klient dopisuje jeszcze fragment `#avatarVersion=` – tylko do własnej pamięci podręcznej).
pub fn avatar_url_sized(urls: &Urls, uin: u32, width: u32, height: u32) -> Option<String> {
    (width > 0 && height > 0)
        .then(|| urls.url(key::AVATARS_DOWNLOAD, &format!("/{uin}/s,{width}x{height}")))?
}

/// Adres obrazka awatara (publiczny; rozmiar `s,big` – jak awatary kontaktów w Hejka GG).
pub fn avatar_url(urls: &Urls, uin: u32) -> Option<String> {
    urls.url(key::AVATARS_DOWNLOAD, &format!("/{uin}/s,big"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_merge() {
        let r = Reply {
            status: 200,
            headers: vec![],
            body: br#"{"result":{"status":0,"users":[{"id":"5","nick":{"_content":"A"},"city":"X","birth":"2000-01-01T00:00:00Z","age":26}]}}"#.to_vec(),
        };
        let p = &read_persons(&r).unwrap()[0];
        let up = ProfileUpdate::new(&[("nick", "B"), ("evil", "x")])
            .merged(p)
            .unwrap();
        assert_eq!(
            up.0,
            vec![
                ("birth".into(), "2000-01-01T00:00:00Z".into()),
                ("city".into(), "X".into()),
                ("nick".into(), "B".into())
            ]
        );
        let req = up
            .request(&Urls::default(), &Token::new("t").unwrap(), 5)
            .unwrap();
        assert_eq!(
            (req.method, req.url.as_str()),
            ("PUT", "https://pubdir.mpa.gg.pl/persons/user,5")
        );
    }

    #[test]
    fn avatars() {
        let u = Urls::default();
        let t = Token::new("t").unwrap();
        let r = avatar_upload(&u, &t, 5, b"\x89PNG\r\n\x1a\nxx".to_vec()).unwrap();
        assert_eq!(r.encoded_body().unwrap().0, "image/png");
        assert!(avatar_upload(&u, &t, 5, b"<svg/>".to_vec()).is_none());
        assert_eq!(avatar_url(&u, 5).unwrap(), "https://avatars.gg.pl/5/s,big");
        let s =
            search_persons(&u, &t, &[("city", "Łódź".into())], &[1, 2], 20, None, "pl").unwrap();
        assert!(s.url.ends_with("/persons?features=statusAIBot&city=%C5%81%C3%B3d%C5%BA&uins%5B%5D=1&uins%5B%5D=2&limit=20"));
    }
}
