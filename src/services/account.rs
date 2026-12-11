//! Konto GG i nowe sposoby logowania (centrum logowania `authCenterUrl`):
//!
//! - **logowanie w sesji** – `CliLogin` z hasłem jawnym tekstem w TLS (`hashAlgorithm` 5)
//!   albo z tokenem logowania (pole 18) – [`crate::session::Config`];
//! - **zalogowana strona konta bez hasła** – `POST <authcenterTokenUrl><numer>` z tokenem
//!   usług i pustą treścią → `result.token` (jednorazowy kod) → przeglądarka
//!   `<editProfileUrl>?target=profile|restore|migration&code=…&userId=…`;
//! - **zakładanie konta** (`/api/account`): kanał (e-mail albo telefon), hasło, zgody
//!   (`england_*` – migracja kont i zgody marketingowe), identyfikator urządzenia; potem
//!   kod potwierdzenia (`/api/account/confirmationToken`), potwierdzenie z kodem
//!   i reCAPTCHA (`/api/account/confirm`), telefon (`addPhone`, `confirmPhone`);
//! - **potwierdzenie numeru telefonu** (`/users/gg/pl:<numer>/channels/phoneNumber/…`).
//!
//! Nagłówek `Authorization` żądań `/api/account/*` podaje program (wartość z poprzedniego
//! kroku – w analizie klienta nie ustalono jej postaci). Sprawdzone na serwerze: tylko
//! kod strony konta (odpowiedź 411 bez `Content-Length`); reszta – z analizy klienta.

use super::{HttpRequest, Reply, Token, Urls, encode, key, query};

/// Strony docelowe zalogowanej strony konta.
pub const TARGETS: [&str; 3] = ["profile", "restore", "migration"];

/// Jednorazowy kod do strony konta (`authcenterTokenUrl`, szablon z `%USER%`).
pub fn session_code_request(urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
    let url = urls.template(key::AUTHCENTER_TOKEN, &[("USER", &uin.to_string())])?;
    Some(HttpRequest::new("POST", url).token(token))
}

/// Kod z odpowiedzi (znaki `[A-Za-z0-9-_.~]`, do 1024).
pub fn read_session_code(r: &Reply) -> Option<String> {
    if !r.ok() {
        return None;
    }
    let t = r.json()?.get("result")?.get("token")?.as_str()?.to_owned();
    let ok = !t.is_empty()
        && t.len() <= 1024
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b));
    ok.then_some(t)
}

/// Adres strony konta do otwarcia w przeglądarce (`editProfileUrl`: szablon z `%TOKEN%`
/// i `%UIN%`; `target` – [`TARGETS`]).
pub fn account_page_url(urls: &Urls, uin: u32, code: &str, target: &str) -> Option<String> {
    if !TARGETS.contains(&target) || code.is_empty() {
        return None;
    }
    let u = urls.template(
        key::EDIT_PROFILE,
        &[("TOKEN", code), ("UIN", &uin.to_string())],
    )?;
    Some(u.replace("target=profile", &format!("target={target}")))
}

/// Strona migracji konta (`englandMigrationUrl`, szablon z `%UIN%`).
pub fn migration_page_url(urls: &Urls, uin: u32) -> Option<String> {
    urls.template(key::ENGLAND_MIGRATION, &[("UIN", &uin.to_string())])
}

/// Strony WWW konta z konfiguracji: rejestracja, przypomnienie hasła, regulamin, prywatność.
pub fn registration_page_url(urls: &Urls) -> Option<&str> {
    urls.get(key::REGISTRATION)
}

pub fn remind_password_page_url(urls: &Urls) -> Option<&str> {
    urls.get(key::AUTHCENTER_REMIND)
}

/// Dane nowego konta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAccount {
    /// Kanał: adres e-mail albo numer telefonu.
    pub channel: String,
    pub password: String,
    pub england_migrated: bool,
    pub terms_commercial: bool,
    pub terms_marketing: bool,
    pub terms_profiling: bool,
    pub uid: String,
}

fn api(urls: &Urls, path: &str, lang: &str) -> Option<String> {
    urls.url(
        key::AUTH_CENTER,
        &format!("{path}{}", query([("lang", Some(lang.to_owned()))])),
    )
}

/// Zakładanie konta.
pub fn create_account(urls: &Urls, lang: &str, a: &NewAccount) -> Option<HttpRequest> {
    let b = |v: bool| Some(v.to_string());
    Some(
        HttpRequest::new("POST", api(urls, "/api/account", lang)?).form([
            ("channel", Some(a.channel.clone())),
            ("password", Some(a.password.clone())),
            ("england_migrated", b(a.england_migrated)),
            ("terms_commercial_england", b(a.terms_commercial)),
            ("terms_marketing_england", b(a.terms_marketing)),
            ("terms_profiling_england", b(a.terms_profiling)),
            ("uid", Some(a.uid.clone())),
        ]),
    )
}

/// Prośba o kod potwierdzenia (pusta treść).
pub fn request_confirmation_token(
    urls: &Urls,
    authorization: &str,
    lang: &str,
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new("POST", api(urls, "/api/account/confirmationToken", lang)?)
            .header("Authorization", authorization),
    )
}

/// Potwierdzenie konta kodem i odpowiedzią reCAPTCHA.
pub fn confirm_account(
    urls: &Urls,
    authorization: &str,
    lang: &str,
    code: &str,
    captcha: &str,
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new("POST", api(urls, "/api/account/confirm", lang)?)
            .header("Authorization", authorization)
            .form([
                ("confirmationToken", Some(code.to_owned())),
                ("captcha", Some(captcha.to_owned())),
            ]),
    )
}

pub fn add_phone(urls: &Urls, authorization: &str, lang: &str, phone: &str) -> Option<HttpRequest> {
    Some(
        HttpRequest::new("POST", api(urls, "/api/account/addPhone", lang)?)
            .header("Authorization", authorization)
            .form([("phone", Some(phone.to_owned()))]),
    )
}

pub fn confirm_phone(
    urls: &Urls,
    authorization: &str,
    lang: &str,
    code: &str,
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new("POST", api(urls, "/api/account/confirmPhone", lang)?)
            .header("Authorization", authorization)
            .form([("confirmationToken", Some(code.to_owned()))]),
    )
}

/// Stan potwierdzenia numeru telefonu konta.
pub fn phone_confirmation_info(urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "GET",
            urls.url(
                key::AUTH_CENTER,
                &format!("/users/gg/pl:{uin}/phoneNumberConfirmationInfo"),
            )?,
        )
        .token(token),
    )
}

/// Wysłanie kodu SMS na numer telefonu.
pub fn phone_send_code(
    urls: &Urls,
    token: &Token,
    uin: u32,
    phone: &str,
    language: &str,
) -> Option<HttpRequest> {
    let path = format!("/users/gg/pl:{uin}/channels/phoneNumber/{}", encode(phone));
    Some(
        HttpRequest::new("POST", urls.url(key::AUTH_CENTER, &path)?)
            .token(token)
            .header("Content-Language", language),
    )
}

/// Potwierdzenie numeru telefonu kodem SMS.
pub fn phone_confirm(
    urls: &Urls,
    token: &Token,
    uin: u32,
    phone: &str,
    code: &str,
) -> Option<HttpRequest> {
    let path = format!(
        "/users/gg/pl:{uin}/channels/phoneNumber/{}/confirmation",
        encode(phone)
    );
    Some(
        HttpRequest::new("POST", urls.url(key::AUTH_CENTER, &path)?)
            .token(token)
            .form([("token", Some(code.to_owned()))]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_page() {
        let u = Urls::default();
        let t = Token::new("t").unwrap();
        assert_eq!(
            session_code_request(&u, &t, 5).unwrap().url,
            "https://login.mpa.gg.pl/sessionToken/user,5"
        );
        let r = Reply {
            status: 200,
            headers: vec![],
            body: br#"{"result":{"token":"ab-1"}}"#.to_vec(),
        };
        let code = read_session_code(&r).unwrap();
        assert_eq!(
            account_page_url(&u, 5, &code, "profile").unwrap(),
            "https://login.gg.pl/mobileauthorize?target=profile&code=ab-1&userId=5"
        );
        assert!(account_page_url(&u, 5, &code, "x").is_none());
        let bad = Reply {
            status: 200,
            headers: vec![],
            body: br#"{"result":{"token":"a&b"}}"#.to_vec(),
        };
        assert!(read_session_code(&bad).is_none());
    }

    #[test]
    fn registration() {
        let u = Urls::default();
        let a = NewAccount {
            channel: "a@b.pl".into(),
            password: "p".into(),
            england_migrated: false,
            terms_commercial: true,
            terms_marketing: false,
            terms_profiling: false,
            uid: "d".into(),
        };
        let r = create_account(&u, "pl", &a).unwrap();
        assert_eq!(r.url, "https://login.mpa.gg.pl/api/account?lang=pl");
        let body = String::from_utf8(r.encoded_body().unwrap().1).unwrap();
        assert!(body.starts_with(
            "channel=a%40b.pl&password=p&england_migrated=false&terms_commercial_england=true"
        ));
        let r = phone_confirm(&u, &Token::new("t").unwrap(), 5, "+48 1", "123").unwrap();
        assert_eq!(
            r.url,
            "https://login.mpa.gg.pl/users/gg/pl:5/channels/phoneNumber/%2B48%201/confirmation"
        );
    }
}
