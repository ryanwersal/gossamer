use crate::{
    Finding, Options, Rule, Site,
    engine::{Observer, Phase},
    graph,
    http::{is_redirect, redirect_target, retry_after},
};
use anyhow::{Result, ensure};
use futures::{StreamExt, stream};
use percent_encoding::percent_decode_str;
use reqwest::{
    Client, Method,
    dns::{Addrs, Name, Resolve, Resolving},
    header,
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{OnceCell, Semaphore};
use url::{Host, Url};

const BROKEN: &str = "links.broken";
const EXTERNAL_4XX: &str = "links.external-4xx";
const EXTERNAL_5XX: &str = "links.external-5xx";
const MISSING: &str = "links.missing-fragment";
const BLOCKED: &str = "links.blocked";

pub const RULES: &[Rule] = &[
    Rule::new(
        BROKEN,
        "error",
        "Link destination failed or could not be reached",
    ),
    Rule::new(
        EXTERNAL_4XX,
        "error",
        "External link returned an HTTP 4xx client error during a crawl",
    ),
    Rule::new(
        EXTERNAL_5XX,
        "error",
        "External link returned an HTTP 5xx server error during a crawl",
    ),
    Rule::new(
        MISSING,
        "error",
        "Fragment does not exist in the destination document",
    ),
    Rule::new(
        BLOCKED,
        "warn",
        "Access restrictions prevented link verification",
    ),
];

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProbeMethod {
    #[default]
    Head,
    Get,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HostConfig {
    pub accept: Vec<u16>,
    pub skip: bool,
    pub retries: Option<u8>,
    pub timeout_secs: Option<u32>,
    pub concurrency: Option<usize>,
    pub method: Option<ProbeMethod>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub external: bool,
    /// Exact hosts eligible for unauthenticated probes during a crawl.
    pub first_party_domains: Vec<String>,
    pub fragments: bool,
    pub external_fragments: bool,
    pub allow_private: bool,
    pub user_agent: String,
    pub method: ProbeMethod,
    pub concurrency: usize,
    pub per_host: usize,
    pub timeout_secs: u32,
    pub retries: u8,
    pub backoff_ms: u32,
    pub max_retry_after_secs: u32,
    pub max_redirects: u8,
    pub max_bytes: usize,
    pub hosts: BTreeMap<String, HostConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            external: false,
            first_party_domains: vec![],
            fragments: true,
            external_fragments: false,
            allow_private: false,
            user_agent: concat!("gossamer/", env!("CARGO_PKG_VERSION")).into(),
            method: ProbeMethod::Head,
            concurrency: 32,
            per_host: 4,
            timeout_secs: 15,
            retries: 2,
            backoff_ms: 500,
            max_retry_after_secs: 30,
            max_redirects: 10,
            max_bytes: 2_097_152,
            hosts: BTreeMap::new(),
        }
    }
}

type Issue = (&'static str, String);

fn status_issue(status: u16, external_crawl: bool) -> Issue {
    let rule = match status {
        401 | 403 | 407 | 429 | 451 => BLOCKED,
        400..=499 if external_crawl => EXTERNAL_4XX,
        500..=599 if external_crawl => EXTERNAL_5XX,
        _ => BROKEN,
    };
    (rule, format!("HTTP {status}"))
}

enum Outcome {
    Redirect(u16, Url),
    Success(Option<HashSet<String>>),
    Failed(Issue),
}

fn fragment(url: &Url) -> Option<String> {
    let raw = url.fragment()?.split(":~:").next()?;
    if raw.is_empty() || raw.starts_with('!') {
        return None;
    }
    let id = percent_decode_str(raw).decode_utf8().ok()?;
    (!id.eq_ignore_ascii_case("top")).then(|| id.into_owned())
}

fn missing(url: &Url, contains: impl FnOnce(&str) -> bool) -> Option<Issue> {
    fragment(url)
        .filter(|id| !contains(id))
        .map(|id| (MISSING, format!("missing id {id:?}")))
}

fn host(url: &Url) -> &str {
    url.host_str().unwrap_or_default().trim_end_matches('.')
}

pub(crate) fn first_party(url: &Url, domains: &[String]) -> bool {
    domains
        .iter()
        .any(|domain| host(url).eq_ignore_ascii_case(domain))
}

fn credentials(url: &Url) -> bool {
    !url.username().is_empty() || url.password().is_some()
}

pub async fn check(
    sources: Vec<(String, Url)>,
    site: &Site,
    config: &Config,
) -> Result<Vec<Finding>> {
    check_sorted(sources, site, config, None).await
}

/// Use only recorded responses for the crawl origin, including after redirects.
pub async fn check_crawl(
    sources: Vec<(String, Url)>,
    site: &Site,
    config: &Config,
    root: &Url,
) -> Result<Vec<Finding>> {
    check_sorted(sources, site, config, Some((root, &Options::new()))).await
}

async fn check_sorted(
    sources: Vec<(String, Url)>,
    site: &Site,
    config: &Config,
    crawl: Option<(&Url, &Options)>,
) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    check_targets(sources, site, config, crawl, &mut findings, None).await?;
    findings.sort_unstable();
    Ok(findings)
}

pub(crate) async fn check_targets(
    sources: Vec<(String, Url)>,
    site: &Site,
    config: &Config,
    crawl: Option<(&Url, &Options)>,
    findings: &mut Vec<Finding>,
    mut progress: Option<&mut Observer<'_>>,
) -> Result<()> {
    let probe = config.external || (crawl.is_some() && !config.first_party_domains.is_empty());
    let remote = probe
        .then(|| Remote::new(config, &sources, crawl.map(|(root, _)| root.origin())))
        .transpose()?;
    let mut targets = HashMap::<Url, HashSet<String>>::new();
    for (source, target) in sources {
        targets.entry(target).or_default().insert(source);
    }
    let total = targets.len();
    let mut completed = 0;
    if let Some(update) = &mut progress {
        update(Phase::Links, 0, total, findings)?;
    }
    let mut checks = stream::iter(targets)
        .map(|(target, sources)| {
            let remote = remote.as_ref();
            async move {
                let mut redirect = None;
                let issue = validate(&target, site, config, remote, &mut redirect).await;
                (target, sources, issue, redirect)
            }
        })
        .buffer_unordered(config.concurrency.saturating_mul(4).max(1));

    while let Some((mut target, sources, issue, redirect)) = checks.next().await {
        if let Some((_, options)) = crawl
            && let Some((status, location)) = redirect
            && graph::report_redirect(status, options)
        {
            let evidence = graph::redirect_evidence(&target, status, Some(&location));
            for source in &sources {
                if let Ok(url) = Url::parse(source)
                    && let Some(page) = site.responses.get(&url).and_then(|r| r.page.as_ref())
                    && page
                        .links
                        .iter()
                        .any(|link| link.kind == "a" && link.url == target)
                {
                    findings.push(Finding::new(source, "redirect.internal-link", &evidence));
                }
            }
        }
        if let Some((rule, reason)) = issue {
            if credentials(&target) {
                let _ = target.set_password(None);
                let _ = target.set_username("");
            }
            let evidence = format!("{target} ({reason})");
            findings.extend(
                sources
                    .into_iter()
                    .map(|s| Finding::new(s, rule, &evidence)),
            );
        }
        if let Some(update) = &mut progress {
            completed += 1;
            update(Phase::Links, completed, total - completed, findings)?;
        }
    }
    Ok(())
}

async fn validate(
    target: &Url,
    site: &Site,
    config: &Config,
    remote: Option<&Remote<'_>>,
    first_redirect: &mut Option<(u16, Url)>,
) -> Option<Issue> {
    let mut current = target.clone();
    let mut seen = HashSet::new();
    loop {
        let mut key = current.clone();
        key.set_fragment(None);
        let next = if let Some(response) = site.responses.get(&key) {
            if response.error.is_some() && !(200..300).contains(&response.status) {
                return Some((BROKEN, "crawl request failed".into()));
            }
            if is_redirect(response.status) {
                let Some(location) = crate::http::location(response) else {
                    return Some((BROKEN, "missing redirect location".into()));
                };
                location.clone()
            } else if !(200..300).contains(&response.status) {
                return Some(status_issue(response.status, false));
            } else {
                let page = response.page.as_ref()?;
                return if config.fragments {
                    missing(&current, |id| page.ids.contains(id))
                } else {
                    None
                };
            }
        } else {
            if !matches!(key.scheme(), "http" | "https") {
                return None;
            }
            let remote = remote?;
            let owned = first_party(&key, &config.first_party_domains);
            if !config.external && !owned {
                return None;
            }
            if remote
                .crawl_origin
                .as_ref()
                .is_some_and(|origin| *origin == key.origin())
            {
                return None;
            }
            let settings = config.hosts.get(host(&key)).unwrap_or(&remote.defaults);
            if settings.skip {
                return None;
            }
            if credentials(&key) || (!config.allow_private && unsafe_host(&key)) {
                return Some((BLOCKED, "unsafe destination".into()));
            }
            let probes = remote.probes(&key);
            let needs_ids = config.external_fragments && fragment(&current).is_some();
            match remote.probe(&probes, &key, settings, needs_ids).await {
                Outcome::Success(ids) => {
                    let ids = ids.as_ref()?;
                    return missing(&current, |id| ids.contains(id));
                }
                Outcome::Failed(issue) => return Some(issue.clone()),
                Outcome::Redirect(status, location) => {
                    if owned && seen.is_empty() {
                        *first_redirect = Some((*status, location.clone()));
                    }
                    location.clone()
                }
            }
        };
        if !seen.insert(key) {
            return Some((BROKEN, "redirect loop".into()));
        }
        if seen.len() > usize::from(config.max_redirects) {
            return Some((BROKEN, "redirect limit exceeded".into()));
        }
        if !matches!(next.scheme(), "http" | "https")
            || credentials(&next)
            || (current.scheme() == "https" && next.scheme() == "http")
        {
            return Some((BLOCKED, "unsafe redirect".into()));
        }
        current = redirect_target(&current, next);
    }
}

// Check literals separately because the HTTP connector bypasses DNS for them.
fn unsafe_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(_)) => {
            let name = host(url);
            !name.contains('.') || name.ends_with(".localhost") || name.ends_with(".local")
        }
        Some(Host::Ipv4(ip)) => !public(ip.into()),
        Some(Host::Ipv6(ip)) => !public(ip.into()),
        None => true,
    }
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || matches!(
                    ip.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, ..]
                        | [192, 88, 99, ..]
                        | [198, 18..=19, ..]
                        | [168, 63, 129, 16]
                ))
        }
        IpAddr::V6(ip) => {
            matches!(ip.segments(), [0x2000..=0x3fff, ..])
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]
                )
        }
    }
}

struct PublicDns;
impl Resolve for PublicDns {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if addresses.iter().any(|addr| !public(addr.ip())) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "non-public address",
                )
                .into());
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

#[derive(Default)]
struct Probes {
    head: OnceCell<Attempt>,
    get: OnceCell<Attempt>,
}

struct Remote<'a> {
    config: &'a Config,
    crawl_origin: Option<url::Origin>,
    defaults: HostConfig,
    fragment_targets: HashSet<Url>,
    client: Client,
    global: Semaphore,
    limits: Mutex<HashMap<String, Arc<Semaphore>>>,
    cache: Mutex<HashMap<Url, Arc<Probes>>>,
}

impl<'a> Remote<'a> {
    fn new(
        config: &'a Config,
        sources: &[(String, Url)],
        crawl_origin: Option<url::Origin>,
    ) -> Result<Self> {
        let valid = |n| (1..=Semaphore::MAX_PERMITS).contains(&n);
        ensure!(
            valid(config.concurrency)
                && valid(config.per_host)
                && config.timeout_secs > 0
                && config.max_bytes > 0,
            "invalid links limit or timeout"
        );
        for (name, settings) in &config.hosts {
            ensure!(
                settings.concurrency.is_none_or(valid)
                    && settings.timeout_secs != Some(0)
                    && settings.accept.iter().all(|s| (100..600).contains(s)),
                "invalid links settings for {name}"
            );
        }
        let mut client = Client::builder()
            .user_agent(&config.user_agent)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .pool_max_idle_per_host(config.per_host);
        if !config.allow_private {
            client = client.dns_resolver(Arc::new(PublicDns));
        }
        let mut fragment_targets = HashSet::new();
        if config.external_fragments {
            for (_, target) in sources {
                if fragment(target).is_some() {
                    let mut key = target.clone();
                    key.set_fragment(None);
                    fragment_targets.insert(key);
                }
            }
        }
        Ok(Self {
            crawl_origin,
            fragment_targets,
            config,
            defaults: HostConfig::default(),
            client: client.build()?,
            global: Semaphore::new(config.concurrency),
            limits: Mutex::default(),
            cache: Mutex::default(),
        })
    }

    fn probes(&self, key: &Url) -> Arc<Probes> {
        self.cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(key.clone())
            .or_default()
            .clone()
    }

    async fn probe<'p>(
        &self,
        probes: &'p Probes,
        url: &Url,
        settings: &HostConfig,
        needs_ids: bool,
    ) -> &'p Outcome {
        let cfg = self.config;
        let mut head = !needs_ids
            && !self.fragment_targets.contains(url)
            && matches!(
                settings.method.as_ref().unwrap_or(&cfg.method),
                ProbeMethod::Head
            );
        let mut remaining = settings.retries.unwrap_or(cfg.retries);
        let mut cell = if head { &probes.head } else { &probes.get };
        let mut backoff_step = 0;
        let mut delay = None;
        loop {
            let result = cell
                .get_or_init(|| async {
                    if let Some(wait) = delay {
                        tokio::time::sleep(wait).await;
                    }
                    self.request(url, settings, head)
                        .await
                        .unwrap_or_else(Attempt::transport_error)
                })
                .await;
            match result {
                Attempt::Done(outcome) => return outcome,
                Attempt::Fallback => {
                    head = false;
                    cell = &probes.get;
                    delay = None;
                    // A shared GET must use the same backoff as a fragment probe.
                    if cfg.external_fragments {
                        backoff_step = 0;
                    }
                }
                Attempt::Retry(failure, after, next) => {
                    let cap = Duration::from_secs(cfg.max_retry_after_secs.into());
                    if remaining == 0 || after.is_some_and(|wait| wait > cap) {
                        return failure;
                    }
                    let backoff =
                        Duration::from_millis(u64::from(cfg.backoff_ms) << backoff_step.min(31));
                    delay = Some(backoff.min(cap).max(after.unwrap_or_default()));
                    remaining -= 1;
                    backoff_step += 1;
                    cell = next;
                }
            }
        }
    }

    async fn request(
        &self,
        url: &Url,
        settings: &HostConfig,
        head: bool,
    ) -> reqwest::Result<Attempt> {
        let limit = self
            .limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(host(url).to_owned())
            .or_insert_with(|| {
                Arc::new(Semaphore::new(
                    settings.concurrency.unwrap_or(self.config.per_host),
                ))
            })
            .clone();
        let _local = limit
            .acquire()
            .await
            .expect("host semaphore is never closed");
        let _global = self
            .global
            .acquire()
            .await
            .expect("global semaphore is never closed");
        let method = if head { Method::HEAD } else { Method::GET };
        let mut response = self
            .client
            .request(method, url.clone())
            .timeout(Duration::from_secs(
                settings
                    .timeout_secs
                    .unwrap_or(self.config.timeout_secs)
                    .into(),
            ))
            .send()
            .await?;
        let status = response.status().as_u16();
        let headers = response.headers();
        let outcome = if (200..300).contains(&status) {
            let html = headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.split(';').next())
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/html"));
            let ids = if !head && status != 206 && html && self.config.external_fragments {
                read_ids(&mut response, self.config.max_bytes).await?
            } else {
                None
            };
            Outcome::Success(ids)
        } else if settings.accept.contains(&status) {
            Outcome::Success(None)
        } else if is_redirect(status) {
            match headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .filter(|s| !s.trim().is_empty())
                .and_then(|s| url.join(s).ok())
            {
                Some(next) => Outcome::Redirect(status, next),
                None => Outcome::Failed((BROKEN, "invalid redirect location".into())),
            }
        } else if head && matches!(status, 400 | 403 | 404 | 405 | 501) {
            return Ok(Attempt::Fallback);
        } else {
            let external =
                self.crawl_origin.is_some() && !first_party(url, &self.config.first_party_domains);
            let issue = status_issue(status, external);
            if matches!(status, 408 | 425 | 429 | 500 | 502..=504) {
                let after = headers
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(retry_after);
                return Ok(Attempt::retry(issue, after));
            }
            Outcome::Failed(issue)
        };
        Ok(Attempt::Done(outcome))
    }
}

enum Attempt {
    Done(Outcome),
    Fallback,
    // A HEAD fallback may have fewer retries left than a fragment GET.
    // Share each GET attempt while keeping the two retry budgets independent.
    Retry(Outcome, Option<Duration>, Box<OnceCell<Attempt>>),
}

impl Attempt {
    fn retry(issue: Issue, after: Option<Duration>) -> Self {
        Self::Retry(Outcome::Failed(issue), after, Box::default())
    }

    fn transport_error(error: reqwest::Error) -> Self {
        let mut cause = std::error::Error::source(&error);
        while let Some(e) = cause {
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
            {
                return Self::Done(Outcome::Failed((BLOCKED, "address denied".into())));
            }
            cause = e.source();
        }
        let reason = if error.is_timeout() {
            "request timed out"
        } else {
            "request failed"
        };
        Self::retry((BROKEN, reason.into()), None)
    }
}

async fn read_ids(
    response: &mut reqwest::Response,
    max: usize,
) -> reqwest::Result<Option<HashSet<String>>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > max - body.len() {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(tokio::task::spawn_blocking(move || parse_ids(&body))
        .await
        .ok()
        .flatten())
}

fn parse_ids(body: &[u8]) -> Option<HashSet<String>> {
    let html = std::str::from_utf8(body).ok()?;
    let document = scraper::Html::parse_document(html);
    let mut ids = HashSet::new();
    for element in document
        .tree
        .nodes()
        .filter_map(|node| node.value().as_element())
    {
        if let Some(id) = element.attr("id") {
            ids.insert(id.to_owned());
        }
        if element.name() == "a"
            && let Some(name) = element.attr("name")
        {
            ids.insert(name.to_owned());
        }
    }
    Some(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Page, Response};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    fn url(value: &str) -> Url {
        Url::parse(value).unwrap()
    }

    #[tokio::test]
    async fn uses_crawl_and_reports_each_source_once() {
        let mut site = Site::default();
        let root = url("https://example.org/");
        site.responses.insert(
            root.clone(),
            Response {
                status: 200,
                page: Some(Page {
                    ids: ["café".into()].into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        site.responses.insert(
            root.join("redirect").unwrap(),
            Response {
                status: 302,
                location: Some(root.clone()),
                ..Default::default()
            },
        );
        site.responses.insert(
            root.join("gone").unwrap(),
            Response {
                status: 410,
                ..Default::default()
            },
        );
        let sources = [
            ("a", "redirect#caf%C3%A9"),
            ("b", "#missing"),
            ("a", "gone"),
            ("b", "gone"),
            ("a", "gone"),
            ("a", "mailto:a@example.org"),
            ("b", "other"),
            ("a", "#:~:text=test"),
        ]
        .into_iter()
        .map(|(s, t)| (s.into(), root.join(t).unwrap()))
        .collect();
        let result = check(sources, &site, &Config::default()).await.unwrap();
        let rules: Vec<_> = result
            .iter()
            .map(|f| (f.url.as_str(), f.rule.as_str()))
            .collect();
        assert_eq!(rules, [("a", BROKEN), ("b", BROKEN), ("b", MISSING)]);
    }

    #[tokio::test]
    async fn refuses_unsafe_targets_and_redacts_userinfo() {
        let config = Config {
            external: true,
            ..Default::default()
        };
        let targets = [
            "http://127.1/",
            "http://[::ffff:7f00:1]/",
            "http://169.254.169.254/",
            "http://[fc00::1]/",
            "http://user:secret@example.org/",
            "https://localhost./",
        ];
        let result = check(
            targets.map(|s| ("source".into(), url(s))).into(),
            &Site::default(),
            &config,
        )
        .await
        .unwrap();
        assert_eq!(result.len(), targets.len());
        assert!(
            result
                .iter()
                .all(|f| f.rule == BLOCKED && !f.evidence.contains("secret"))
        );
        assert!(public("8.8.8.8".parse().unwrap()));
        assert!(public("2606:4700:4700::1111".parse().unwrap()));
    }

    async fn receive(listener: &TcpListener) -> (tokio::net::TcpStream, String) {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = String::new();
        let mut reader = BufReader::new(&mut socket);
        while !request.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
        }
        (socket, request)
    }

    async fn serve(paths: &[&str], replies: &[(&str, &str)], config: &str) -> Vec<Finding> {
        serve_with_root(paths, replies, config, None).await
    }

    async fn serve_with_root(
        paths: &[&str],
        replies: &[(&str, &str)],
        config: &str,
        root: Option<&Url>,
    ) -> Vec<Finding> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = url(&format!("http://{}/", listener.local_addr().unwrap()));
        let settings: Config = toml::from_str(&format!(
            r#"
            external = true
            allow_private = true
            user_agent = "link-test"
            backoff_ms = 1
            {config}
        "#
        ))
        .unwrap();
        let pairs = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (i.to_string(), base.join(p).unwrap()))
            .collect();
        let server = async {
            for (expected, reply) in replies {
                let (mut socket, request) = receive(&listener).await;
                assert!(request.starts_with(expected), "{request}");
                assert!(request.to_lowercase().contains("user-agent: link-test"));
                assert!(!request.to_lowercase().contains("authorization:"));
                socket
                    .write_all(format!("HTTP/1.1 {reply}").as_bytes())
                    .await
                    .unwrap();
            }
        };
        let site = Site::default();
        let probe = async {
            match root {
                Some(root) => check_crawl(pairs, &site, &settings, root).await,
                None => check(pairs, &site, &settings).await,
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(probe, server)
        })
        .await
        .unwrap();
        result.unwrap()
    }

    #[tokio::test]
    async fn crawl_reports_only_the_final_external_status_after_redirect_and_retry() {
        let root = url("http://localhost/");
        let replies = [
            ("HEAD /start ", "302 Found\r\nLocation: /end\r\n\r\n"),
            ("HEAD /end ", "503 Busy\r\nRetry-After: 0\r\n\r\n"),
            ("HEAD /end ", "501 Not Implemented\r\n\r\n"),
            ("GET /end ", "404 Missing\r\n\r\n"),
        ];
        let findings =
            serve_with_root(&["/start", "/start"], &replies, "retries = 1", Some(&root)).await;
        assert_eq!(findings.len(), 2);
        for (i, finding) in findings.iter().enumerate() {
            assert_eq!(finding.url, i.to_string());
            assert_eq!(finding.rule, "links.external-4xx");
            assert!(finding.evidence.ends_with("/start (HTTP 404)"));
        }

        let busy = ("HEAD / ", "503 Busy\r\nRetry-After: 0\r\n\r\n");
        let findings = serve_with_root(&["/"], &[busy, busy], "retries = 1", Some(&root)).await;
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "links.external-5xx");

        let standalone = serve(&["/"], &[busy], "retries = 0").await;
        assert_eq!(standalone[0].rule, BROKEN);

        let invalid = ("HEAD / ", "invalid status\r\n\r\n");
        let failure = serve_with_root(&["/"], &[invalid], "retries = 0", Some(&root)).await;
        assert_eq!(failure[0].rule, BROKEN);
    }

    #[tokio::test]
    async fn crawl_preserves_blocks_and_host_exceptions() {
        let root = url("http://localhost/");
        for status in [401, 403, 407, 429, 451] {
            let reply = format!("{status} Blocked\r\n\r\n");
            let findings = serve_with_root(
                &["/"],
                &[("GET / ", &reply)],
                "method = \"get\"\nretries = 0",
                Some(&root),
            )
            .await;
            assert_eq!(findings.len(), 1);
            assert_eq!(findings[0].rule, BLOCKED);
        }

        let accept = r#"[hosts."127.0.0.1"]
            accept = [503]"#;
        let findings = serve_with_root(
            &["/"],
            &[("HEAD / ", "503 Busy\r\n\r\n")],
            accept,
            Some(&root),
        )
        .await;
        assert!(findings.is_empty());
        let skip = r#"[hosts."127.0.0.1"]
            skip = true"#;
        assert!(
            serve_with_root(&["/"], &[], skip, Some(&root))
                .await
                .is_empty()
        );
    }

    #[tokio::test]
    async fn crawl_uses_recorded_responses_and_skips_uncrawled_internal_hops() {
        let root = url("https://localhost/start");
        let omitted = root.join("/omitted").unwrap();
        let gone = root.join("/gone").unwrap();
        let mut site = Site::default();
        site.responses.insert(
            root.clone(),
            Response {
                status: 302,
                location: Some(omitted.clone()),
                ..Default::default()
            },
        );
        site.responses.insert(
            gone.clone(),
            Response {
                status: 404,
                ..Default::default()
            },
        );
        let config = Config {
            external: true,
            ..Default::default()
        };
        let pairs = vec![
            ("direct".into(), omitted.clone()),
            ("redirect".into(), root.clone()),
            ("recorded".into(), gone),
        ];
        let findings = check_crawl(pairs, &site, &config, &root).await.unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].url, "recorded");
        assert_eq!(findings[0].rule, BROKEN);

        let standalone = check(vec![("direct".into(), omitted)], &site, &config)
            .await
            .unwrap();
        assert_eq!(standalone[0].rule, BLOCKED);
    }

    #[tokio::test]
    async fn crawl_probes_another_port_but_never_follows_it_back_to_an_omitted_path() {
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let external = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = url(&format!("http://{}/", origin.local_addr().unwrap()));
        let target = url(&format!("http://{}/", external.local_addr().unwrap()));
        let config = Config {
            external: true,
            allow_private: true,
            ..Default::default()
        };
        let site = Site::default();
        let server = async {
            let (mut socket, _) = receive(&external).await;
            let reply = format!("HTTP/1.1 302 Found\r\nLocation: {root}omitted#section\r\n\r\n");
            socket.write_all(reply.as_bytes()).await.unwrap();
        };
        let check = check_crawl(vec![("source".into(), target)], &site, &config, &root);
        tokio::select! {
            _ = origin.accept() => panic!("unexpected request to crawl origin"),
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("probe timed out"),
            (result, ()) = async { tokio::join!(check, server) } => assert!(result.unwrap().is_empty()),
        }
    }

    #[tokio::test]
    async fn shares_retries_and_fallback_across_sources_and_fragments() {
        let result = serve(
            &["/a", "/a#id", "/a"],
            &[
                ("HEAD /a ", "405 Method Not Allowed\r\n\r\n"),
                ("GET /a ", "503 Busy\r\nRetry-After: 0\r\n\r\n"),
                ("GET /a ", "403 Forbidden\r\n\r\n"),
            ],
            "",
        )
        .await;
        assert_eq!(result.len(), 3);
        assert!(result.iter().all(|f| f.rule == BLOCKED));
    }

    async fn shared_destination(head: &[&str], get: &[&str], expected: [Option<&str>; 2]) {
        for order in [[0, 1], [1, 0]] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let direct = url(&format!("http://{}/b", listener.local_addr().unwrap()));
            let redirect = direct.join("/a").unwrap();
            let mut site = Site::default();
            site.responses.insert(
                redirect.clone(),
                Response {
                    status: 302,
                    location: Some(direct.clone()),
                    ..Default::default()
                },
            );
            let sources = vec![
                ("direct".into(), direct),
                ("redirect".into(), redirect.join("#id").unwrap()),
            ];
            let config = Config {
                external: true,
                external_fragments: true,
                allow_private: true,
                retries: 1,
                backoff_ms: 0,
                ..Default::default()
            };
            let remote = Remote::new(&config, &sources, None).unwrap();
            let checks = async {
                for i in order {
                    let issue =
                        validate(&sources[i].1, &site, &config, Some(&remote), &mut None).await;
                    assert_eq!(
                        issue.as_ref().map(|(_, reason)| reason.as_str()),
                        expected[i],
                        "target {i}, order {order:?}"
                    );
                }
            };
            let mut heads = head.iter();
            let mut gets = get.iter();
            let server = async {
                loop {
                    let (mut socket, request) = receive(&listener).await;
                    let status = match request.split_whitespace().next().unwrap() {
                        "HEAD" => heads.next().expect("extra HEAD"),
                        "GET" => gets.next().expect("extra GET"),
                        _ => panic!("{request}"),
                    };
                    let reply = format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
                    socket.write_all(reply.as_bytes()).await.unwrap();
                }
            };
            tokio::select! {
                _ = checks => (),
                _ = server => unreachable!(),
                _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("probe timed out"),
            }
            assert_eq!((heads.len(), gets.len()), (0, 0));
        }
    }

    #[tokio::test]
    async fn direct_head_and_redirected_fragment_get_are_order_independent() {
        shared_destination(&["200 OK"], &["404 Missing"], [None, Some("HTTP 404")]).await;
        shared_destination(&["410 Gone"], &["200 OK"], [Some("HTTP 410"), None]).await;
    }

    #[tokio::test]
    async fn fallback_shares_get_attempts_without_resetting_the_retry_budget() {
        shared_destination(
            &["503 Busy", "405 Use GET"],
            &["503 Busy", "200 OK"],
            [Some("HTTP 503"), None],
        )
        .await;
    }

    #[tokio::test]
    async fn follows_relative_redirect_and_inherits_fragment() {
        let html = concat!(
            "200 OK\r\nContent-Type: text/html; charset=utf-8\r\n",
            "Connection: close\r\n\r\n<p id=yes>"
        );
        let result = serve(
            &["/a#yes", "/a#no"],
            &[
                ("GET /a ", "301 Moved\r\nLocation: /b\r\n\r\n"),
                ("GET /b ", html),
            ],
            "external_fragments = true",
        )
        .await;
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].rule, MISSING);
        assert_eq!(result[0].url, "1");

        let direct = serve(
            &["/b", "/b#yes"],
            &[("GET /b ", html)],
            "external_fragments = true",
        )
        .await;
        assert!(direct.is_empty());
    }

    #[tokio::test]
    async fn applies_host_policy_and_guards_redirects() {
        let settings = r#"[hosts."127.0.0.1"]
            method = "get"
            accept = [403]"#;
        assert!(
            serve(&["/"], &[("GET / ", "403 Forbidden\r\n\r\n")], settings)
                .await
                .is_empty()
        );
        assert!(
            serve(
                &["/"],
                &[],
                r#"[hosts."127.0.0.1"]
            skip = true"#
            )
            .await
            .is_empty()
        );
        for (location, rule) in [
            ("file:///tmp/x", BLOCKED),
            ("http://user@example.org/", BLOCKED),
            ("", BROKEN),
            ("/", BROKEN),
        ] {
            let reply = format!("302 Moved\r\nLocation: {location}\r\n\r\n");
            let result = serve(&["/"], &[("HEAD / ", &reply)], "").await;
            assert_eq!(result[0].rule, rule);
        }
    }

    #[tokio::test]
    async fn checks_crawl_before_applying_network_policy() {
        let config: Config = toml::from_str(
            r#"
            external = true
            [hosts.localhost]
            skip = true
        "#,
        )
        .unwrap();
        let mut site = Site::default();
        let blocked = url("http://localhost/blocked");
        site.responses.insert(
            blocked.clone(),
            Response {
                status: 403,
                ..Default::default()
            },
        );
        let pairs = vec![
            ("a".into(), blocked),
            ("b".into(), url("http://localhost/skipped")),
        ];
        let findings = check(pairs, &site, &config).await.unwrap();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, BLOCKED);
        assert_eq!(findings[0].url, "a");
    }

    #[tokio::test]
    async fn avoids_unnecessary_downloads_and_incomplete_fragment_checks() {
        let config = "external_fragments = true\nmax_bytes = 5";
        let head = [("HEAD / ", "200 OK\r\nContent-Type: text/html\r\n\r\n")];
        assert!(serve(&["/"], &head, config).await.is_empty());
        for (status, body) in [("206 Partial Content", "<p>"), ("200 OK", "<p>...</p>")] {
            let reply =
                format!("{status}\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{body}");
            assert!(
                serve(&["/#test"], &[("GET / ", &reply)], config)
                    .await
                    .is_empty()
            );
        }
    }

    #[tokio::test]
    async fn does_not_retry_early_when_rate_limit_exceeds_budget() {
        let reply = "429 Too Many Requests\r\nRetry-After: 60\r\n\r\n";
        let findings = serve(&["/"], &[("HEAD / ", reply)], "max_retry_after_secs = 1").await;
        assert_eq!(findings[0].rule, BLOCKED);
    }

    #[test]
    fn documented_config_parses() {
        let example = include_str!("../docs/links.md")
            .split("```toml")
            .nth(1)
            .unwrap()
            .split("```")
            .next()
            .unwrap();
        let parsed: BTreeMap<String, Config> = toml::from_str(example).unwrap();
        let config = &parsed["links"];
        assert!(!config.external);
        assert!(config.hosts["skip.example.org"].skip);
    }

    #[test]
    fn parses_retry_delays_and_rejects_unknown_settings() {
        assert_eq!(retry_after("120"), Some(Duration::from_secs(120)));
        assert_eq!(
            retry_after("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(Duration::ZERO)
        );
        assert!(toml::from_str::<Config>("unknown = 1").is_err());
        assert!(toml::from_str::<Config>("[hosts.test]\nunknown = 1").is_err());
    }
}
