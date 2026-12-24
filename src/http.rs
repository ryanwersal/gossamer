use crate::Response;
use anyhow::{Result, bail, ensure};
use reqwest::{Client, redirect::Policy};
use serde::Deserialize;
use std::time::{Duration, SystemTime};
use tokio::{
    sync::Mutex,
    time::{Instant, sleep, sleep_until},
};
use url::Url;

#[derive(Deserialize, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Crawl {
    pub url: Option<Url>,
    pub concurrency: usize,
    pub requests_per_second: usize,
    pub max_urls: usize,
    pub max_bytes: usize,
    pub timeout_secs: u64,
    pub retries: usize,
    pub user_agent: String,
    pub exclude: Vec<String>,
    pub include: Vec<String>,
    pub sitemaps: Vec<String>,
    pub seeds: Vec<String>,
    pub production_origin: Option<Url>,
    pub robots: bool,
    pub assets: bool,
    pub probe_llms: bool,
    pub markdown_alternates: bool,
    pub render: String,
    pub render_paths: Vec<String>,
    pub render_limit: usize,
    pub render_concurrency: usize,
    pub render_timeout_secs: u64,
    pub render_ready: Option<String>,
}
impl Default for Crawl {
    fn default() -> Self {
        Self {
            url: None,
            concurrency: 16,
            requests_per_second: 10,
            max_urls: 25000,
            max_bytes: 8 * 1024 * 1024,
            timeout_secs: 20,
            retries: 2,
            user_agent: format!("Gossamer/{}", env!("CARGO_PKG_VERSION")),
            exclude: vec![],
            include: vec![],
            sitemaps: vec![],
            seeds: vec![],
            production_origin: None,
            robots: true,
            assets: true,
            probe_llms: false,
            markdown_alternates: false,
            render: "off".into(),
            render_paths: vec![],
            render_limit: 10,
            render_concurrency: 2,
            render_timeout_secs: 10,
            render_ready: None,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Auth {
    pub basic: Option<Basic>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Basic {
    pub username_env: String,
    pub password_env: String,
}

impl Basic {
    pub fn read(&self) -> Result<(String, String)> {
        use anyhow::Context;
        let get = |key: &str| {
            std::env::var(key).with_context(|| format!("missing authentication variable {key}"))
        };
        Ok((get(&self.username_env)?, get(&self.password_env)?))
    }
}
pub struct Http {
    read_markdown: bool,
    client: Client,
    root: Url,
    auth: Option<(String, String)>,
    next: Mutex<Instant>,
    interval: Duration,
    max_bytes: usize,
    retries: usize,
}

pub struct Download {
    pub response: Response,
    pub body: String,
}

pub fn safe(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
}

pub(crate) fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub(crate) fn location(response: &Response) -> Option<&Url> {
    // Earlier captures resolved empty Location headers against the request itself.
    if response
        .headers
        .get("location")
        .is_some_and(|value| value.trim().is_empty())
    {
        return None;
    }
    response.location.as_ref().filter(|target| safe(target))
}

pub(crate) fn redirect_target(requested: &Url, mut location: Url) -> Url {
    // RFC 9110 §10.2.2 distinguishes an absent fragment from an explicit empty one.
    if location.fragment().is_none() {
        location.set_fragment(requested.fragment());
    }
    location
}

pub(crate) fn retry_after(value: &str) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let deadline = httpdate::parse_http_date(value).ok()?;
    Some(
        deadline
            .duration_since(SystemTime::now())
            .unwrap_or_default(),
    )
}

impl Http {
    pub fn new(root: &Url, c: &Crawl, auth: &Auth, read_markdown: bool) -> Result<Self> {
        ensure!(safe(root), "expected an HTTP(S) URL without credentials");
        ensure!(
            c.requests_per_second > 0
                && c.concurrency > 0
                && c.max_urls > 0
                && c.max_bytes > 0
                && c.timeout_secs > 0,
            "crawl limits must be positive"
        );
        ensure!(
            auth.basic.is_none()
                || root.scheme() == "https"
                || matches!(root.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
            "Basic auth requires HTTPS or loopback"
        );
        let client = Client::builder()
            .user_agent(&c.user_agent)
            .redirect(Policy::none())
            .timeout(Duration::from_secs(c.timeout_secs))
            .pool_max_idle_per_host(c.concurrency)
            .build()?;
        Ok(Self {
            read_markdown,
            client,
            root: root.clone(),
            auth: auth.basic.as_ref().map(Basic::read).transpose()?,
            next: Mutex::new(Instant::now()),
            interval: Duration::from_secs_f64(1.0 / c.requests_per_second as f64),
            max_bytes: c.max_bytes,
            retries: c.retries,
        })
    }
    async fn pace(&self) {
        loop {
            let deadline = {
                let mut next = self.next.lock().await;
                let now = Instant::now();
                if now >= *next {
                    *next = now + self.interval;
                    return;
                }
                *next
            };
            // In-flight responses can extend the deadline with Retry-After.
            sleep_until(deadline).await;
        }
    }

    async fn request(&self, url: &Url, markdown: bool) -> Result<reqwest::Response> {
        ensure!(
            safe(url) && url.origin() == self.root.origin(),
            "out-of-scope URL"
        );
        for attempt in 0..=self.retries {
            self.pace().await;
            let mut request = self.client.get(url.clone());
            if markdown {
                request = request.header(reqwest::header::ACCEPT, "text/markdown");
            }
            if let Some((u, p)) = &self.auth {
                request = request.basic_auth(u, Some(p));
            }
            let delay = Duration::from_millis(500 << attempt.min(5));
            match request.send().await {
                Ok(r) if matches!(r.status().as_u16(), 429 | 502 | 503 | 504) => {
                    let wait = match r.headers().get("retry-after") {
                        Some(h) => match retry_after(h.to_str()?) {
                            Some(wait) if wait <= Duration::from_secs(60) => wait,
                            _ => return Ok(r),
                        },
                        None if attempt < self.retries => delay,
                        None => return Ok(r),
                    };
                    let mut next = self.next.lock().await;
                    *next = (*next).max(Instant::now() + wait);
                    if attempt == self.retries {
                        return Ok(r);
                    }
                }
                Err(_) if attempt < self.retries => sleep(delay).await,
                other => return Ok(other?),
            }
        }
        unreachable!()
    }
    pub async fn fetch(&self, url: &Url, document: bool) -> Download {
        let (response, bytes) = self.download(url, document).await;
        Download::decode(response, bytes)
    }
    pub(crate) async fn fetch_markdown(&self, url: &Url) -> Download {
        let (response, bytes) = self.download_as(url, true, true).await;
        Download::decode(response, bytes)
    }
    pub async fn download(&self, url: &Url, document: bool) -> (Response, Vec<u8>) {
        self.download_as(url, document, false).await
    }
    async fn download_as(&self, url: &Url, document: bool, markdown: bool) -> (Response, Vec<u8>) {
        let mut response = Response {
            markdown_requested: markdown,
            ..Default::default()
        };
        let started = Instant::now();
        let result: Result<Vec<u8>> = async {
            let mut r = self.request(url, markdown).await?;
            response.status = r.status().as_u16();
            for (k, v) in r.headers() {
                if matches!(
                    k.as_str(),
                    "set-cookie" | "authorization" | "proxy-authorization" | "authentication-info"
                ) {
                    continue;
                }
                if let Ok(v) = v.to_str() {
                    if k.as_str() == "location"
                        && (v.trim().is_empty() || !url.join(v).is_ok_and(|u| safe(&u)))
                    {
                        continue;
                    }
                    response
                        .headers
                        .entry(k.to_string())
                        .and_modify(|s| {
                            // Crawler scopes reset on each X-Robots-Tag line.
                            s.push_str(if k == "x-robots-tag" { "\n" } else { ", " });
                            s.push_str(v)
                        })
                        .or_insert_with(|| v.to_owned());
                }
            }
            if is_redirect(response.status) {
                response.location = response
                    .headers
                    .get("location")
                    .and_then(|s| url.join(s).ok())
                    .filter(safe);
            }
            let length = r.content_length();
            response.bytes = usize::try_from(length.unwrap_or_default()).unwrap_or(usize::MAX);
            if !r.status().is_success() {
                return Ok(Vec::new());
            }
            let retain = document
                || is_html(&response)
                || media_type(&response).eq_ignore_ascii_case("text/css")
                || (self.read_markdown && is_markdown(&response));
            // Count streamed assets without buffering them if no length was supplied.
            if !retain && (length.is_some() || !is_asset(&response)) {
                return Ok(Vec::new());
            }
            let mut body = Vec::new();
            response.bytes = 0;
            while let Some(chunk) = r.chunk().await? {
                response.bytes += chunk.len();
                if response.bytes > self.max_bytes {
                    bail!("response exceeds {} bytes", self.max_bytes)
                }
                if retain {
                    body.extend_from_slice(&chunk);
                }
            }
            Ok(body)
        }
        .await;
        response.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let body = result.unwrap_or_else(|e| {
            response.error = Some(e.to_string());
            Vec::new()
        });
        (response, body)
    }
}

impl Download {
    fn decode(response: Response, bytes: Vec<u8>) -> Self {
        let body = String::from_utf8(bytes)
            .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
        Self { response, body }
    }
}

pub(crate) fn media_type(r: &Response) -> &str {
    r.headers
        .get("content-type")
        .and_then(|s| s.split(';').next())
        .unwrap_or_default()
        .trim()
}

pub(crate) fn is_image(r: &Response) -> bool {
    media_type(r)
        .split_once('/')
        .is_some_and(|(kind, _)| kind.eq_ignore_ascii_case("image"))
}

pub(crate) fn is_asset(r: &Response) -> bool {
    let mime = media_type(r);
    let Some((kind, _)) = mime.split_once('/') else {
        return false;
    };
    ["image", "font", "video", "audio"]
        .iter()
        .any(|s| kind.eq_ignore_ascii_case(s))
        || [
            "text/css",
            "text/javascript",
            "application/javascript",
            "application/pdf",
            "application/wasm",
            "application/font-woff",
        ]
        .iter()
        .any(|s| mime.eq_ignore_ascii_case(s))
}

pub fn is_html(r: &Response) -> bool {
    let mime = media_type(r);
    mime.eq_ignore_ascii_case("text/html") || mime.eq_ignore_ascii_case("application/xhtml+xml")
}

pub(crate) fn is_markdown(r: &Response) -> bool {
    media_type(r).eq_ignore_ascii_case("text/markdown")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    #[tokio::test]
    async fn basic_auth_never_follows_redirects_to_other_origins() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let mut http = Http::new(&root, &Crawl::default(), &Auth::default(), false).unwrap();
        http.auth = Some(("demo".into(), "test".into()));
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0; 4096];
            let n = stream.read(&mut buf).await.unwrap();
            assert!(
                String::from_utf8_lossy(&buf[..n])
                    .to_lowercase()
                    .contains("authorization: basic ")
            );
            stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: https://example.com/\r\nSet-Cookie: sid=test\r\nContent-Length: 0\r\n\r\n").await.unwrap();
        });
        let r = http.fetch(&root, false).await.response;
        server.await.unwrap();
        assert_eq!(r.status, 302);
        assert!(!r.headers.contains_key("set-cookie"));
        assert_eq!(
            http.fetch(&r.location.unwrap(), false)
                .await
                .response
                .error
                .as_deref(),
            Some("out-of-scope URL")
        );
    }
}
