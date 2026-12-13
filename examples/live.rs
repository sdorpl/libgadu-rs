//! Próba na prawdziwym serwerze GG – tylko numerem testowym, hasło wyłącznie w środowisku:
//!
//! ```bash
//! GG_UIN=… GG_PASSWORD=… cargo run --features tokio --example live
//! GG_LOGIN=adres@… GG_PASSWORD=… cargo run --features tokio --example live  # e-mail/telefon
//! GG_ROULETTE=1 …   # także jedno losowanie rozmówcy
//! ```
//!
//! Tylko odczyt: logowanie, zdarzenia sesji, stan GG Premium, wizytówka, lista kontaktów
//! (liczba), kod strony konta (bez otwierania), konfiguracja. Nie wysyła wiadomości i niczego
//! nie zmienia. Token i hasło nie są wypisywane.

use std::time::Duration;

use gadu::net::{Client, https};
use gadu::services::{self, Token, Urls, account, contacts, premium, profile, roulette};
use gadu::{Config, Event, status};

fn short(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n {
        format!("{t}…")
    } else {
        t
    }
}

fn describe(e: &Event) -> Option<String> {
    Some(match e {
        Event::AccessToken(_) => "AccessToken(***)".into(),
        Event::Statuses(l) => format!("Statuses({} kontaktów)", l.len()),
        Event::UserData { users, .. } => format!("UserData({} osób)", users.len()),
        Event::Message(m) => format!(
            "Message(od {:?}, {} znaków)",
            m.user,
            m.text.as_deref().map_or(0, |t| t.chars().count())
        ),
        Event::ServerEvent(ev) => format!(
            "ServerEvent(typ {:?}, {} B)",
            ev.generic_type,
            ev.data.len()
        ),
        Event::Pong { .. } => return None,
        other => short(&format!("{other:?}"), 300),
    })
}

#[tokio::main]
async fn main() {
    let password = std::env::var("GG_PASSWORD").expect("GG_PASSWORD");
    let do_roulette = std::env::var("GG_ROULETTE").is_ok();
    let mut cfg = match std::env::var("GG_LOGIN") {
        Ok(login) => Config::with_login(&login, &password),
        Err(_) => Config::new(
            std::env::var("GG_UIN")
                .expect("GG_UIN albo GG_LOGIN")
                .parse()
                .expect("numer"),
            &password,
        ),
    };
    drop(password);
    cfg.installation_id = Some("gadu-rs-test".into());
    let cfg_uin = cfg.uin;
    let (client, mut events) = Client::start(cfg);
    client.with(|s, now| s.set_status(u32::from(status::AVAIL), "", false, 0, now));

    let mut token: Option<Token> = None;
    let mut logged_in = false;
    let mut uin = cfg_uin;
    let mut roulette = roulette::Roulette::default();
    let mut roulette_ticket = None;
    let urls = Urls::default();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);

    loop {
        let e = match tokio::time::timeout_at(deadline, events.recv()).await {
            Ok(Some(e)) => e,
            _ => break,
        };
        if let Some(d) = describe(&e) {
            println!("ZDARZENIE {d}");
        }
        match &e {
            Event::LoggedIn { uin: u, .. } => {
                logged_in = true;
                uin = *u;
            }
            Event::LoginFailed { .. } => break,
            Event::Disconnected {
                reconnect_in_ms: None,
                ..
            } => break,
            Event::ServerEvent(ev) => {
                if let Some(out) = roulette.on_event(ev.generic_type.as_deref(), &ev.data) {
                    println!("LOSOWANIE wynik ze zdarzenia: {out:?}");
                }
            }
            Event::AccessToken(t) if token.is_none() => {
                token = Token::new(t);
                let Some(t) = token.clone() else { continue };
                println!("TOKEN otrzymany ({} znaków)", t.header().len() - 8);

                let r = https(&premium::status_request(&urls, &t, uin).unwrap()).await;
                println!("PREMIUM {:?}", r.as_ref().map(premium::read_status));

                let r = https(&profile::get_person(&urls, &t, uin, "pl").unwrap()).await;
                match &r {
                    Ok(rep) => println!(
                        "WIZYTÓWKA HTTP {} pola: {:?}",
                        rep.status,
                        profile::read_persons(rep)
                            .map(|p| p.first().map(|o| o.keys().cloned().collect::<Vec<_>>()))
                    ),
                    Err(e) => println!("WIZYTÓWKA błąd {e}"),
                }

                let r = https(&contacts::get_list(&urls, &t, uin, 0, 0).unwrap()).await;
                match &r {
                    Ok(rep) => println!(
                        "LISTA HTTP {} {} B, klucze: {:?}, wersja: {:?}",
                        rep.status,
                        rep.body.len(),
                        rep.json().and_then(|v| v
                            .as_object()
                            .map(|o| o.keys().cloned().collect::<Vec<_>>())),
                        rep.header("x-contactlist-version")
                    ),
                    Err(e) => println!("LISTA błąd {e}"),
                }

                let r = https(&account::session_code_request(&urls, &t, uin).unwrap()).await;
                match &r {
                    Ok(rep) => println!(
                        "KOD STRONY KONTA HTTP {}, kod: {}",
                        rep.status,
                        account::read_session_code(rep).is_some()
                    ),
                    Err(e) => println!("KOD STRONY KONTA błąd {e}"),
                }

                let r = https(&services::config_request(Some("4.39.16"), None, None)).await;
                match &r {
                    Ok(rep) => {
                        let u = Urls::from_config(&rep.body, "pl");
                        let c = services::ClientSettings::from_config(&rep.body);
                        println!(
                            "KONFIGURACJA HTTP {} adresy: {:?}, różne od wbudowanych: {:?}, min. wersja: {:?}",
                            rep.status,
                            u.as_ref().map(|u| u.0.len()),
                            u.as_ref().map(|u| u
                                .0
                                .iter()
                                .filter(|(k, v)| urls.0.get(*k) != Some(v))
                                .map(|(k, v)| format!("{k}={v}"))
                                .collect::<Vec<_>>()),
                            c.and_then(|c| c.minimal_version)
                        );
                    }
                    Err(e) => println!("KONFIGURACJA błąd {e}"),
                }

                if do_roulette {
                    let crit = roulette::Criteria::default();
                    let (ticket, req) = roulette.start(&urls, &t, uin, &crit, 0).unwrap();
                    roulette_ticket = Some(ticket);
                    let r = https(&req).await;
                    let out = roulette.on_reply(ticket, r.as_ref().map_err(|e| e.0.clone()));
                    println!(
                        "LOSOWANIE odpowiedź HTTP {:?} → {:?}",
                        r.as_ref().map(|r| r.status),
                        out
                    );
                }
            }
            _ => {}
        }
        if logged_in
            && token.is_some()
            && (!do_roulette || (roulette_ticket.is_some() && !roulette.busy()))
        {
            // chwila na kolejne zdarzenia serwera
            tokio::time::sleep(Duration::from_secs(3)).await;
            while let Ok(e) = events.try_recv() {
                if let Some(d) = describe(&e) {
                    println!("ZDARZENIE {d}");
                }
            }
            break;
        }
    }
    if roulette.busy() {
        println!("LOSOWANIE bez wyniku w czasie próby");
    }
    client.with(|s, now| s.set_status(u32::from(status::NOT_AVAIL), "", false, 0, now));
    tokio::time::sleep(Duration::from_secs(2)).await;
    println!("KONIEC zalogowano={logged_in} token={}", token.is_some());
}
