use crate::{
    config::Policy,
    discovery::{Scope, patterns},
    http::{Auth, Crawl, Download, Http, is_html},
    snapshot::Snapshot,
    *,
};
use anyhow::{Result, ensure};
use futures::{StreamExt, stream::FuturesOrdered};
use std::{
    collections::{HashSet, VecDeque},
    path::Path,
    sync::Arc,
};
use tokio::sync::Semaphore;

pub const RULES: &[Rule] = &[
    Rule::new(
        "http.failure",
        "error",
        "Request failed or exceeded a limit",
    ),
    Rule::new(
        "http.incomplete",
        "warn",
        "Successful response body could not be fully inspected",
    ),
    Rule::new("http.error", "error", "HTTP error response"),
    Rule::new("http.redirect", "info", "URL returns a redirect"),
    Rule::new(
        "sitemap.non-html",
        "info",
        "Sitemap contains a non-HTML resource",
    ),
    Rule::new(
        "crawl.limit",
        "warn",
        "The URL budget prevented complete coverage",
    ),
    Rule::new(
        "render.failed",
        "warn",
        "Could not render a JavaScript candidate",
    ),
    Rule::new(
        "render.inconclusive",
        "warn",
        "The page did not reach the requested state before the render deadline",
    ),
    Rule::new(
        "sitemap.production-canonical",
        "info",
        "Sitemap entry points at its configured production equivalent",
    ),
    Rule::new("render.limit", "info", "JavaScript budget exhausted"),
    Rule::new(
        "render.changed",
        "warn",
        "JavaScript changes search-visible content",
    ),
    Rule::new(
        "render.link-added",
        "info",
        "Internal navigation destination appears only in the rendered DOM",
    )
    .optional(),
    Rule::new(
        "render.link-removed",
        "info",
        "Internal navigation destination appears only in the original HTML",
    )
    .optional(),
    Rule::new(
        "render.no-raw-inlinks",
        "info",
        "Rendered navigation reaches a page with no incoming links observed in captured HTML",
    )
    .optional(),
];

pub fn rules() -> Vec<Rule> {
    [
        RULES,
        page::RULES,
        quality::RULES,
        meta::RULES,
        graph::RULES,
        links::RULES,
        local::RULES,
        discovery::RULES,
        freshness::RULES,
        snippet::RULES,
    ]
    .iter()
    .flat_map(|r| r.iter().copied())
    .chain(aeo::rules())
    .chain(checks::CHECKS.iter().map(|c| c.rule))
    .collect()
}

pub struct Audit {
    pub root: Url,
    pub site: Site,
    pub findings: Vec<Finding>,
    pub rendered: usize,
    sources: Vec<(String, Url)>,
    replay: bool,
    markdown: BTreeMap<Url, String>,
    alternates: BTreeMap<Url, BTreeSet<Url>>,
}
struct Analysis {
    response: Response,
    issues: Vec<Finding>,
    links: Vec<Link>,
}

fn markdown_body(url: &Url, file: &Download) -> bool {
    let r = &file.response;
    if r.status != 200 || r.error.is_some() {
        return false;
    }
    if r.markdown_requested {
        aeo::markdown::compatible(r)
    } else {
        aeo::markdown_path(url) || http::is_markdown(r)
    }
}

fn analyze(
    url: &Url,
    file: &Download,
    body: &str,
    policy: &Policy,
    lastmod: Option<&str>,
) -> Analysis {
    let mut response = file.response.clone();
    let mut issues = vec![];
    let mut links = vec![];
    let status = response.status;
    if let Some(e) = &response.error {
        issues.push(Finding::new(
            url,
            if (200..300).contains(&status) {
                "http.incomplete"
            } else {
                "http.failure"
            },
            e,
        ))
    } else if status >= 400
        && !(policy.plugin_enabled(aeo::NAME) && status == 404 && url.path() == "/llms.txt")
    {
        issues.push(Finding::new(url, "http.error", status))
    } else if http::is_redirect(status) {
        issues.push(Finding::new(
            url,
            "http.redirect",
            graph::redirect_evidence(url, status, http::location(&response)),
        ))
    }
    // An export is a leaf. Even an HTML fallback must not expand the crawl.
    if response.markdown_requested {
        return Analysis {
            response,
            issues,
            links,
        };
    }
    let html = ((200..300).contains(&status) && response.error.is_none() && is_html(&response))
        .then(|| scraper::Html::parse_document(body));
    let (metadata, header_noindex) =
        meta::analyze_page(url, &response, html.as_ref(), &policy.options);
    issues.extend(metadata);
    if let Some(html) = html {
        let (mut page, mut findings) =
            page::analyze_with_domains(url, &html, &policy.options, &policy.first_party_domains);
        page.links.extend(css::extract(url, &html));
        page.noindex |= header_noindex;
        issues.append(&mut findings);
        if let Some(date) = lastmod
            && status == 200
            && page.canonical.as_ref() == Some(url)
            && !issues.iter().any(|f| f.rule == "canonical.multiple")
        {
            issues.extend(freshness::analyze(url, &html, date, &policy.options));
        }
        issues.extend(snippet::analyze(url, &page, &policy.options));
        policy.check(url, &html, &mut issues);
        if policy.plugin_enabled(aeo::NAME) {
            issues.extend(aeo::answers::analyze(
                url,
                &html,
                &response,
                &policy.options,
            ));
        }
        issues.extend(quality::analyze(url, &html, &policy.options));
        response.page = Some(page);
    } else if http::media_type(&response).eq_ignore_ascii_case("text/css") {
        links = css::stylesheet(url, body);
    }
    if policy.plugin_enabled(aeo::NAME) && markdown_body(url, file) {
        links.extend(aeo::markdown::links(url, body));
    }
    checks::analyze(url, &response, policy, &mut issues);
    Analysis {
        response,
        issues,
        links,
    }
}

impl Analysis {
    fn rendered(&mut self, url: &Url, other: Self) {
        fn navigation(page: &Page) -> HashSet<&Url> {
            page.links
                .iter()
                .filter(|l| l.kind == "a")
                .map(|l| &l.url)
                .collect()
        }
        fn internal<'a>(source: &Url, links: HashSet<&'a Url>) -> BTreeSet<&'a str> {
            let origin = source.origin();
            links
                .into_iter()
                .filter(|link| http::safe(link) && link.origin() == origin)
                .map(|link| &link[..url::Position::AfterQuery])
                .filter(|target| *target != &source[..url::Position::AfterQuery])
                .collect()
        }
        if let (Some(raw), Some(dom)) = (&self.response.page, &other.response.page) {
            let before = navigation(raw);
            let after = navigation(dom);
            let links_changed = before != after;
            if links_changed && (dom.words > 0 || !after.is_empty()) {
                let before = internal(url, before);
                let after = internal(url, after);
                for (rule, targets) in [
                    ("render.link-added", after.difference(&before)),
                    ("render.link-removed", before.difference(&after)),
                ] {
                    self.issues
                        .extend(targets.map(|target| Finding::new(url, rule, target)));
                }
            }
            let mut changes = vec![];
            for (name, changed) in [
                ("title", raw.title != dom.title),
                ("description", raw.description != dom.description),
                ("h1", raw.h1 != dom.h1),
                ("canonical", raw.canonical != dom.canonical),
                ("noindex", raw.noindex != dom.noindex),
                ("body", raw.content_hash != dom.content_hash),
                ("links", links_changed),
            ] {
                if changed {
                    changes.push(name)
                }
            }
            if !changes.is_empty() {
                self.issues
                    .push(Finding::new(url, "render.changed", changes.join(", ")));
            }
        }
        self.issues.extend(other.issues);
        if let (Some(raw), Some(mut dom)) = (&mut self.response.page, other.response.page) {
            if dom.words > 0 || raw.words == 0 {
                std::mem::swap(raw, &mut dom);
            }
            let known: HashSet<_> = raw.links.iter().map(|l| (&l.url, &l.kind)).collect();
            let additional: Vec<_> = dom
                .links
                .into_iter()
                .filter(|l| !known.contains(&(&l.url, &l.kind)))
                .collect();
            raw.links.extend(additional);
        }
    }
}

impl Audit {
    fn check_raw_inlinks(&mut self, policy: &Policy) {
        use url::Position::AfterQuery;

        let mut added = HashSet::new();
        for finding in &self.findings {
            match finding.rule.as_str() {
                "crawl.limit" => return,
                "render.link-added" => {
                    added.insert((finding.url.as_str(), finding.evidence.as_str()));
                }
                _ => {}
            }
        }
        if added.is_empty() {
            return;
        }
        let targets: HashSet<_> = added.iter().map(|&(_, target)| target).collect();
        let mut candidates = HashSet::new();
        let origin = self.root.origin();
        for (url, response) in &self.site.responses {
            if targets.contains(url.as_str())
                && response.status == 200
                && response.error.is_none()
                && url.origin() == origin
                && !policy.disabled("render.no-raw-inlinks", url)
                && let Some(page) = &response.page
                && !page.noindex
                && page
                    .canonical
                    .as_ref()
                    .is_none_or(|c| &c[..AfterQuery] == url.as_str())
            {
                candidates.insert(url.as_str());
            }
        }
        // Page links merge both captures. Subtract DOM additions per source.
        for (source, response) in &self.site.responses {
            if candidates.is_empty() {
                return;
            }
            let Some(page) = &response.page else { continue };
            let source = &source[..AfterQuery];
            for link in page.links.iter().filter(|link| link.kind == "a") {
                let target = &link.url[..AfterQuery];
                if source != target
                    && candidates.contains(target)
                    && !added.contains(&(source, target))
                {
                    candidates.remove(target);
                }
            }
        }
        for url in candidates {
            self.findings.push(Finding::new(
                url,
                "render.no-raw-inlinks",
                "Rendered link observed, no anchor from another page in captured HTML",
            ));
        }
    }

    fn record(
        &mut self,
        url: Url,
        mut a: Analysis,
        scope: &Scope,
        c: &Crawl,
        policy: &Policy,
    ) -> Vec<Url> {
        let mut targets = vec![];
        if let Some(next) = a.response.location.as_mut() {
            *next = scope.map(next);
            let mut key = next.clone();
            key.set_fragment(None);
            targets.push(key)
        }
        if a.response.page.is_none()
            && self.site.sitemap.contains(&url)
            && a.response.status == 200
            && a.response.error.is_none()
        {
            self.findings.push(Finding::new(
                &url,
                "sitemap.non-html",
                a.response
                    .headers
                    .get("content-type")
                    .cloned()
                    .unwrap_or_default(),
            ));
        }
        if let Some(p) = &mut a.response.page {
            if let Some(target) = p.canonical.as_mut() {
                let mapped = scope.map(target);
                if mapped != *target && mapped == url && self.site.sitemap.contains(&url) {
                    self.findings.push(Finding::new(
                        &url,
                        "sitemap.production-canonical",
                        &*target,
                    ));
                }
                *target = mapped;
            }
            for u in p.hreflang.values_mut() {
                *u = scope.map(u)
            }
        }
        let mut seen = HashSet::new();
        for link in a
            .links
            .iter_mut()
            .chain(a.response.page.iter_mut().flat_map(|p| p.links.iter_mut()))
        {
            if link.kind == "form" || !http::safe(&link.url) {
                continue;
            }
            if link.kind == "markdown-alternate"
                && c.markdown_alternates
                && policy.plugin_enabled(aeo::NAME)
            {
                let mut target = scope.map(&link.url);
                target.set_fragment(None);
                if target != url && target.origin() == self.root.origin() {
                    self.alternates
                        .entry(target)
                        .or_default()
                        .insert(url.clone());
                }
                continue;
            }
            let discover = match link.kind.as_str() {
                "markdown" | "a" | "canonical" | "hreflang" | "next" | "prev" => true,
                "markdown-alternate" => !link.text.is_empty(),
                _ => false,
            };
            if !c.assets && !discover {
                continue;
            }
            link.url = scope.map(&link.url);
            if !seen.insert(link.url.clone()) {
                continue;
            }
            let mut key = link.url.clone();
            key.set_fragment(None);
            if key.origin() == self.root.origin() {
                targets.push(key)
            }
            self.sources.push((url.to_string(), link.url.clone()));
        }
        self.findings.append(&mut a.issues);
        self.site.responses.insert(url, a.response);
        targets
    }

    pub fn replay(path: &Path, c: &Crawl, policy: &Policy) -> Result<Self> {
        let db = Snapshot::open(path)?;
        let (root, sitemap, mut findings) = db.metadata()?;
        let (origin, runtime, robots) = db.capture()?;
        findings.extend(runtime);
        let mut capture = c.clone();
        capture.production_origin = origin;
        let dates = db.discovery(&mut capture)?;
        let mut scope = Scope::new(&root, &capture)?;
        scope.robots = robots;
        scope.lastmod = dates;
        let mut audit = Audit {
            root,
            site: Site {
                sitemap,
                ..Default::default()
            },
            findings,
            rendered: 0,
            sources: vec![],
            replay: true,
            markdown: BTreeMap::new(),
            alternates: BTreeMap::new(),
        };
        db.visit(|url, file, rendered| {
            let lastmod = scope.lastmod.get(&url).map(String::as_str);
            let mut result = analyze(&url, &file, &file.body, policy, lastmod);
            if let Some(dom) = rendered {
                audit.rendered += 1;
                result.rendered(&url, analyze(&url, &file, &dom, policy, None));
            }
            if policy.plugin_enabled(aeo::NAME) && markdown_body(&url, &file) {
                audit.markdown.insert(url.clone(), file.body);
            }
            audit.record(url, result, &scope, c, policy);
        })?;
        audit.finish_capture(&scope, policy)?;
        Ok(audit)
    }

    fn finish_capture(&mut self, scope: &Scope, policy: &Policy) -> Result<()> {
        // Production mapping can merge destinations after the DOM comparison.
        if self.rendered > 0 && scope.production.is_none() {
            self.check_raw_inlinks(policy);
        }
        // Snapshots preserve robots exclusions without fabricating HTTP responses.
        self.site.robots_blocked.extend(
            self.findings
                .iter()
                .filter(|f| f.rule == "robots.blocked")
                .filter_map(|f| Url::parse(&f.url).ok()),
        );
        if policy.plugin_enabled(aeo::NAME) {
            let available = !self.findings.iter().any(|f| f.rule == "robots.unavailable");
            self.findings.extend(aeo::analyze(
                &self.root,
                scope,
                available,
                &self.markdown,
                &self.site,
                &policy.options,
            )?);
        }
        Ok(())
    }

    pub async fn finish(&mut self, policy: &Policy, links: &links::Config) -> Result<()> {
        self.finish_with_citations(policy, links, None).await
    }

    pub async fn finish_with_citations(
        &mut self,
        policy: &Policy,
        links: &links::Config,
        citations: Option<&str>,
    ) -> Result<()> {
        self.finish_with_progress(policy, links, citations, None)
            .await
    }

    pub async fn finish_with_progress(
        &mut self,
        policy: &Policy,
        links: &links::Config,
        citations: Option<&str>,
        progress: Option<&mut Observer<'_>>,
    ) -> Result<()> {
        let complete = discovery::sitemaps_complete(&self.findings);
        let (graph, destinations) =
            graph::analyze_site(&self.root, &self.site, &policy.options, complete);
        self.findings.extend(graph);
        if policy.plugin_enabled(aeo::NAME) {
            if let Some(observations) = citations {
                self.findings.extend(aeo::citations::analyze_resolved(
                    &self.root,
                    &self.site,
                    observations,
                    &policy.options,
                    &destinations,
                )?);
            }
            self.findings.extend(aeo::markdown::check_alternates(
                &self.alternates,
                &self.site,
                &self.markdown,
                links.max_redirects,
            ));
        }
        let sources = std::mem::take(&mut self.sources);
        checks::asset_sources(&mut self.findings, &sources);
        if self.replay {
            let mut offline = links.clone();
            offline.external = false;
            self.findings
                .extend(links::check(sources, &self.site, &offline).await?);
        } else {
            links::check_targets(
                sources,
                &self.site,
                links,
                Some((&self.root, &policy.options)),
                &mut self.findings,
                progress,
            )
            .await?;
        }
        policy.apply(&mut self.findings)
    }
}

struct Document {
    url: Url,
    file: Download,
    result: Analysis,
    rendered: Option<String>,
}

impl Document {
    fn reserve_render(
        &mut self,
        c: &Crawl,
        paths: &globset::GlobSet,
        remaining: &mut usize,
    ) -> bool {
        let Some(page) = &self.result.response.page else {
            return false;
        };
        let candidate = match c.render.as_str() {
            "always" => true,
            "auto" => paths.is_match(self.url.path()) || render::candidate(page, &self.file.body),
            _ => false,
        };
        if !candidate {
            return false;
        }
        if *remaining == 0 {
            self.result
                .issues
                .push(Finding::new(&self.url, "render.limit", c.render_limit));
            return false;
        }
        *remaining -= 1;
        true
    }
}

struct Worker<'a> {
    http: Http,
    scope: &'a Scope,
    config: &'a Crawl,
    policy: &'a Arc<Policy>,
    permits: Semaphore,
}

impl Worker<'_> {
    async fn fetch(&self, url: Url, alternate: bool) -> Result<Document> {
        let file = if alternate {
            self.http.fetch_markdown(&url).await
        } else {
            let markdown = self.policy.plugin_enabled(aeo::NAME) && aeo::markdown_path(&url);
            self.http.fetch(&url, markdown).await
        };
        let policy = Arc::clone(self.policy);
        let lastmod = self.scope.lastmod.get(&url).cloned();
        Ok(tokio::task::spawn_blocking(move || {
            let result = analyze(&url, &file, &file.body, &policy, lastmod.as_deref());
            Document {
                url,
                file,
                result,
                rendered: None,
            }
        })
        .await?)
    }

    async fn resource(
        &self,
        doc: &Document,
        target: Url,
    ) -> Result<(u16, BTreeMap<String, String>, Vec<u8>)> {
        ensure!(
            self.scope.matches(&target) && self.scope.allowed(&target),
            "out-of-scope render resource"
        );
        if target == doc.url {
            let file = &doc.file;
            return Ok((
                file.response.status,
                file.response.headers.clone(),
                file.body.as_bytes().to_vec(),
            ));
        }
        let (r, bytes) = self.http.download(&target, true).await;
        ensure!(r.error.is_none(), "render subresource failed");
        Ok((r.status, r.headers, bytes))
    }

    async fn finish(&self, mut doc: Document, render: bool) -> Result<Document> {
        if !render {
            return Ok(doc);
        }
        let permit = self.permits.acquire().await?;
        let rendered = render::render_when(
            &doc.url,
            self.config.render_timeout_secs,
            self.config.render_ready.as_deref(),
            |target| self.resource(&doc, target),
        )
        .await;
        drop(permit);
        let issue = match rendered {
            Ok(Some(dom)) => {
                let policy = Arc::clone(self.policy);
                return Ok(tokio::task::spawn_blocking(move || {
                    doc.result
                        .rendered(&doc.url, analyze(&doc.url, &doc.file, &dom, &policy, None));
                    doc.rendered = Some(dom);
                    doc
                })
                .await?);
            }
            Ok(None) => Finding::new(
                &doc.url,
                "render.inconclusive",
                "Readiness deadline expired. Kept the original HTML.",
            ),
            Err(e) => Finding::new(&doc.url, "render.failed", e),
        };
        doc.result.issues.push(issue);
        Ok(doc)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Discovery,
    Crawl,
    Analysis,
    Links,
}

/// Provisional counts and the append-only, pre-policy findings so far.
/// Counts refer to distinct link targets during Links and URLs otherwise.
pub type Observer<'a> = dyn FnMut(Phase, usize, usize, &[Finding]) -> Result<()> + Send + 'a;

pub async fn crawl(
    root: Url,
    c: &Crawl,
    auth: &Auth,
    policy: Arc<Policy>,
    snapshot: Option<&Path>,
) -> Result<Audit> {
    crawl_with_progress(root, c, auth, policy, snapshot, None).await
}

pub async fn crawl_with_progress(
    mut root: Url,
    c: &Crawl,
    auth: &Auth,
    policy: Arc<Policy>,
    snapshot: Option<&Path>,
    mut progress: Option<&mut Observer<'_>>,
) -> Result<Audit> {
    root.set_fragment(None);
    let http = Http::new(&root, c, auth, policy.plugin_enabled(aeo::NAME))?;
    let mut scope = Scope::new(&root, c)?;
    let paths = patterns(&c.render_paths)?;
    ensure!(
        matches!(c.render.as_str(), "off" | "auto" | "always")
            && (1..=Semaphore::MAX_PERMITS).contains(&c.render_concurrency),
        "invalid render mode or concurrency"
    );
    let mut findings = vec![];
    if let Some(update) = &mut progress {
        update(Phase::Discovery, 0, 0, &[])?;
    }
    let sitemap = scope.discover(&http, c, &mut findings).await?;
    let db = snapshot
        .map(|p| Snapshot::create(p, &root, &sitemap, &findings))
        .transpose()?;
    let mut todo = VecDeque::from([root.clone()]);
    for seed in &c.seeds {
        todo.push_back(scope.map(&root.join(seed)?));
    }
    let llms = root.join("/llms.txt")?;
    if policy.plugin_enabled(aeo::NAME)
        && c.probe_llms
        && !sitemap.contains(&llms)
        && scope.matches(&llms)
        && scope.allowed(&llms)
    {
        todo.push_back(llms.clone());
    }
    todo.extend(sitemap.iter().cloned());
    let mut audit = Audit {
        root: root.clone(),
        site: Site {
            sitemap,
            ..Default::default()
        },
        findings,
        rendered: 0,
        sources: vec![],
        replay: false,
        markdown: BTreeMap::new(),
        alternates: BTreeMap::new(),
    };
    let mut queued = HashSet::new();
    todo.retain_mut(|u| {
        u.set_fragment(None);
        queued.insert(u.clone())
    });
    let worker = Worker {
        http,
        scope: &scope,
        config: c,
        policy: &policy,
        permits: Semaphore::new(c.render_concurrency),
    };
    // Both budgets follow admission order. A slow response must not lose its slot.
    let mut inflight = FuturesOrdered::new();
    let mut rendering = FuturesOrdered::new();
    let mut remaining = c.render_limit;
    let mut admitted = 0;
    let mut capped = false;
    let mut alternate = false;
    loop {
        while inflight.len() + rendering.len() < c.concurrency
            && let Some(url) = todo.pop_front()
        {
            if !scope.matches(&url) {
                continue;
            }
            if !scope.allowed(&url) {
                audit
                    .findings
                    .push(Finding::new(url, "robots.blocked", "robots.txt"));
                continue;
            }
            if admitted == c.max_urls {
                audit
                    .findings
                    .push(Finding::new(&root, "crawl.limit", c.max_urls));
                capped = true;
                todo.clear();
                break;
            }
            admitted += 1;
            inflight.push_back(worker.fetch(url, alternate));
        }
        if let Some(update) = &mut progress {
            let completed = audit.site.responses.len();
            let pending = (todo.len() + admitted - completed).min(c.max_urls - completed);
            update(Phase::Crawl, completed, pending, &audit.findings)?;
        }
        let Document {
            url,
            file,
            result,
            rendered,
        } = tokio::select! {
            biased;
            Some(done) = rendering.next() => done?,
            Some(raw) = inflight.next() => {
                let mut doc = raw?;
                let render = doc.reserve_render(c, &paths, &mut remaining);
                // Preserve discovery order behind outstanding browser jobs.
                if render || !rendering.is_empty() {
                    rendering.push_back(worker.finish(doc, render));
                    continue;
                }
                doc
            }
            else => {
                // A snapshot holds one representation per URL. Ordinary navigation wins.
                if alternate || capped || audit.alternates.is_empty() {
                    break;
                }
                alternate = true;
                todo.extend(audit.alternates.keys().filter(|u| queued.insert((*u).clone())).cloned());
                continue;
            }
        };
        if url == root && matches!(result.response.status, 401 | 403) {
            anyhow::bail!(
                "access denied at crawl root (HTTP {})",
                result.response.status
            )
        }
        if let Some(db) = &db {
            db.save(&url, &file, rendered.as_deref())?
        }
        audit.rendered += usize::from(rendered.is_some());
        if policy.plugin_enabled(aeo::NAME) && markdown_body(&url, &file) {
            audit.markdown.insert(url.clone(), file.body);
        }
        let urls = audit.record(url, result, &scope, c, &policy);
        if !capped {
            todo.extend(urls.into_iter().filter(|u| queued.insert(u.clone())));
        }
        if progress.is_none() && audit.site.responses.len().is_multiple_of(500) {
            eprintln!("{} URLs checked", audit.site.responses.len());
        }
    }
    ensure!(
        admitted > 0,
        "crawl scope and robots policy admitted no URLs"
    );
    if let Some(db) = db {
        db.save_discovery(&scope.lastmod, c)?;
        db.finish(c.production_origin.as_ref(), &scope.robots, &audit.findings)?
    }
    if let Some(update) = progress {
        update(Phase::Analysis, admitted, 0, &audit.findings)?;
    }
    audit.finish_capture(&scope, &policy)?;
    Ok(audit)
}
