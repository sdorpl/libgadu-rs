//! Lista kontaktów przez HTTP (`unicontacterUrl`) i zaproszenia (`invitationsUrl`) – klient
//! GG na Androida nie używa `USERLIST100`:
//!
//! - `GET /contactList/user,<numer>?groups=all&attributes=…&changedFromVersion=<v>`
//!   z nagłówkiem `x-contactlist-version` – lista (zmiany od wersji);
//! - `POST /contactList/user,<numer>` – zmiany (treść JSON), `DELETE` z treścią – usunięcie;
//! - `POST /addressBookExport/user,<numer>` – eksport książki adresowej (JSON spakowany
//!   gzip, `Content-Encoding: gzip`);
//! - zaproszenia: `POST /invitations.json` (`recipient`, `context`),
//!   `PUT /invitations/user,<numer>/id,<id>` (`status`, `additionalStatus`), `GET` – stan.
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
}
