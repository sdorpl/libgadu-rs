//! Lista kontaktów przez HTTP (`unicontacterUrl`) i zaproszenia (`invitationsUrl`) – klient
//! GG na Androida nie używa `USERLIST100`:
//!
//! - `GET /contactList/user,<numer>?groups=all&attributes=…&changedFromVersion=<v>`
//!   z nagłówkiem `x-contactlist-version` – lista (zmiany od wersji);
//! - `POST /contactList/user,<numer>` – zmiany (treść JSON), `DELETE` z treścią – usunięcie;
//! - `POST /addressBookExport/user,<numer>` – eksport książki adresowej (JSON spakowany
//!   gzip, `Content-Encoding: gzip`);
//! - zaproszenia: `POST /invitations.json` (`recipient`, `context`),
//!   `PUT /invitations/user,<numer>/id,<id>` (`status`, `additionalStatus`), `GET` – stan; odmowa – [`invite_result`] (kod z `result.errorData.systemCode`).
//!
//! Pakiet sesji `USERLIST100_VERSION` (0x5c) mówi, że lista zmieniła się w innym miejscu.
//! Format JSON zmian – z serwera (biblioteka przekazuje go bez zmian).

use std::io::Write;

use super::{HttpRequest, Token, Urls, key};

/// Atrybuty kontaktów pobierane przez klienta GG.
pub const ATTRIBUTES: &str = "ShowName,GGNumber,MobilePhone,HomePhone,Email,WwwAddress,FlagFriend,NoArchive,hasUnknownGGAccount";

pub fn get_list(
    urls: &Urls,
    token: &Token,
    uin: u32,
    version: u32,
    changed_from: u32,
) -> Option<HttpRequest> {
    let path = format!(
        "/contactList/user,{uin}?groups=all&attributes={ATTRIBUTES}&changedFromVersion={changed_from}"
    );
    Some(
        HttpRequest::new("GET", urls.url(key::UNICONTACTER, &path)?)
            .token(token)
            .header("x-contactlist-version", version.to_string()),
    )
}

pub fn post_changes(
    urls: &Urls,
    token: &Token,
    uin: u32,
    version: u32,
    json: Vec<u8>,
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "POST",
            urls.url(key::UNICONTACTER, &format!("/contactList/user,{uin}"))?,
        )
        .token(token)
        .header("x-contactlist-version", version.to_string())
        .bytes("application/json; charset=UTF-8", json),
    )
}

pub fn delete(
    urls: &Urls,
    token: &Token,
    uin: u32,
    version: u32,
    json: Vec<u8>,
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "DELETE",
            urls.url(key::UNICONTACTER, &format!("/contactList/user,{uin}"))?,
        )
        .token(token)
        .header("x-contactlist-version", version.to_string())
        .bytes("application/json; charset=UTF-8", json),
    )
}

/// Eksport książki adresowej (JSON spakowany gzip).
pub fn address_book_export(
    urls: &Urls,
    token: &Token,
    uin: u32,
    json: &[u8],
) -> Option<HttpRequest> {
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(json).ok()?;
    let data = z.finish().ok()?;
    Some(
        HttpRequest::new(
            "POST",
            urls.url(key::UNICONTACTER, &format!("/addressBookExport/user,{uin}"))?,
        )
        .token(token)
        .header("Content-Encoding", "gzip")
        .bytes("application/json; charset=UTF-8", data),
    )
}

pub fn invite(urls: &Urls, token: &Token, recipient: &str, context: &str) -> Option<HttpRequest> {
    Some(
        HttpRequest::new("POST", urls.url(key::INVITATIONS, "/invitations.json")?)
            .token(token)
            .form([
                ("recipient", Some(recipient.to_owned())),
                ("context", Some(context.to_owned())),
            ]),
    )
}

pub fn invitation_status(
    urls: &Urls,
    token: &Token,
    user: u64,
    id: &str,
    status: &str,
    additional: Option<i32>,
) -> Option<HttpRequest> {
    let path = format!("/invitations/user,{user}/id,{}", super::encode(id));
    Some(
        HttpRequest::new("PUT", urls.url(key::INVITATIONS, &path)?)
            .token(token)
            .form([
                ("status", Some(status.to_owned())),
                ("additionalStatus", additional.map(|a| a.to_string())),
            ]),
    )
}

pub fn get_invitation(urls: &Urls, token: &Token, uin: u32, id: &str) -> Option<HttpRequest> {
    let path = format!("/invitations/user,{uin}/id,{}", super::encode(id));
    Some(HttpRequest::new("GET", urls.url(key::INVITATIONS, &path)?).token(token))
}

/// Odmowa wysłania zaproszenia (`POST /invitations.json`) – jak w kliencie GG: przy odpowiedzi
/// innej niż 2xx (poza 401) kod błędu bierze się z treści, `result.errorData.systemCode`
/// (obok `result.errorMsg`); sam kod HTTP (np. 409) rozróżnia tylko brak kodu w treści.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteError {
    /// 401 – token nieważny.
    Unauthorized,
    /// Kod 4 – zaproszenie już wysłane („już istnieje”).
    AlreadySent,
    /// Kod 6 – nie można zaprosić siebie.
    SelfInvite,
    /// Kod 21 – klient GG nic nie pokazuje.
    Silent,
    /// Kod 24 – odbiorca nas zablokował.
    Blocked,
    /// Kod 26 – klient GG pokazuje zachętę do GG Premium (limit zaproszeń).
    Limit,
    /// Inny kod z treści.
    Code(i64),
    /// Bez czytelnego kodu – tylko kod HTTP.
    Http(u16),
}

impl InviteError {
    fn from_code(code: i64) -> Self {
        match code {
            4 => Self::AlreadySent,
            6 => Self::SelfInvite,
            21 => Self::Silent,
            24 => Self::Blocked,
            26 => Self::Limit,
            c => Self::Code(c),
        }
    }
}

/// Wynik wysłania zaproszenia z kodu HTTP i treści odpowiedzi.
pub fn invite_result(status: u16, body: &[u8]) -> Result<(), InviteError> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    if status == 401 {
        return Err(InviteError::Unauthorized);
    }
    let code = super::json(body).and_then(|v| {
        v.get("result")?
            .get("errorData")?
            .get("systemCode")?
            .as_i64()
    });
    Err(code.map_or(InviteError::Http(status), InviteError::from_code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_requests() {
        let u = Urls::default();
        let t = Token::new("t").unwrap();
        let r = get_list(&u, &t, 5, 3, 2).unwrap();
        assert!(r.url.starts_with(
            "https://contacter.mpa.gg.pl/contactList/user,5?groups=all&attributes=ShowName,"
        ));
        assert!(r.url.ends_with("&changedFromVersion=2"));
        assert!(
            r.headers
                .contains(&("x-contactlist-version".into(), "3".into()))
        );
        let e = address_book_export(&u, &t, 5, b"{}").unwrap();
        let data = e.encoded_body().unwrap().1;
        assert_eq!(&data[..2], &[0x1f, 0x8b]);
        assert_eq!(
            invite(&u, &t, "a", "b").unwrap().url,
            "https://invitations.mpa.gg.pl/invitations.json"
        );
    }

    #[test]
    fn invite_errors() {
        let e = |s, b: &[u8]| invite_result(s, b);
        assert_eq!(e(200, b""), Ok(()));
        assert_eq!(e(401, b"{}"), Err(InviteError::Unauthorized));
        let body = |c: &str| {
            format!(r#"{{"result":{{"errorMsg":"x","errorData":{{"systemCode":{c}}}}}}}"#)
        };
        assert_eq!(e(409, body("4").as_bytes()), Err(InviteError::AlreadySent));
        assert_eq!(e(409, body("6").as_bytes()), Err(InviteError::SelfInvite));
        assert_eq!(e(400, body("21").as_bytes()), Err(InviteError::Silent));
        assert_eq!(e(403, body("24").as_bytes()), Err(InviteError::Blocked));
        assert_eq!(e(429, body("26").as_bytes()), Err(InviteError::Limit));
        assert_eq!(e(400, body("99").as_bytes()), Err(InviteError::Code(99)));
        assert_eq!(
            e(409, body("\"4\"").as_bytes()),
            Err(InviteError::Http(409))
        );
        assert_eq!(e(500, b"<html>"), Err(InviteError::Http(500)));
        assert_eq!(e(409, b""), Err(InviteError::Http(409)));
    }
}
