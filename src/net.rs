//! Warstwa sieciowa na tokio (funkcja `tokio`): wykonuje akcje [`Session`] – hub (zwykłe
//! HTTP jak w kliencie GG), połączenie z serwerem (TLS – rustls z certyfikatami
//! `webpki-roots`; limit 60 s jak w kliencie GG), pętlę odbioru i zegar – oraz prosty klient
//! HTTPS usług ([`https`]).
//!
//! ```no_run
//! # async fn f() {
//! use gadu::{net::Client, status, Config};
//! let (client, mut events) = Client::start(Config::new(123, "hasło"));
//! client.with(|s, now| s.set_status(u32::from(status::AVAIL), "", false, 0, now));
//! while let Some(e) = events.recv().await {
//!     println!("{e:?}");
//! }
//! # }
//! ```

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

use crate::services::{HttpRequest, MAX_REPLY, Reply};
use crate::session::{Action, Config, Event, Session};

/// Limit połączenia z serwerem (klient GG: 60 s) i zapytania HTTP.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Błąd sieci.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetError(pub String);

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NetError {}

fn err(e: impl std::fmt::Display) -> NetError {
    NetError(e.to_string())
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

// Backend ring jak w Hejka IM (bez cmake i nasm); bez algorytmów postkwantowych.
#[allow(deprecated)]
fn tls_connector() -> TlsConnector {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map(|b| b.with_root_certificates(roots).with_no_client_auth())
        .expect("ring obsługuje domyślne wersje TLS");
    TlsConnector::from(Arc::new(cfg))
}

async fn open(host: &str, port: u16, tls: bool) -> Result<Box<dyn Stream>, NetError> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| err("limit czasu połączenia"))?
        .map_err(err)?;
    tcp.set_nodelay(true).map_err(err)?;
    if !tls {
        return Ok(Box::new(tcp));
    }
    let name = ServerName::try_from(host.to_owned()).map_err(err)?;
    let s = tokio::time::timeout(CONNECT_TIMEOUT, tls_connector().connect(name, tcp))
        .await
        .map_err(|_| err("limit czasu TLS"))?
        .map_err(err)?;
    Ok(Box::new(s))
}

/// Części adresu `http(s)://host[:port]/ścieżka`.
fn split_url(url: &str) -> Result<(bool, String, u16, String), NetError> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(err("nieobsługiwany adres"));
    };
    let (authority, path) = rest
        .find(['/', '?'])
        .map_or((rest, "/"), |i| (&rest[..i], &rest[i..]));
    let path = if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_owned()
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().map_err(err)?),
        None => (authority, if tls { 443 } else { 80 }),
    };
    if host.is_empty()
        || host
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || b"-.".contains(&b)))
    {
        return Err(err("zły host"));
    }
    Ok((tls, host.to_owned(), port, path))
}

fn dechunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = b.windows(2).position(|w| w == b"\r\n")?;
        let size_str = std::str::from_utf8(&b[..line_end]).ok()?;
        let size = usize::from_str_radix(size_str.split(';').next()?.trim(), 16).ok()?;
        b = &b[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(b.get(..size)?);
        b = b.get(size + 2..)?;
        if out.len() > MAX_REPLY {
            return None;
        }
    }
}

/// Żądanie HTTP/1.1 (`Connection: close`). Token tylko przez HTTPS.
pub async fn http(req: &HttpRequest) -> Result<Reply, NetError> {
    let (tls, host, port, path) = split_url(&req.url)?;
    if req.authorized && !tls {
        return Err(err("token usług tylko przez HTTPS"));
    }
    let body = req.encoded_body();
    let mut head = format!(
        "{} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nUser-Agent: gadu-rs\r\n",
        req.method
    );
    for (n, v) in &req.headers {
        if n.contains(['\r', '\n', ':']) || v.contains(['\r', '\n']) {
            return Err(err("zły nagłówek"));
        }
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    match &body {
        Some((ct, data)) => head.push_str(&format!(
            "Content-Type: {ct}\r\nContent-Length: {}\r\n",
            data.len()
        )),
        None if matches!(req.method, "POST" | "PUT") => head.push_str("Content-Length: 0\r\n"),
        None => {}
    }
    head.push_str("\r\n");
    let fut = async {
        let mut s = open(&host, port, tls).await?;
        s.write_all(head.as_bytes()).await.map_err(err)?;
        if let Some((_, data)) = &body {
            s.write_all(data).await.map_err(err)?;
        }
        s.flush().await.map_err(err)?;
        let mut raw = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = match s.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => n,
                // Serwery często zamykają TLS bez close_notify – dane już są.
                Err(_) if !raw.is_empty() => break,
                Err(e) => return Err(err(e)),
            };
            raw.extend_from_slice(&buf[..n]);
            if raw.len() > MAX_REPLY + 64 * 1024 {
                return Err(err("za długa odpowiedź"));
            }
        }
        parse_response(&raw).ok_or_else(|| err("nieczytelna odpowiedź HTTP"))
    };
    tokio::time::timeout(HTTP_TIMEOUT, fut)
        .await
        .map_err(|_| err("limit czasu HTTP"))?
}

/// Usługa GG przez HTTPS (odmawia zwykłego HTTP).
pub async fn https(req: &HttpRequest) -> Result<Reply, NetError> {
    if !req.is_https() {
        return Err(err("usługi GG tylko przez HTTPS"));
    }
    http(req).await
}

fn parse_response(raw: &[u8]) -> Option<Reply> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let body = &raw[end + 4..];
    let chunked = headers.iter().any(|(n, v)| {
        n.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked")
    });
    let body = if chunked {
        dechunk(body)?
    } else {
        body.to_vec()
    };
    Some(Reply {
        status,
        headers,
        body,
    })
}

type Job = Box<dyn FnOnce(&mut Session, u64) + Send>;

/// Sesja w osobnym zadaniu tokio.
#[derive(Clone)]
pub struct Client {
    jobs: mpsc::UnboundedSender<Job>,
}

impl Client {
    /// Uruchamia sesję; zdarzenia – z odbiornika.
    pub fn start(cfg: Config) -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (jobs, rx) = mpsc::unbounded_channel();
        let (etx, erx) = mpsc::unbounded_channel();
        tokio::spawn(run(Session::new(cfg), rx, etx));
        (Self { jobs }, erx)
    }

    /// Działanie na sesji (np. `set_status`, `send_text`); `now` – czas sesji w ms.
    pub fn with(&self, f: impl FnOnce(&mut Session, u64) + Send + 'static) -> bool {
        self.jobs.send(Box::new(f)).is_ok()
    }
}

enum Io {
    Hub(Result<String, NetError>),
    Connected(Result<Box<dyn Stream>, NetError>),
}

async fn run(
    mut s: Session,
    mut jobs: mpsc::UnboundedReceiver<Job>,
    events: mpsc::UnboundedSender<Event>,
) {
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u64;
    let (io_tx, mut io_rx) = mpsc::unbounded_channel::<Io>();
    let mut conn: Option<Box<dyn Stream>> = None;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        // Akcje sesji.
        while let Some(a) = s.poll_action() {
            match a {
                Action::HubRequest { url } => {
                    let tx = io_tx.clone();
                    tokio::spawn(async move {
                        let req = HttpRequest::new("GET", url);
                        let r = http(&req).await.and_then(|r| {
                            if r.ok() {
                                Ok(String::from_utf8_lossy(&r.body).into_owned())
                            } else {
                                Err(err(format!("HTTP {}", r.status)))
                            }
                        });
                        let _ = tx.send(Io::Hub(r));
                    });
                }
                Action::Connect { host, port, tls } => {
                    let tx = io_tx.clone();
                    tokio::spawn(async move {
                        let _ = tx.send(Io::Connected(open(&host, port, tls).await));
                    });
                }
                Action::Send(bytes) => {
                    if let Some(c) = conn.as_mut()
                        && let Err(e) = c.write_all(&bytes).await
                    {
                        conn = None;
                        s.disconnected(Some(e.to_string()), now());
                    }
                }
                Action::Disconnect => {
                    if let Some(mut c) = conn.take() {
                        let _ = c.shutdown().await;
                    }
                    s.disconnected(None, now());
                }
            }
        }
        while let Some(e) = s.poll_event() {
            if events.send(e).is_err() {
                return;
            }
        }
        let wait = s.next_timeout().map_or(Duration::from_secs(3600), |t| {
            Duration::from_millis(t.saturating_sub(now()))
        });
        tokio::select! {
            job = jobs.recv() => match job {
                Some(f) => f(&mut s, now()),
                None => {
                    if let Some(mut c) = conn.take() {
                        let _ = c.shutdown().await;
                    }
                    return;
                }
            },
            Some(io) = io_rx.recv() => match io {
                Io::Hub(r) => s.hub_reply(r.as_deref().map_err(|e| e.0.clone()), now()),
                Io::Connected(Ok(c)) => {
                    conn = Some(c);
                    s.connected();
                }
                Io::Connected(Err(e)) => s.disconnected(Some(e.0), now()),
            },
            r = async {
                match conn.as_mut() {
                    Some(c) => c.read(&mut buf).await,
                    None => std::future::pending().await,
                }
            } => match r {
                Ok(0) | Err(_) => {
                    conn = None;
                    let e = match r { Err(e) => Some(e.to_string()), _ => None };
                    s.disconnected(e, now());
                }
                Ok(n) => s.receive(&buf[..n], now()),
            },
            _ = tokio::time::sleep(wait) => s.tick(now()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_responses() {
        assert_eq!(
            split_url("https://a.b/c?d").unwrap(),
            (true, "a.b".into(), 443, "/c?d".into())
        );
        assert_eq!(
            split_url("http://a:81?x").unwrap(),
            (false, "a".into(), 81, "/?x".into())
        );
        assert!(split_url("ftp://a").is_err());
        assert!(split_url("http://a b/").is_err());
        let r = parse_response(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
        )
        .unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"abc"[..]));
    }
}
