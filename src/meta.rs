use crate::{Finding, Options, Response, Rule, Setting};
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};
use url::Url;

pub const RULES: &[Rule] = &[
    Rule::new(
        "url.invalid-escape",
        "warn",
        "Path or query contains a malformed percent escape",
    ),
    Rule::new("url.long", "info", "URL exceeds the length threshold")
        .settings(&[Setting::Integer("max")]),
    Rule::new("url.uppercase", "info", "Path contains uppercase letters"),
    Rule::new("url.underscore", "info", "Path uses underscores"),
    Rule::new("url.space", "warn", "Path contains encoded whitespace"),
    Rule::new(
        "url.non-ascii",
        "info",
        "Decoded path contains non-ASCII characters",
    ),
    Rule::new(
        "url.double-slash",
        "warn",
        "Path has an empty interior segment",
    ),
    Rule::new("url.repeated-path", "warn", "A path segment repeats"),
    Rule::new("url.deep", "info", "Path exceeds the segment threshold")
        .settings(&[Setting::Integer("max")]),
    Rule::new(
        "url.parameters",
        "info",
        "URL has multiple query parameters",
    )
    .settings(&[Setting::Integer("max")]),
    Rule::new(
        "url.tracking",
        "info",
        "URL includes campaign tracking parameters",
    ),
    Rule::new(
        "url.session-id",
        "warn",
        "URL contains a session identifier",
    ),
    Rule::new("url.credentials", "error", "URL embeds credentials"),
    Rule::new(
        "security.form-on-http",
        "error",
        "Unencrypted page contains a form",
    ),
    Rule::new("security.http", "warn", "URL uses unencrypted HTTP"),
    Rule::new(
        "security.unsafe-cross-origin-links",
        "warn",
        "Cross-origin blank target lacks explicit noopener or noreferrer",
    ),
    Rule::new(
        "security.hsts",
        "warn",
        "HTTPS response lacks an active HSTS policy",
    ),
    Rule::new(
        "security.csp",
        "info",
        "HTML lacks a Content Security Policy",
    ),
    Rule::new(
        "security.frame-protection",
        "warn",
        "HTML lacks an effective framing restriction header",
    ),
    Rule::new(
        "security.nosniff",
        "info",
        "Response lacks a nosniff directive",
    ),
    Rule::new(
        "security.referrer-policy",
        "info",
        "HTML has no explicit referrer policy",
    ),
    Rule::new(
        "security.unsafe-referrer",
        "warn",
        "Referrer policy allows full URLs across origins",
    ),
    Rule::new(
        "security.insecure-form",
        "error",
        "Form submits to an HTTP endpoint",
    ),
    Rule::new(
        "security.mixed-content",
        "warn",
        "HTTPS page references an HTTP subresource",
    ),
    Rule::new(
        "http.missing-content-type",
        "warn",
        "Response lacks a media type",
    ),
    Rule::new(
        "http.missing-cache-policy",
        "info",
        "Response has no explicit freshness or cache policy",
    ),
    Rule::new(
        "http.meta-refresh",
        "warn",
        "Document requests a timed refresh",
    ),
    Rule::new(
        "robots.indexifembedded",
        "info",
        "Crawler may index embedded content despite noindex",
    ),
    Rule::new(
        "robots.orphan-indexifembedded",
        "warn",
        "indexifembedded lacks a matching noindex directive",
    ),
    Rule::new(
        "robots.noindex",
        "info",
        "Crawler directive prevents indexing",
    ),
    Rule::new(
        "robots.nofollow",
        "info",
        "Crawler directive disables link following",
    ),
    Rule::new(
        "robots.noarchive",
        "info",
        "Document requests no cached copy",
    ),
    Rule::new(
        "robots.nosnippet",
        "info",
        "Crawler directive suppresses snippets",
    ),
    Rule::new(
        "robots.noimageindex",
        "info",
        "Crawler directive restricts image indexing",
    ),
    Rule::new(
        "robots.unavailable-after",
        "info",
        "Indexing has an expiration directive",
    ),
    Rule::new(
        "robots.preview-limit",
        "info",
        "Crawler directive sets a preview limit",
    ),
    Rule::new(
        "robots.conflict",
        "warn",
        "Crawler receives contradictory directives",
    ),
    Rule::new(
        "robots.multiple",
        "info",
        "Multiple robots meta elements target the same crawler",
    ),
    Rule::new(
        "robots.outside-head",
        "warn",
        "Robots meta element appears outside the head",
    ),
    Rule::new(
        "robots.invalid",
        "warn",
        "Robots directive is empty or has an invalid argument",
    ),
    Rule::new(
        "canonical.missing",
        "warn",
        "HTML lacks a canonical declaration",
    ),
    Rule::new(
        "canonical.multiple",
        "warn",
        "Multiple canonical declarations",
    ),
    Rule::new(
        "canonical.conflict",
        "error",
        "Canonical declarations point to different targets",
    ),
    Rule::new(
        "canonical.invalid",
        "error",
        "Canonical target is empty or invalid",
    ),
    Rule::new(
        "canonical.outside-head",
        "error",
        "Canonical link appears outside the head",
    ),
    Rule::new(
        "canonical.attributes",
        "warn",
        "Canonical link includes alternate representation attributes",
    ),
    Rule::new(
        "canonical.relative",
        "info",
        "Canonical target uses a relative reference",
    ),
    Rule::new(
        "canonical.fragment",
        "warn",
        "Canonical target contains a fragment",
    ),
    Rule::new(
        "canonical.cross-domain",
        "info",
        "Canonical target uses a different host",
    ),
    Rule::new(
        "canonical.downgrade",
        "warn",
        "HTTPS page declares an HTTP canonical",
    ),
    Rule::new(
        "canonical.non-self",
        "info",
        "Canonical target differs from the page URL",
    ),
    Rule::new(
        "canonical.source-noindex",
        "warn",
        "Non-self canonical accompanies a general noindex directive",
    ),
    Rule::new(
        "hreflang.invalid-code",
        "warn",
        "Language tag has invalid language, script or region syntax",
    ),
    Rule::new(
        "hreflang.invalid-url",
        "error",
        "Alternate target is missing or invalid",
    ),
    Rule::new(
        "hreflang.relative",
        "warn",
        "Alternate lacks an absolute URL",
    ),
    Rule::new(
        "hreflang.fragment",
        "warn",
        "Alternate URL contains a fragment",
    ),
    Rule::new("hreflang.duplicate", "warn", "Language tag is repeated"),
    Rule::new(
        "hreflang.conflict",
        "error",
        "Language tag points to different URLs",
    ),
    Rule::new(
        "hreflang.missing-self-tag",
        "warn",
        "Alternate set lacks a self-reference",
    ),
    Rule::new(
        "hreflang.missing-default",
        "info",
        "Alternate set lacks x-default",
    ),
    Rule::new(
        "hreflang.outside-head",
        "error",
        "Language alternate appears outside the head",
    ),
    Rule::new(
        "hreflang.missing-rel",
        "warn",
        "Language link lacks alternate relation",
    ),
    Rule::new(
        "hreflang.source-noindex",
        "warn",
        "Language alternates accompany a general noindex directive",
    ),
    Rule::new(
        "structured-data.invalid-graph",
        "warn",
        "JSON-LD graph lacks a nonempty object or object array",
    ),
    Rule::new(
        "structured-data.article",
        "info",
        "Article markup omits a recommended property",
    ),
    Rule::new(
        "structured-data.missing",
        "info",
        "No JSON-LD, microdata or RDFa items detected",
    ),
    Rule::new(
        "structured-data.invalid-json",
        "error",
        "JSON-LD cannot be parsed",
    ),
    Rule::new(
        "structured-data.invalid-root",
        "warn",
        "JSON-LD lacks a top-level object or nonempty object array",
    ),
    Rule::new(
        "structured-data.missing-context",
        "warn",
        "JSON-LD lacks an explicit context",
    ),
    Rule::new(
        "structured-data.missing-type",
        "warn",
        "Structured item lacks a usable type",
    ),
    Rule::new(
        "structured-data.missing-field",
        "warn",
        "Schema item lacks a key rich result property",
    ),
    Rule::new(
        "structured-data.breadcrumb",
        "warn",
        "Breadcrumb list lacks usable ordered items",
    ),
    Rule::new(
        "structured-data.microdata",
        "warn",
        "Microdata item type lacks itemscope",
    ),
    Rule::new("social.missing-og", "info", "Open Graph metadata is absent"),
    Rule::new(
        "social.incomplete-og",
        "warn",
        "Open Graph metadata lacks a core property",
    ),
    Rule::new(
        "social.duplicate",
        "warn",
        "Single-value social property is repeated",
    ),
    Rule::new(
        "social.invalid-url",
        "warn",
        "Social URL is not absolute HTTP or HTTPS",
    ),
    Rule::new(
        "social.canonical-mismatch",
        "warn",
        "Open Graph URL differs from the canonical",
    ),
    Rule::new("social.missing-card", "info", "Twitter card type is absent"),
    Rule::new(
        "social.invalid-card",
        "warn",
        "Twitter card type is unrecognized",
    ),
    Rule::new(
        "social.incomplete-card",
        "warn",
        "Card lacks required metadata or fallback",
    ),
    Rule::new(
        "social.outside-head",
        "warn",
        "Social metadata appears outside the head",
    ),
];

static METADATA: LazyLock<Selector> = LazyLock::new(|| {
    Selector::parse(
        "meta, link, script, a[href][target], area[href][target], iframe[src], audio[src], video[src], source[src],
         embed[src], object[data], form, [itemtype], [itemscope], [typeof]",
    )
    .expect("valid metadata selector")
});

struct Audit<'a> {
    url: &'a Url,
    findings: Vec<Finding>,
}

impl Audit<'_> {
    fn report(&mut self, rule: &str, evidence: impl ToString) {
        self.findings.push(Finding::new(self.url, rule, evidence));
    }

    fn check_url(&mut self, options: &Options) {
        let url = self.url;
        let path = percent_encoding::percent_decode_str(url.path()).decode_utf8_lossy();
        if [url.path(), url.query().unwrap_or("")].iter().any(|part| {
            part.match_indices('%').any(|(i, _)| {
                !part
                    .as_bytes()
                    .get(i + 1..i + 3)
                    .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
            })
        }) {
            self.report("url.invalid-escape", "Expected two hex digits after %");
        }
        let parts: Vec<_> = url.path().split('/').filter(|s| !s.is_empty()).collect();
        let limit = |id: &str, default| {
            options
                .get(id)
                .and_then(|t| t.get("max"))
                .and_then(toml::Value::as_integer)
                .and_then(|v| usize::try_from(v).ok())
                .unwrap_or(default)
        };
        if url.as_str().len() > limit("url.long", 115) {
            self.report("url.long", url.as_str().len());
        }
        if parts.len() > limit("url.deep", 5) {
            self.report("url.deep", parts.len());
        }
        for (condition, id) in [
            (path.chars().any(char::is_uppercase), "url.uppercase"),
            (path.contains('_'), "url.underscore"),
            (path.chars().any(char::is_whitespace), "url.space"),
            (!path.is_ascii(), "url.non-ascii"),
            (url.path().contains("//"), "url.double-slash"),
            (
                parts.iter().collect::<BTreeSet<_>>().len() != parts.len(),
                "url.repeated-path",
            ),
            (
                !url.username().is_empty() || url.password().is_some(),
                "url.credentials",
            ),
            (url.scheme() == "http", "security.http"),
        ] {
            if condition {
                self.report(id, "URL");
            }
        }
        let mut keys = url
            .query_pairs()
            .map(|(k, _)| k.to_ascii_lowercase())
            .collect::<Vec<_>>();
        if keys.len() > limit("url.parameters", 1) {
            self.report("url.parameters", keys.len());
        }
        keys.extend(
            path.split(';')
                .skip(1)
                .filter_map(|s| s.split_once('=').map(|(k, _)| k.to_ascii_lowercase())),
        );
        if keys.iter().any(|k| {
            matches!(
                k.as_str(),
                "sessionid" | "jsessionid" | "phpsessid" | "aspsessionid" | "session_id"
            )
        }) {
            self.report("url.session-id", "session parameter");
        }
        if keys
            .iter()
            .any(|k| k.starts_with("utm_") || matches!(k.as_str(), "gclid" | "fbclid" | "msclkid"))
        {
            self.report("url.tracking", "tracking parameter");
        }
    }

    fn headers(&mut self, response: &Response, html: bool, meta_csp: bool, referrer: Option<&str>) {
        let header = |name: &str| response.headers.get(name).map_or("", |s| s.trim());
        if header("content-type")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            self.report("http.missing-content-type", "Content-Type");
        }
        if header("cache-control").is_empty() && header("expires").is_empty() {
            self.report("http.missing-cache-policy", "Cache-Control / Expires");
        }
        if !header("x-content-type-options").eq_ignore_ascii_case("nosniff") {
            self.report("security.nosniff", "X-Content-Type-Options");
        }
        if self.url.scheme() == "https"
            && !header("strict-transport-security")
                .split(';')
                .filter_map(|d| d.split_once('='))
                .any(|(k, v)| {
                    k.trim().eq_ignore_ascii_case("max-age")
                        && v.trim()
                            .trim_matches('"')
                            .parse::<u64>()
                            .is_ok_and(|n| n > 0)
                })
        {
            self.report("security.hsts", "Strict-Transport-Security");
        }
        if !html {
            return;
        }
        let csp = header("content-security-policy");
        if csp.is_empty() && !meta_csp {
            self.report("security.csp", "Content-Security-Policy");
        }
        let frame_policy = csp
            .split(',')
            .filter_map(|policy| {
                policy.split(';').find_map(|directive| {
                    let mut tokens = directive.split_ascii_whitespace();
                    tokens
                        .next()?
                        .eq_ignore_ascii_case("frame-ancestors")
                        .then(|| !tokens.any(|v| v == "*"))
                })
            })
            .reduce(|a, b| a || b);
        if !frame_policy.unwrap_or_else(|| {
            matches!(
                header("x-frame-options").to_ascii_lowercase().as_str(),
                "deny" | "sameorigin"
            )
        }) {
            self.report(
                "security.frame-protection",
                "X-Frame-Options / CSP frame-ancestors",
            );
        }
        let policy = referrer
            .unwrap_or_else(|| header("referrer-policy").rsplit(',').next().unwrap_or(""))
            .trim()
            .to_ascii_lowercase();
        match policy.as_str() {
            "" => self.report("security.referrer-policy", "Referrer-Policy"),
            "unsafe-url" | "no-referrer-when-downgrade" => {
                self.report("security.unsafe-referrer", policy)
            }
            _ => {}
        }
    }
}

fn web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.has_host()
}
fn resolve(base: &Url, href: &str) -> Option<Url> {
    if href.is_empty() {
        return None;
    }
    base.join(href).ok().filter(web)
}

#[derive(Default)]
struct Links {
    canonicals: BTreeSet<Url>,
    canonical_count: usize,
    languages: BTreeMap<String, Url>,
    has_languages: bool,
    has_self: bool,
}

impl Links {
    fn add(
        &mut self,
        a: &mut Audit,
        base: &Url,
        href: &str,
        rel: &str,
        lang: Option<&str>,
        outside: bool,
    ) {
        let rel = |name: &str| {
            rel.split_ascii_whitespace()
                .any(|v| v.eq_ignore_ascii_case(name))
        };
        let href = href.trim_ascii();
        let absolute = Url::parse(href).is_ok_and(|u| web(&u));
        let target = resolve(base, href);
        if rel("canonical") {
            self.canonical_count += 1;
            if outside {
                a.report("canonical.outside-head", href);
            }
            if let Some(url) = &target {
                if !absolute {
                    a.report("canonical.relative", href);
                }
                if url.fragment().is_some() {
                    a.report("canonical.fragment", href);
                }
                if url.host() != a.url.host() {
                    a.report("canonical.cross-domain", url);
                }
                if a.url.scheme() == "https" && url.scheme() == "http" {
                    a.report("canonical.downgrade", url);
                }
                if url != a.url {
                    a.report("canonical.non-self", url);
                }
                if !outside {
                    self.canonicals.insert(url.clone());
                }
            } else {
                a.report("canonical.invalid", href);
            }
        }
        let Some(lang) = lang else {
            return;
        };
        if !rel("alternate") {
            a.report("hreflang.missing-rel", lang);
            return;
        }
        self.has_languages = true;
        let lang = lang.trim().to_ascii_lowercase();
        if outside {
            a.report("hreflang.outside-head", &lang);
        }
        if !valid_language(&lang) {
            a.report("hreflang.invalid-code", &lang);
        }
        let Some(url) = target else {
            a.report("hreflang.invalid-url", lang);
            return;
        };
        if !absolute {
            a.report("hreflang.relative", href);
        }
        if url.fragment().is_some() {
            a.report("hreflang.fragment", href);
        }
        self.has_self |= !outside && url == *a.url;
        if !outside && let Some(old) = self.languages.insert(lang.clone(), url.clone()) {
            a.report("hreflang.duplicate", &lang);
            if old != url {
                a.report("hreflang.conflict", lang);
            }
        }
    }

    fn finish(&self, a: &mut Audit, html: bool, noindex: bool) {
        if self.canonical_count == 0 && html {
            a.report("canonical.missing", "No canonical link");
        }
        if self.canonical_count > 1 {
            a.report("canonical.multiple", self.canonical_count);
        }
        if self.canonicals.len() > 1 {
            a.report("canonical.conflict", "Distinct canonical URLs");
        }
        if noindex && self.canonicals.iter().any(|u| u != a.url) {
            a.report("canonical.source-noindex", "noindex");
        }
        if self.has_languages {
            if !self.has_self {
                a.report("hreflang.missing-self-tag", "No matching URL");
            }
            if !self.languages.contains_key("x-default") {
                a.report("hreflang.missing-default", "x-default");
            }
            if noindex {
                a.report("hreflang.source-noindex", "noindex");
            }
        }
    }
}

fn valid_language(lang: &str) -> bool {
    if lang == "x-default" {
        return true;
    }
    let alpha = |s: &str, n| s.len() == n && s.bytes().all(|b| b.is_ascii_alphabetic());
    let mut parts = lang.split('-');
    let language = parts.next().unwrap_or("");
    if !(alpha(language, 2) || alpha(language, 3)) {
        return false;
    }
    let mut region = parts.next();
    if region.is_some_and(|s| alpha(s, 4)) {
        region = parts.next();
    }
    region.is_none_or(|s| {
        (alpha(s, 2) && !matches!(s, "uk" | "eu" | "un"))
            || (s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none()
}

// Commas in URI references and quoted parameters are part of the Link value.
fn link_parts(value: &str, separator: char) -> impl Iterator<Item = &str> {
    let mut end = None;
    let mut escaped = false;
    value.split(move |ch| {
        if escaped {
            escaped = false;
            return false;
        }
        match end {
            Some('"') if ch == '\\' => escaped = true,
            Some(c) if c == ch => end = None,
            None if ch == '<' => end = Some('>'),
            None if ch == '"' => end = Some('"'),
            None if ch == separator => return true,
            _ => {}
        }
        false
    })
}

struct HeaderLink<'a> {
    href: &'a str,
    rel: &'a str,
    languages: Vec<&'a str>,
    valid: bool,
}

fn header_links(value: &str) -> impl Iterator<Item = Option<HeaderLink<'_>>> {
    static PARAM: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"^[!#$%&'*+.^_`|~0-9A-Za-z-]+\s*=\s*([!#$%&'*+.^_`|~0-9A-Za-z-]+|"(?:[^"\\]|\\.)*")$"#)
            .expect("valid Link parameter")
    });
    link_parts(value, ',').map(|entry| {
        let (href, params) = entry.trim().strip_prefix('<')?.split_once('>')?;
        let mut rel = None;
        let mut languages = Vec::new();
        let mut valid = params.trim_start().starts_with(';');
        for param in link_parts(params, ';')
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            valid &= PARAM.is_match(param);
            let Some((k, v)) = param.split_once('=') else {
                continue;
            };
            let v = v.trim().trim_matches('"');
            match k.trim().to_ascii_lowercase().as_str() {
                "rel" => valid &= rel.replace(v).is_none(),
                "hreflang" => languages.push(v),
                // An anchor changes the context of the link.
                "anchor" => valid = false,
                _ => {}
            }
        }
        Some(HeaderLink {
            href,
            rel: rel.unwrap_or_default(),
            languages,
            valid,
        })
    })
}

// Existing metadata checks tolerate broken entries. Cross-format comparisons
// require every declaration to be parseable and at most one canonical.
pub(crate) fn header_canonical(url: &Url, response: &Response) -> Result<Option<Url>, ()> {
    let Some(value) = response.headers.get("link") else {
        return Ok(None);
    };
    let mut canonical = None;
    for entry in header_links(value) {
        let link = entry.ok_or(())?;
        if !link.valid || link.rel.is_empty() {
            return Err(());
        }
        if !link
            .rel
            .split_ascii_whitespace()
            .any(|r| r.eq_ignore_ascii_case("canonical"))
        {
            continue;
        }
        let invalid = std::cell::Cell::new(false);
        let target = Url::options()
            .base_url(Some(url))
            .syntax_violation_callback(Some(&|_| invalid.set(true)))
            .parse(link.href)
            .map_err(|_| ())?;
        if canonical.is_some()
            || invalid.get()
            || link.href.is_empty()
            || !crate::http::safe(&target)
            || target.fragment().is_some()
        {
            return Err(());
        }
        canonical = Some(target);
    }
    Ok(canonical)
}

#[derive(Default)]
struct Robots {
    scopes: BTreeMap<String, BTreeSet<String>>,
    metas: BTreeSet<String>,
}

impl Robots {
    fn noindex(&self, scope: &str) -> bool {
        self.scopes
            .get(scope)
            .is_some_and(|s| s.contains("noindex"))
    }

    fn add(&mut self, a: &mut Audit, scope: &str, value: &str, header: bool) {
        let mut scope = scope.to_owned();
        if !header && !self.metas.insert(scope.clone()) {
            a.report("robots.multiple", &scope);
        }
        if value.trim().is_empty() {
            a.report("robots.invalid", &scope);
        }
        let mut parts = value.split(',').peekable();
        while let Some(part) = parts.next() {
            let mut directive = part.trim().to_ascii_lowercase();
            if directive.contains("unavailable_after:")
                && let Some(date) =
                    parts.next_if(|s| s.trim_start().starts_with(|c: char| c.is_ascii_digit()))
            {
                directive.push(',');
                directive.push_str(&date.to_ascii_lowercase());
            }
            if header
                && let Some((name, rest)) = directive.split_once(':')
                && !matches!(
                    name.trim(),
                    "max-snippet" | "max-video-preview" | "max-image-preview" | "unavailable_after"
                )
                && (name.trim() == "*"
                    || (name.trim().starts_with(|c: char| c.is_ascii_alphabetic())
                        && !name.trim().contains(char::is_whitespace)))
            {
                scope = match name.trim() {
                    "*" => "robots",
                    agent => agent,
                }
                .to_owned();
                directive = rest.trim().to_owned();
            }
            let set = self.scopes.entry(scope.clone()).or_default();
            let (name, arg) = directive.split_once(':').unwrap_or((&directive, ""));
            let arg = arg.trim();
            let valid = match name.trim() {
                "max-snippet" | "max-video-preview" => arg.parse::<i64>().is_ok_and(|n| n >= -1),
                "max-image-preview" => matches!(arg, "none" | "standard" | "large"),
                "unavailable_after" => !arg.is_empty(),
                _ => {
                    for token in directive.split_ascii_whitespace() {
                        match token {
                            "none" => set.extend(["noindex".into(), "nofollow".into()]),
                            "all" => set.extend(["index".into(), "follow".into()]),
                            _ => {
                                set.insert(token.into());
                            }
                        }
                    }
                    continue;
                }
            };
            if !valid {
                a.report("robots.invalid", format!("{scope}: {directive}"));
            } else {
                set.insert(format!("{}:{arg}", name.trim()));
            }
        }
    }

    fn finish(self, a: &mut Audit) -> bool {
        let general = self.scopes.get("robots");
        for (scope, set) in &self.scopes {
            let has = |d: &str| set.contains(d) || general.is_some_and(|s| s.contains(d));
            for (positive, negative) in [("index", "noindex"), ("follow", "nofollow")] {
                if has(positive)
                    && has(negative)
                    && (set.contains(positive) || set.contains(negative))
                {
                    a.report(
                        "robots.conflict",
                        format!("{scope}: {positive}, {negative}"),
                    );
                }
            }
            for directive in set {
                let id = match directive.split(':').next().unwrap_or("") {
                    "indexifembedded" if has("noindex") => "robots.indexifembedded",
                    "indexifembedded" => "robots.orphan-indexifembedded",
                    "noindex" => "robots.noindex",
                    "nofollow" => "robots.nofollow",
                    "noarchive" => "robots.noarchive",
                    "nosnippet" => "robots.nosnippet",
                    "noimageindex" => "robots.noimageindex",
                    "unavailable_after" => "robots.unavailable-after",
                    "max-snippet" | "max-image-preview" | "max-video-preview" => {
                        "robots.preview-limit"
                    }
                    _ => continue,
                };
                a.report(id, format!("{scope}: {directive}"));
            }
        }
        self.noindex("robots")
    }
}

fn present(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(arr) => arr.iter().any(present),
        Value::Object(obj) => !obj.is_empty(),
        _ => true,
    }
}

fn schema_item(a: &mut Audit, v: &Value, top: bool) {
    if let Some(items) = v.as_array() {
        for item in items {
            schema_item(a, item, top);
        }
        return;
    }
    let Some(obj) = v.as_object() else {
        return;
    };
    let types = &v["@type"];
    let mut typed = false;
    for kind in std::iter::once(types)
        .chain(types.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        typed = true;
        let kind = kind.rsplit(['/', '#', ':']).next().unwrap_or("");
        let fields: &[&str] = match kind {
            "Article" | "NewsArticle" | "BlogPosting" => {
                for key in ["headline", "author", "datePublished", "image"] {
                    if !present(&v[key]) {
                        a.report("structured-data.article", format!("{kind}.{key}"));
                    }
                }
                &[]
            }
            "Product" => &["name", "offers|review|aggregateRating"],
            "Recipe" => &["name", "image"],
            "Event" | "MusicEvent" | "SportsEvent" => &["name", "startDate", "location"],
            "QAPage" => &["mainEntity"],
            "Offer" => &["price|priceSpecification"],
            "AggregateOffer" => &["lowPrice", "priceCurrency"],
            "SoftwareApplication" => &["name", "offers", "aggregateRating|review"],
            "Course" => &["name", "description", "provider"],
            "FAQPage" => &["mainEntity"],
            "Question" => &["name", "acceptedAnswer|suggestedAnswer"],
            "Answer" => &["text"],
            "VideoObject" => &["name", "thumbnailUrl", "uploadDate"],
            "JobPosting" => &["title", "description", "datePosted", "hiringOrganization"],
            "AggregateRating" => &["ratingValue", "reviewCount|ratingCount"],
            "Review" => &["author", "reviewRating"],
            "LocalBusiness" => &["name", "address"],
            "Organization" => &["name"],
            "BreadcrumbList" => {
                let ordered = v["itemListElement"].as_array().is_some_and(|items| {
                    items.len() >= 2
                        && items.iter().enumerate().all(|(i, item)| {
                            item["position"]
                                .as_u64()
                                .or_else(|| item["position"].as_str()?.parse().ok())
                                == Some(i as u64 + 1)
                                && (present(&item["name"]) || present(&item["item"]["name"]))
                                && (i + 1 == items.len() || present(&item["item"]))
                        })
                });
                if !ordered {
                    a.report("structured-data.breadcrumb", "itemListElement");
                }
                &[]
            }
            _ => &[],
        };
        for field in fields {
            if !field.split('|').any(|key| present(&v[key])) {
                a.report("structured-data.missing-field", format!("{kind}.{field}"));
            }
        }
    }
    if let Some(graph) = obj.get("@graph")
        && !graph.as_object().is_some_and(|o| !o.is_empty())
        && !graph
            .as_array()
            .is_some_and(|items| !items.is_empty() && items.iter().all(Value::is_object))
    {
        a.report("structured-data.invalid-graph", "@graph");
    }
    if top && !typed && !obj.contains_key("@graph") && !(obj.len() == 1 && obj.contains_key("@id"))
    {
        a.report("structured-data.missing-type", "JSON-LD");
    }
    for (key, value) in obj {
        if key != "@context" && (value.is_object() || value.is_array()) {
            schema_item(a, value, key == "@graph");
        }
    }
}

fn json_ld(a: &mut Audit, raw: &str) {
    let value = match serde_json::from_str::<Value>(raw) {
        Ok(v) => v,
        Err(e) => {
            a.report("structured-data.invalid-json", e);
            return;
        }
    };
    if !value.is_object()
        && !value
            .as_array()
            .is_some_and(|items| !items.is_empty() && items.iter().all(Value::is_object))
    {
        a.report("structured-data.invalid-root", "JSON-LD");
        return;
    }
    for root in value
        .as_array()
        .map_or(std::slice::from_ref(&value), Vec::as_slice)
    {
        if !present(&root["@context"]) {
            a.report("structured-data.missing-context", "JSON-LD");
        }
        schema_item(a, root, true);
    }
}

#[derive(Default)]
struct Social<'a>(BTreeMap<String, &'a str>);

impl<'a> Social<'a> {
    fn add(&mut self, a: &mut Audit, key: String, value: &'a str, outside: bool) {
        if outside {
            a.report("social.outside-head", &key);
        }
        if matches!(
            key.as_str(),
            "og:url"
                | "og:image"
                | "og:image:url"
                | "og:video"
                | "og:audio"
                | "twitter:image"
                | "twitter:player"
        ) && !value.is_empty()
            && !Url::parse(value).is_ok_and(|u| web(&u))
        {
            a.report("social.invalid-url", &key);
        }
        use std::collections::btree_map::Entry;
        match self.0.entry(key) {
            Entry::Occupied(entry) => {
                let key = entry.key();
                if matches!(
                    key.as_str(),
                    "og:title"
                        | "og:type"
                        | "og:url"
                        | "og:description"
                        | "twitter:card"
                        | "twitter:title"
                        | "twitter:description"
                ) {
                    a.report("social.duplicate", key);
                }
            }
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
        }
    }

    fn finish(&self, a: &mut Audit, canonical: Option<&Url>) {
        let has = |k: &str| self.0.get(k).is_some_and(|v| !v.is_empty());
        if !self.0.keys().any(|k| k.starts_with("og:")) {
            a.report("social.missing-og", "Open Graph");
        } else {
            for key in ["og:title", "og:type", "og:url", "og:image"] {
                if !has(key) && !(key == "og:image" && has("og:image:url")) {
                    a.report("social.incomplete-og", key);
                }
            }
            if let (Some(url), Some(canonical)) = (
                self.0.get("og:url").and_then(|s| Url::parse(s).ok()),
                canonical,
            ) && &url != canonical
            {
                a.report("social.canonical-mismatch", url);
            }
        }
        match self.0.get("twitter:card").copied().unwrap_or("") {
            "" => a.report("social.missing-card", "twitter:card"),
            kind @ ("summary" | "summary_large_image" | "player") => {
                if !has("twitter:title") && !has("og:title") {
                    a.report("social.incomplete-card", "twitter:title");
                }
                if kind != "summary"
                    && !has("twitter:image")
                    && !has("og:image")
                    && !has("og:image:url")
                {
                    a.report("social.incomplete-card", "twitter:image");
                }
                if kind == "player" {
                    for key in [
                        "twitter:player",
                        "twitter:player:width",
                        "twitter:player:height",
                    ] {
                        if !has(key) {
                            a.report("social.incomplete-card", key);
                        }
                    }
                }
            }
            "app" => {}
            other => a.report("social.invalid-card", other),
        }
    }
}

fn in_template(e: ElementRef<'_>) -> bool {
    e.ancestors()
        .filter_map(ElementRef::wrap)
        .any(|p| p.value().name() == "template")
}

/// Inspect an internal resource with lowercase response header names.
/// Pass the parsed document only for HTML. Severity is assigned by the caller.
pub fn analyze(
    url: &Url,
    response: &Response,
    html: Option<&Html>,
    options: &Options,
) -> Vec<Finding> {
    analyze_page(url, response, html, options).0
}

/// The flag covers general and Googlebot X-Robots-Tag directives only.
/// Combine it with the HTML noindex flag from page analysis.
pub(crate) fn analyze_page(
    url: &Url,
    response: &Response,
    html: Option<&Html>,
    options: &Options,
) -> (Vec<Finding>, bool) {
    let mut a = Audit {
        url,
        findings: Vec::new(),
    };
    a.check_url(options);
    if response.error.is_some() {
        return (a.findings, false);
    }
    let mut links = Links::default();
    let mut robots = Robots::default();
    if let Some(value) = response.headers.get("link") {
        for HeaderLink {
            href,
            rel,
            languages,
            ..
        } in header_links(value).flatten()
        {
            links.add(&mut a, url, href, rel, languages.first().copied(), false);
            for &lang in languages.iter().skip(1) {
                if rel
                    .split_ascii_whitespace()
                    .any(|r| r.eq_ignore_ascii_case("alternate"))
                {
                    links.add(&mut a, url, href, "alternate", Some(lang), false);
                }
            }
        }
    }
    if let Some(value) = response.headers.get("x-robots-tag") {
        for line in value.split('\n') {
            robots.add(&mut a, "robots", line, true);
        }
    }
    let header_noindex = robots.noindex("robots") || robots.noindex("googlebot");
    let mut social = Social::default();
    let mut structured = false;
    let mut csp = false;
    let mut referrer = None;
    if let Some(doc) = html {
        static BASE: LazyLock<Selector> =
            LazyLock::new(|| Selector::parse("base[href]").expect("valid base URL selector"));
        let base = doc
            .select(&BASE)
            .find(|e| !in_template(*e))
            .and_then(|e| resolve(url, e.attr("href")?.trim_ascii()));
        let base = base.as_ref().unwrap_or(url);
        for e in doc.select(&METADATA) {
            if in_template(e) {
                continue;
            }
            let attr = |key: &str| crate::page::attr(e, key);
            let outside = || {
                !e.ancestors()
                    .filter_map(ElementRef::wrap)
                    .any(|p| p.value().name() == "head")
            };
            if e.attr("itemscope").is_some() || !attr("typeof").is_empty() {
                structured = true;
            }
            if e.attr("itemtype").is_some() && e.attr("itemscope").is_none() {
                a.report("structured-data.microdata", attr("itemtype"));
            }
            if e.attr("itemscope").is_some() && attr("itemtype").is_empty() {
                a.report("structured-data.missing-type", "itemscope");
            }
            let resource = match e.value().name() {
                "a" | "area" => {
                    if attr("target").eq_ignore_ascii_case("_blank")
                        && !attr("rel").split_ascii_whitespace().any(|token| {
                            token.eq_ignore_ascii_case("noopener")
                                || token.eq_ignore_ascii_case("noreferrer")
                        })
                        && let Some(target) = resolve(base, attr("href"))
                        && target.origin() != url.origin()
                    {
                        a.report("security.unsafe-cross-origin-links", target);
                    }
                    continue;
                }
                "meta" => {
                    let name = attr("name").to_ascii_lowercase();
                    let value = attr("content");
                    if matches!(
                        name.as_str(),
                        "robots"
                            | "googlebot"
                            | "googlebot-news"
                            | "bingbot"
                            | "yandex"
                            | "baiduspider"
                            | "duckduckbot"
                    ) {
                        if outside() {
                            a.report("robots.outside-head", &name);
                        }
                        robots.add(&mut a, &name, value, false);
                    }
                    match attr("http-equiv").to_ascii_lowercase().as_str() {
                        "refresh" => a.report("http.meta-refresh", value),
                        "content-security-policy" if !outside() && !value.is_empty() => csp = true,
                        _ => {}
                    }
                    if name == "referrer" && !value.is_empty() && !outside() {
                        referrer = Some(value);
                    }
                    let key = if attr("property").is_empty() {
                        name
                    } else {
                        attr("property").to_ascii_lowercase()
                    };
                    if key.starts_with("og:") || key.starts_with("twitter:") {
                        social.add(&mut a, key, value, outside());
                    }
                    continue;
                }
                "link" => {
                    let rel = attr("rel").to_ascii_lowercase();
                    let has = |r: &str| rel.split_ascii_whitespace().any(|t| t == r);
                    if has("canonical") || e.attr("hreflang").is_some() {
                        if has("canonical")
                            && ["hreflang", "media", "type", "lang"]
                                .iter()
                                .any(|k| e.attr(k).is_some())
                        {
                            a.report("canonical.attributes", attr("href"));
                        }
                        links.add(
                            &mut a,
                            base,
                            attr("href"),
                            &rel,
                            e.attr("hreflang"),
                            outside(),
                        );
                    }
                    if !has("stylesheet") && !has("preload") && !has("modulepreload") {
                        continue;
                    }
                    attr("href")
                }
                "script" => {
                    if attr("type")
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .eq_ignore_ascii_case("application/ld+json")
                    {
                        structured = true;
                        json_ld(&mut a, &e.text().collect::<String>());
                        continue;
                    }
                    attr("src")
                }
                "form" => {
                    if url.scheme() == "http" {
                        a.report("security.form-on-http", "form on insecure page");
                    }
                    if resolve(base, attr("action")).is_some_and(|u| u.scheme() == "http") {
                        a.report("security.insecure-form", attr("action"));
                    }
                    continue;
                }
                "object" => attr("data"),
                "source" | "audio" | "video" | "iframe" | "embed" => attr("src"),
                _ => continue,
            };
            if url.scheme() == "https"
                && resolve(base, resource).is_some_and(|u| u.scheme() == "http")
            {
                a.report("security.mixed-content", resource);
            }
        }
        if !structured {
            a.report("structured-data.missing", "No structured markup");
        }
        social.finish(
            &mut a,
            links
                .canonicals
                .first()
                .filter(|_| links.canonicals.len() == 1),
        );
    }
    a.headers(response, html.is_some(), csp, referrer);
    let noindex = robots.finish(&mut a);
    links.finish(&mut a, html.is_some(), noindex);
    (a.findings, header_noindex)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: &str = "https://example.org/en";

    fn inspect(headers: &[(&str, &str)], body: Option<&str>) -> Vec<Finding> {
        let response = Response {
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        };
        let results = analyze(
            &Url::parse(PAGE).unwrap(),
            &response,
            body.map(Html::parse_document).as_ref(),
            &Options::new(),
        );
        for f in &results {
            assert!(RULES.iter().any(|r| r.id == f.rule), "{}", f.rule);
            assert!(f.severity.is_empty());
            assert_eq!(f.url, PAGE);
        }
        results
    }

    fn has(results: &[Finding], rule: &str) -> bool {
        results.iter().any(|f| f.rule == rule)
    }

    #[test]
    fn header_noindex_respects_crawler_scopes() {
        let url = Url::parse(PAGE).unwrap();
        for (value, expected) in [
            ("noindex", true),
            ("none", true),
            ("Googlebot: NOFOLLOW, NoIndex", true),
            ("bingbot: index, googlebot:none", true),
            ("bingbot: follow, *: noindex", true),
            ("bingbot: noindex", false),
            ("Bingbot : none", false),
            ("googlebot-news: nofollow, noindex", false),
            ("googlebot: index, bingbot: none", false),
            ("max-image-preview: none", false),
        ] {
            let mut response = Response::default();
            response.headers.insert("x-robots-tag".into(), value.into());
            let (_, noindex) = analyze_page(&url, &response, None, &Options::new());
            assert_eq!(noindex, expected, "{value}");
        }
    }

    #[test]
    fn googlebot_noindex_does_not_trigger_general_canonical_warning() {
        let mut response = Response::default();
        response
            .headers
            .insert("x-robots-tag".into(), "googlebot: noindex".into());
        let html = Html::parse_document(r#"<link rel="canonical" href="/other">"#);
        let (findings, header_noindex) = analyze_page(
            &Url::parse(PAGE).unwrap(),
            &response,
            Some(&html),
            &Options::new(),
        );
        assert!(header_noindex);
        assert!(has(&findings, "canonical.non-self"));
        assert!(!has(&findings, "canonical.source-noindex"));
    }

    #[test]
    fn header_flag_is_independent_of_html_and_scoped_findings() {
        let mut response = Response::default();
        response
            .headers
            .insert("x-robots-tag".into(), "bingbot: noindex".into());
        let html = Html::parse_document(
            r#"<meta name="robots" content="noindex"><link rel="canonical" href="/other">"#,
        );
        let (findings, header_noindex) = analyze_page(
            &Url::parse(PAGE).unwrap(),
            &response,
            Some(&html),
            &Options::new(),
        );
        assert!(!header_noindex);
        assert!(
            findings
                .iter()
                .any(|f| f.rule == "robots.noindex" && f.evidence == "bingbot: noindex")
        );
        assert!(has(&findings, "canonical.source-noindex"));
    }

    #[test]
    fn clean_document() {
        let results = inspect(
            &[
                ("content-type", "text/html"),
                ("cache-control", "no-cache"),
                (
                    "strict-transport-security",
                    "max-age=31536000; includeSubDomains",
                ),
                (
                    "content-security-policy",
                    "default-src 'self'; frame-ancestors 'none'",
                ),
                ("x-content-type-options", "nosniff"),
                ("referrer-policy", "same-origin"),
            ],
            Some(
                r#"<head>
 <link rel="Canonical" href="https://example.org/en">
 <link rel="alternate" hreflang="en" href="https://example.org/en">
 <link rel="alternate" hreflang="zh-Hant-TW" href="https://example.org/zh">
 <link rel="alternate" hreflang="x-default" href="https://example.org/">
 <meta property="og:url" content="https://example.org/en">
 <meta property="og:type" content="website">
 <meta property="og:title" content="Example">
 <meta property="og:image" content="https://example.org/preview">
 <meta name="twitter:card" content="summary_large_image">
 <script type="application/ld+json">{"@context":"https://schema.org","@graph":[{"@type":"Organization","name":"Example"}]}</script>
 </head>"#,
            ),
        );
        assert_eq!(results, vec![]);
    }

    #[test]
    fn failed_fetch_only_checks_url_and_honors_limits() {
        let opts: Options = toml::from_str(
            r#"["url.deep"]
 max=1
 ["url.parameters"]
 max=2
 ["url.long"]
 max=10"#,
        )
        .unwrap();
        let url = Url::parse("https://example.org/x%2Fx?utm_source=a&b=c").unwrap();
        let results = analyze(
            &url,
            &Response {
                error: Some("timeout".into()),
                ..Default::default()
            },
            None,
            &opts,
        );
        assert_eq!(
            results
                .iter()
                .map(|f| f.rule.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["url.long", "url.tracking"])
        );
    }

    #[test]
    fn non_html_uses_header_links_and_scoped_directives() {
        let results = inspect(
            &[
                (
                    "link",
                    r#"<https://example.org/a,b>; title="a,b"; rel="canonical", <https://example.org/en>; rel="alternate"; hreflang=en; hreflang=x-default"#,
                ),
                (
                    "x-robots-tag",
                    "googlebot: none, unavailable_after: Wed, 03 Dec 2025 13:00:00 GMT",
                ),
            ],
            None,
        );
        assert!(has(&results, "canonical.non-self") && has(&results, "robots.nofollow"));
        assert!(
            results
                .iter()
                .any(|f| f.rule == "robots.unavailable-after" && f.evidence.contains("2025"))
        );
        assert!(!results.iter().any(|f| f.rule.starts_with("social.")
            || f.rule.starts_with("hreflang.")
            || f.rule == "canonical.source-noindex"
            || f.rule == "security.csp"));
    }

    #[test]
    fn conflicting_sources_and_duplicate_locales() {
        let results = inspect(
            &[
                ("link", "<https://example.org/fr>; rel=canonical"),
                ("x-robots-tag", "noindex"),
            ],
            Some(
                r#"
 <base href="https://example.org/base/">
 <link rel=canonical href="page">
 <meta property="og:url" content="https://example.org/en">
 <meta name=googlebot content="index,max-snippet:-2">
 <link rel=alternate hreflang="EN" href="https://example.org/en">
 <link rel=alternate hreflang="en" href="/other">
 <link rel=alternate hreflang="en_UK" href="mailto:invalid">
 "#,
            ),
        );
        for id in [
            "canonical.multiple",
            "canonical.conflict",
            "canonical.source-noindex",
            "robots.conflict",
            "robots.invalid",
            "hreflang.conflict",
            "hreflang.invalid-code",
            "hreflang.invalid-url",
            "hreflang.source-noindex",
        ] {
            assert!(has(&results, id), "{id}");
        }
        assert!(
            !has(&results, "social.canonical-mismatch")
                && !has(&results, "hreflang.missing-self-tag")
        );
        assert!(
            results
                .iter()
                .any(|f| f.evidence == "https://example.org/base/page")
        );
    }

    #[test]
    fn framing_policy_takes_precedence_and_inert_resources_are_ignored() {
        let results = inspect(
            &[
                ("content-security-policy", "frame-ancestors 'self' *"),
                ("x-frame-options", "DENY"),
            ],
            Some(
                r#"<template><meta name=robots content=noindex></template>
 <body><script src="http://example.org/app.js"></script>
 <form action="http://example.org/post"></form>
 <link rel=canonical href="https://example.org/en"></body>"#,
            ),
        );
        assert!(!has(&results, "robots.noindex"));
        for id in [
            "security.frame-protection",
            "security.mixed-content",
            "security.insecure-form",
            "canonical.outside-head",
        ] {
            assert!(has(&results, id), "{id}");
        }
    }

    #[test]
    fn nested_rich_results_and_card_metadata() {
        let results = inspect(
            &[],
            Some(
                r#"
 <script type="application/ld+json">{</script>
 <script type="application/ld+json">[{"@context":"https://schema.org","@type":["Product"],"name":"Example","offers":{},"breadcrumb":{"@type":"BreadcrumbList","itemListElement":[]}}]</script>
 <link rel=canonical href="https://example.org/en">
 <meta property="og:url" content="https://example.org/fr">
 <meta property="og:image" content="/preview">
 <meta name="twitter:card" content="player">"#,
            ),
        );
        assert!(
            results
                .iter()
                .any(|f| f.evidence == "Product.offers|review|aggregateRating")
        );
        for id in [
            "structured-data.invalid-json",
            "structured-data.breadcrumb",
            "social.invalid-url",
            "social.canonical-mismatch",
            "social.incomplete-card",
        ] {
            assert!(has(&results, id), "{id}");
        }
    }

    #[test]
    fn scoped_embedding_and_malformed_graph() {
        let results = inspect(
            &[("x-robots-tag", "googlebot: noindex, indexifembedded")],
            Some(
                r#"
 <meta name="bingbot" content="indexifembedded">
 <script type="application/ld+json">{"@context":"https://schema.org","@graph":[]}</script>"#,
            ),
        );
        for id in [
            "robots.indexifembedded",
            "robots.orphan-indexifembedded",
            "structured-data.invalid-graph",
        ] {
            assert!(has(&results, id), "{id}");
        }
    }

    #[test]
    fn blank_target_requires_an_explicit_safeguard_across_origins() {
        let results = inspect(
            &[],
            Some(
                r#"
 <a href="//example.org:443/local" target="_blank"></a>
 <a href="//example.net/one" target="_BLANK" rel="nofollow"></a>
 <area href="https://example.org:8443/two" target="_blank">
 <a href="https://example.net/" target="_blank" rel="external NOOPENER"></a>
 <a href="https://example.net/" target="_blank" rel="noreferrer"></a>
 <a href="https://example.net/"></a>
 <a href="mailto:contact@example.org" target="_blank"></a>"#,
            ),
        );
        assert_eq!(
            results
                .iter()
                .filter(|f| f.rule == "security.unsafe-cross-origin-links")
                .map(|f| f.evidence.as_str())
                .collect::<Vec<_>>(),
            ["https://example.net/one", "https://example.org:8443/two"]
        );
        let based = inspect(
            &[],
            Some(r#"<base href="https://example.net/"><a href="relative" target="_blank"></a>"#),
        );
        assert!(has(&based, "security.unsafe-cross-origin-links"));
    }
}
