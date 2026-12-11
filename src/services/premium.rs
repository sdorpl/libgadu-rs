//! GG Premium – jak w kliencie GG na Androida:
//!
//! - **stan**: `GET https://premium-api.gg.pl/v1/gg/ggPremiumStatus/<numer>` (token usług;
//!   adres stały w kliencie, w konfiguracji `gg-premium`) → JSON `ggPremiumActive` (bool)
//!   i `ggPremiumEndTime` (koniec okresu, ms od 1970 – sprawdzone na serwerze);
//! - **limit**: `POST pass/ggpremiumLimit/gg/pl:<numer>` z polem `step` (usługa `passer`;
//!   odpowiedź JSON – w analizie nie ustalono pól, biblioteka podaje ją bez zmian);
//! - **korzyści**: lista z konfiguracji klienta (`ggPremiumBenefits`,
//!   [`super::ClientSettings`]).
//!
//! Zakup (Google Play, `POST /v1/google/orders`) – poza biblioteką (płatności sklepu).

use serde_json::Value;

use super::{HttpRequest, Reply, Token, Urls, key};

/// Stan GG Premium.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub active: bool,
    /// `ggPremiumEndTime` – koniec okresu, ms od 1970 (0 – brak).
    pub end_time: i64,
}

pub fn status_request(urls: &Urls, token: &Token, uin: u32) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "GET",
            urls.url(key::GG_PREMIUM, &format!("/v1/gg/ggPremiumStatus/{uin}"))?,
        )
        .token(token),
    )
}

/// Stan z odpowiedzi (klient GG: błąd HTTP albo brak pól – błąd).
pub fn read_status(r: &Reply) -> Result<Status, String> {
    if !r.ok() {
        return Err(format!("HTTP {}", r.status));
    }
    let v = r.json().ok_or("odpowiedź nie jest JSON")?;
    let active = v
        .get("ggPremiumActive")
        .and_then(Value::as_bool)
        .ok_or("brak ggPremiumActive")?;
    let end_time = v
        .get("ggPremiumEndTime")
        .and_then(Value::as_i64)
        .ok_or("brak ggPremiumEndTime")?;
    Ok(Status { active, end_time })
}

/// Limit GG Premium (usługa `passer`).
pub fn limit_request(
    urls: &Urls,
    token: &Token,
    uin: u32,
    step: Option<i32>,
) -> Option<HttpRequest> {
    Some(
        HttpRequest::new(
            "POST",
            urls.url(key::PASSER, &format!("/pass/ggpremiumLimit/gg/pl:{uin}"))?,
        )
        .token(token)
        .form([("step", step.map(|s| s.to_string()))]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status() {
        let u = Urls::default();
        let t = Token::new("t").unwrap();
        assert_eq!(
            status_request(&u, &t, 5).unwrap().url,
            "https://premium-api.gg.pl/v1/gg/ggPremiumStatus/5"
        );
        let r = Reply {
            status: 200,
            headers: vec![],
            body: br#"{"ggPremiumActive":true,"ggPremiumEndTime":1767225600}"#.to_vec(),
        };
        assert_eq!(
            read_status(&r),
            Ok(Status {
                active: true,
                end_time: 1_767_225_600
            })
        );
        let bad = Reply {
            status: 200,
            headers: vec![],
            body: br#"{"ggPremiumActive":"tak"}"#.to_vec(),
        };
        assert!(read_status(&bad).is_err());
        assert_eq!(
            limit_request(&u, &t, 5, Some(1)).unwrap().url,
            "https://passer.mpa.gg.pl/pass/ggpremiumLimit/gg/pl:5"
        );
    }
}
