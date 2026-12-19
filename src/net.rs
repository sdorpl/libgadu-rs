//! Warstwa sieciowa na tokio (funkcja `tokio`): wykonuje akcje [`Session`] – hub (zwykłe
//! HTTP jak w kliencie GG), połączenie z serwerem (TLS – rustls z certyfikatami
//! `webpki-roots`; limit 60 s jak w kliencie GG), pętlę odbioru i zegar – oraz klient HTTP
//! usług ([`Http`], [`https`]).
//!
//! Klient HTTP to `reqwest` (hyper) na rustls z tą samą konfiguracją TLS: pula połączeń
//! keep-alive (kolejne żądania Dysku GG bez nowego TLS), limit braku postępu
//! ([`HTTP_TIMEOUT`]) zamiast limitu całego żądania, limit całkowity zależny od rozmiaru
//! ([`total_timeout`]), wysyłanie treści z pliku ([`Http::send_file`]) i pobieranie do pliku
//! ([`Http::download_file`], do [`MAX_DOWNLOAD`]) bez trzymania całości w pamięci. Domyślny
//! `User-Agent` ([`DEFAULT_AGENT`]) tylko w żądaniu bez własnego.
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
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

use crate::services::{HttpRequest, MAX_REPLY, Reply};
use crate::session::{Action, Config, Event, Session};

/// Limit połączenia z serwerem (klient GG: 60 s; także zestawienie połączenia HTTP).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);
/// Limit braku postępu żądania HTTP: tyle bez wysłanej albo odebranej porcji – błąd. Całe
/// żądanie ma osobny limit zależny od rozmiaru ([`total_timeout`]).
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// Najmniejsze zakładane tempo przesyłania (B/s) w limicie całkowitym.
pub const MIN_RATE: u64 = 16 * 1024;
/// Najdłuższe żądanie HTTP niezależnie od rozmiaru.
pub const MAX_TOTAL: Duration = Duration::from_secs(2 * 3600);
/// Największe pobranie strumieniowe ([`Http::download_file`]).
pub const MAX_DOWNLOAD: u64 = 100 * 1024 * 1024;
/// Bezczynnych połączeń keep-alive na host w puli i jak długo czekają.
pub const POOL_PER_HOST: usize = 4;
pub const POOL_IDLE: Duration = Duration::from_secs(60);
/// `User-Agent` żądań bez własnego.
pub const DEFAULT_AGENT: &str = "gadu-rs";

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
fn tls_config() -> ClientConfig {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map(|b| b.with_root_certificates(roots).with_no_client_auth())
        .expect("ring obsługuje domyślne wersje TLS")
}

fn tls_connector() -> TlsConnector {
    TlsConnector::from(Arc::new(tls_config()))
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

/// Zegar postępu żądania: chwila ostatniego postępu (wysłana porcja treści, nagłówki
/// odpowiedzi, odebrana porcja).
#[derive(Clone)]
struct Progress {
    start: Instant,
    last_ms: Arc<AtomicU64>,
}

impl Progress {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            last_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    fn touch(&self) {
        let ms = self.start.elapsed().as_millis() as u64;
        self.last_ms.fetch_max(ms, Ordering::Relaxed);
    }

    fn last(&self) -> Instant {
        self.start + Duration::from_millis(self.last_ms.load(Ordering::Relaxed))
    }
}

/// Całkowity limit żądania z `bytes` danych (wysyłanych i najwięcej odbieranych): 60 s
/// + czas przesłania przy [`MIN_RATE`], najwyżej [`MAX_TOTAL`].
pub fn total_timeout(bytes: u64) -> Duration {
    (Duration::from_secs(60) + Duration::from_secs(bytes / MIN_RATE)).min(MAX_TOTAL)
}

/// Przyszłość z limitem braku postępu (`idle`, zwykle [`HTTP_TIMEOUT`]) i limitem całkowitym.
async fn guarded<T>(
    progress: &Progress,
    idle: Duration,
    total: Duration,
    fut: impl std::future::Future<Output = Result<T, NetError>>,
) -> Result<T, NetError> {
    let deadline = Instant::now() + total;
    tokio::pin!(fut);
    loop {
        let wake = (progress.last() + idle).min(deadline);
        tokio::select! {
            r = &mut fut => return r,
            _ = tokio::time::sleep_until(wake.into()) => {
                let now = Instant::now();
                if now >= deadline {
                    return Err(err("limit czasu HTTP"));
                }
                if now >= progress.last() + idle {
                    return Err(err("brak postępu HTTP"));
                }
            }
        }
    }
}

/// Odpowiedź pobrana strumieniowo – bez treści (ta poszła do pliku albo pisarza).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Streamed {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// Bajtów treści zapisanych (przy stanie spoza 2xx – 0, treść pominięta).
    pub written: u64,
}

impl Streamed {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Klient HTTP usług: połączenia keep-alive wielokrotnego użytku (pula do
/// [`POOL_PER_HOST`] bezczynnych na host, kolejne żądania Dysku GG nie zestawiają TLS od nowa),
/// rustls z certyfikatami `webpki-roots`, bez przekierowań, proxy i dekompresji. Tani w
/// klonowaniu (pula wspólna). Funkcje [`http`] i [`https`] używają klienta wspólnego
/// ([`Http::shared`]).
#[derive(Clone)]
pub struct Http {
    inner: reqwest::Client,
}

impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Http")
    }
}

impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}

impl Http {
    pub fn new() -> Self {
        let inner = reqwest::Client::builder()
            .use_preconfigured_tls(tls_config())
            .http1_only()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .pool_max_idle_per_host(POOL_PER_HOST)
            .pool_idle_timeout(POOL_IDLE)
            .tcp_nodelay(true)
            .build()
            .expect("konfiguracja klienta HTTP");
        Self { inner }
    }

    /// Klient wspólny dla całego procesu.
    pub fn shared() -> &'static Http {
        static SHARED: std::sync::OnceLock<Http> = std::sync::OnceLock::new();
        SHARED.get_or_init(Http::new)
    }

    /// Żądanie z treścią w pamięci, odpowiedź w pamięci (do [`MAX_REPLY`]). Token tylko
    /// przez HTTPS.
    pub async fn request(&self, req: &HttpRequest) -> Result<Reply, NetError> {
        let body = req.encoded_body();
        let sent = body.as_ref().map_or(0, |(_, d)| d.len() as u64);
        let progress = Progress::new();
        let mut builder = self.builder(req)?;
        builder = match body {
            Some((ct, data)) => builder.header(reqwest::header::CONTENT_TYPE, ct).body(data),
            None if matches!(req.method, "POST" | "PUT") => {
                builder.header(reqwest::header::CONTENT_LENGTH, "0")
            }
            None => builder,
        };
        let total = total_timeout(sent + MAX_REPLY as u64);
        guarded(&progress, HTTP_TIMEOUT, total, async {
            let resp = builder.send().await.map_err(err)?;
            progress.touch();
            let (status, headers) = head(&resp);
            let mut body = Vec::new();
            read_body(resp, &progress, MAX_REPLY as u64, |chunk| {
                body.extend_from_slice(chunk);
                Ok(())
            })
            .await?;
            Ok(Reply {
                status,
                headers,
                body,
            })
        })
        .await
    }

    /// Żądanie z treścią czytaną strumieniowo z `reader` (dokładnie `len` bajtów, typ
    /// `content_type`; treść z `req` jest pomijana) – np. plik z dysku do Dysku GG.
    pub async fn send_reader<R>(
        &self,
        req: &HttpRequest,
        content_type: &str,
        reader: R,
        len: u64,
    ) -> Result<Reply, NetError>
    where
        R: AsyncRead + Send + 'static,
    {
        use futures_util::StreamExt;
        let progress = Progress::new();
        let p = progress.clone();
        let stream = tokio_util::io::ReaderStream::with_capacity(reader.take(len), 64 * 1024).map(
            move |chunk| {
                let chunk = chunk?;
                p.touch();
                Ok::<_, std::io::Error>(chunk)
            },
        );
        let builder = self
            .builder(req)?
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .header(reqwest::header::CONTENT_LENGTH, len)
            .body(reqwest::Body::wrap_stream(stream));
        let total = total_timeout(len + MAX_REPLY as u64);
        guarded(&progress, HTTP_TIMEOUT, total, async {
            let resp = builder.send().await.map_err(err)?;
            progress.touch();
            let (status, headers) = head(&resp);
            let mut body = Vec::new();
            read_body(resp, &progress, MAX_REPLY as u64, |chunk| {
                body.extend_from_slice(chunk);
                Ok(())
            })
            .await?;
            Ok(Reply {
                status,
                headers,
                body,
            })
        })
        .await
    }

    /// Plik z dysku jako treść żądania (strumieniowo; rozmiar z metadanych pliku).
    pub async fn send_file(
        &self,
        req: &HttpRequest,
        content_type: &str,
        path: &std::path::Path,
    ) -> Result<Reply, NetError> {
        let file = tokio::fs::File::open(path).await.map_err(err)?;
        let len = file.metadata().await.map_err(err)?.len();
        self.send_reader(req, content_type, file, len).await
    }

    /// Pobranie strumieniowe: treść odpowiedzi 2xx do `out` (najwyżej `limit` bajtów – więcej
    /// albo `Content-Length` ponad limit to błąd); przy innym stanie treść jest pomijana.
    pub async fn download_to<W>(
        &self,
        req: &HttpRequest,
        out: &mut W,
        limit: u64,
    ) -> Result<Streamed, NetError>
    where
        W: AsyncWrite + Unpin + Send,
    {
        let progress = Progress::new();
        let builder = self.builder(req)?;
        guarded(&progress, HTTP_TIMEOUT, total_timeout(limit), async {
            let resp = builder.send().await.map_err(err)?;
            progress.touch();
            let (status, headers) = head(&resp);
            if !(200..300).contains(&status) {
                return Ok(Streamed {
                    status,
                    headers,
                    written: 0,
                });
            }
            if resp.content_length().is_some_and(|l| l > limit) {
                return Err(err("plik większy niż limit"));
            }
            let mut written = 0u64;
            let mut resp = resp;
            while let Some(chunk) = resp.chunk().await.map_err(err)? {
                progress.touch();
                written += chunk.len() as u64;
                if written > limit {
                    return Err(err("plik większy niż limit"));
                }
                out.write_all(&chunk).await.map_err(err)?;
            }
            out.flush().await.map_err(err)?;
            Ok(Streamed {
                status,
                headers,
                written,
            })
        })
        .await
    }

    /// Pobranie do pliku `path` (do [`MAX_DOWNLOAD`] albo mniejszego `limit`): zapis do
    /// `<path>.part`, `fsync`, potem zmiana nazwy – przerwane pobranie nie zostawia
    /// niepełnego pliku pod docelową nazwą. Przy stanie spoza 2xx pliku nie ma.
    pub async fn download_file(
        &self,
        req: &HttpRequest,
        path: &std::path::Path,
        limit: u64,
    ) -> Result<Streamed, NetError> {
        let mut part = path.as_os_str().to_owned();
        part.push(".part");
        let part = std::path::PathBuf::from(part);
        let mut file = tokio::fs::File::create(&part).await.map_err(err)?;
        let r = self
            .download_to(req, &mut file, limit.min(MAX_DOWNLOAD))
            .await;
        let r = match r {
            Ok(s) if s.ok() => file.sync_all().await.map_err(err).map(|()| s),
            other => other,
        };
        drop(file);
        match r {
            Ok(s) if s.ok() => {
                tokio::fs::rename(&part, path).await.map_err(err)?;
                Ok(s)
            }
            other => {
                let _ = tokio::fs::remove_file(&part).await;
                other
            }
        }
    }

    /// Wspólna część żądania: adres i host sprawdzone, token tylko przez HTTPS, nagłówki bez
    /// znaków końca linii, domyślny `User-Agent` tylko bez własnego.
    fn builder(&self, req: &HttpRequest) -> Result<reqwest::RequestBuilder, NetError> {
        let (tls, _, _, _) = split_url(&req.url)?;
        if req.authorized && !tls {
            return Err(err("token usług tylko przez HTTPS"));
        }
        let method = reqwest::Method::from_bytes(req.method.as_bytes()).map_err(err)?;
        let mut b = self.inner.request(method, &req.url);
        let mut agent = false;
        for (n, v) in &req.headers {
            if n.is_empty() || n.contains(['\r', '\n', ':']) || v.contains(['\r', '\n']) {
                return Err(err("zły nagłówek"));
            }
            agent |= n.eq_ignore_ascii_case("user-agent");
            b = b.header(n.as_str(), v.as_str());
        }
        if !agent {
            b = b.header(reqwest::header::USER_AGENT, DEFAULT_AGENT);
        }
        Ok(b)
    }
}

/// Stan i nagłówki odpowiedzi (wartości spoza UTF-8 – pomijane).
fn head(resp: &reqwest::Response) -> (u16, Vec<(String, String)>) {
    let headers = resp
        .headers()
        .iter()
        .filter_map(|(n, v)| Some((n.as_str().to_owned(), v.to_str().ok()?.trim().to_owned())))
        .collect();
    (resp.status().as_u16(), headers)
}

/// Treść odpowiedzi porcjami (każda to postęp), najwyżej `limit` bajtów.
async fn read_body(
    mut resp: reqwest::Response,
    progress: &Progress,
    limit: u64,
    mut sink: impl FnMut(&[u8]) -> Result<(), NetError>,
) -> Result<(), NetError> {
    if resp.content_length().is_some_and(|l| l > limit) {
        return Err(err("za długa odpowiedź"));
    }
    let mut got = 0u64;
    while let Some(chunk) = resp.chunk().await.map_err(err)? {
        progress.touch();
        got += chunk.len() as u64;
        if got > limit {
            return Err(err("za długa odpowiedź"));
        }
        sink(&chunk)?;
    }
    Ok(())
}

/// Żądanie HTTP/1.1 klientem wspólnym ([`Http::shared`], połączenia wielokrotnego użytku).
/// Token tylko przez HTTPS.
pub async fn http(req: &HttpRequest) -> Result<Reply, NetError> {
    Http::shared().request(req).await
}

/// Usługa GG przez HTTPS (odmawia zwykłego HTTP).
pub async fn https(req: &HttpRequest) -> Result<Reply, NetError> {
    if !req.is_https() {
        return Err(err("usługi GG tylko przez HTTPS"));
    }
    http(req).await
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
    fn urls() {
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
        assert_eq!(total_timeout(0), Duration::from_secs(60));
        assert_eq!(total_timeout(MIN_RATE * 10), Duration::from_secs(70));
        assert_eq!(total_timeout(u64::MAX), MAX_TOTAL);
    }

    #[tokio::test]
    async fn idle_limit_resets_on_progress() {
        let p = Progress::new();
        let idle = Duration::from_millis(80);
        // Bez postępu – błąd po `idle`.
        let r: Result<(), _> =
            guarded(&p, idle, Duration::from_secs(5), std::future::pending()).await;
        assert_eq!(r, Err(err("brak postępu HTTP")));
        // Postęp co 30 ms przez 300 ms – przechodzi, choć trwa dłużej niż `idle`.
        let p = Progress::new();
        let q = p.clone();
        let r = guarded(&p, idle, Duration::from_secs(5), async move {
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(30)).await;
                q.touch();
            }
            Ok(7)
        })
        .await;
        assert_eq!(r, Ok(7));
        // Limit całkowity mimo postępu.
        let p = Progress::new();
        let q = p.clone();
        let r: Result<(), _> = guarded(&p, idle, Duration::from_millis(150), async move {
            loop {
                tokio::time::sleep(Duration::from_millis(20)).await;
                q.touch();
            }
        })
        .await;
        assert_eq!(r, Err(err("limit czasu HTTP")));
    }
}
