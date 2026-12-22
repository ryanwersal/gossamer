use crate::{Finding, Link, Options, Page, Rule, Setting};
use scraper::{ElementRef, Html, Selector};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use url::Url;

pub const RULES: &[Rule] = &[
    Rule::new("title.missing", "error", "Page title is missing or empty"),
    Rule::new("title.multiple", "error", "Multiple page titles"),
    Rule::new("title.too-short", "info", "Short page title").settings(&[Setting::Integer("min")]),
    Rule::new("title.too-long", "warn", "Long page title").settings(&[Setting::Integer("max")]),
    Rule::new("title.same-as-h1", "info", "Title repeats the main heading"),
    Rule::new("title.outside-head", "warn", "Page title outside the head"),
    Rule::new(
        "description.missing",
        "warn",
        "Meta description is missing or empty",
    ),
    Rule::new("description.multiple", "warn", "Multiple meta descriptions"),
    Rule::new("description.too-short", "info", "Short meta description")
        .settings(&[Setting::Integer("min")]),
    Rule::new("description.too-long", "warn", "Long meta description")
        .settings(&[Setting::Integer("max")]),
    Rule::new(
        "description.outside-head",
        "warn",
        "Meta description outside the head",
    ),
    Rule::new("h1.missing", "warn", "No nonempty H1"),
    Rule::new(
        "h1.image-only",
        "info",
        "H1 relies on an image alternative and has no direct text",
    ),
    Rule::new("h1.multiple", "warn", "Multiple H1 headings"),
    Rule::new("h1.too-long", "info", "Long H1 heading").settings(&[Setting::Integer("max")]),
    Rule::new("h2.missing", "info", "No nonempty H2"),
    Rule::new("h2.multiple", "info", "Multiple H2 headings").optional(),
    Rule::new("h2.too-long", "info", "Long H2 heading").settings(&[Setting::Integer("max")]),
    Rule::new("heading.empty", "warn", "Empty heading"),
    Rule::new(
        "heading.skipped-level",
        "warn",
        "Heading sequence skips a level",
    ),
    Rule::new(
        "heading.repeated",
        "info",
        "Heading text repeated on the page",
    )
    .optional(),
    Rule::new("content.thin", "warn", "Low word count").settings(&[Setting::Integer("min")]),
    Rule::new("content.placeholder", "warn", "Placeholder text in body"),
    Rule::new("image.missing-alt", "warn", "Image has no alt attribute"),
    Rule::new(
        "image.empty-alt",
        "info",
        "Check that an image with empty alt is decorative",
    )
    .optional(),
    Rule::new(
        "image.missing-title",
        "info",
        "Image has no nonblank title attribute",
    )
    .optional(),
    Rule::new("image.long-alt", "info", "Long image alternative")
        .settings(&[Setting::Integer("max")]),
    Rule::new(
        "image.generic-alt",
        "info",
        "Image alternative is generic or a filename",
    ),
    Rule::new(
        "image.missing-dimensions",
        "info",
        "Image lacks explicit width or height",
    ),
    Rule::new(
        "link.empty-href",
        "warn",
        "Empty or placeholder link destination",
    ),
    Rule::new("link.invalid-href", "warn", "Unresolvable link destination"),
    Rule::new("link.javascript", "warn", "JavaScript link destination"),
    Rule::new(
        "link.no-anchor-text",
        "info",
        "Named internal anchor has no text or image alternative",
    )
    .optional(),
    Rule::new("link.empty-anchor", "warn", "Link has no accessible name")
        .settings(&[Setting::Boolean("include_hidden")]),
    Rule::new(
        "link.generic-anchor",
        "info",
        "Link text is not descriptive",
    ),
    Rule::new("link.long-anchor", "info", "Long link text").settings(&[Setting::Integer("max")]),
    Rule::new(
        "link.no-internal",
        "info",
        "No followed links to another internal page",
    ),
    Rule::new("link.high-internal", "info", "Many followed internal links")
        .settings(&[Setting::Integer("max")]),
    Rule::new("link.high-external", "info", "Many followed external links")
        .settings(&[Setting::Integer("max")]),
    Rule::new(
        "link.internal-nofollow",
        "info",
        "Internal link marked nofollow",
    ),
    Rule::new("lang.missing", "warn", "Missing document language"),
    Rule::new("lang.invalid", "warn", "Malformed document language tag"),
    Rule::new("accessibility.duplicate-id", "warn", "Duplicate element ID"),
    Rule::new(
        "accessibility.unlabeled-control",
        "warn",
        "Form control lacks a label",
    ),
    Rule::new("accessibility.empty-button", "warn", "Button lacks a name"),
    Rule::new("accessibility.iframe-title", "warn", "Frame lacks a title"),
    Rule::new(
        "accessibility.positive-tabindex",
        "info",
        "Positive tabindex overrides document order",
    ),
    Rule::new(
        "accessibility.missing-main",
        "info",
        "Missing main landmark",
    ),
    Rule::new(
        "accessibility.multiple-main",
        "warn",
        "Multiple main landmarks",
    ),
    Rule::new(
        "accessibility.zoom-disabled",
        "warn",
        "Viewport restricts zoom",
    ),
];

struct Audit<'a> {
    url: &'a Url,
    options: &'a Options,
    first_party_domains: &'a [String],
    findings: Vec<Finding>,
    internal: usize,
    external: usize,
}

impl Audit<'_> {
    fn report(&mut self, rule: &str, evidence: impl ToString) {
        let mut evidence = evidence.to_string();
        if let Some((end, _)) = evidence.char_indices().nth(240) {
            evidence.truncate(end);
            evidence.push('…');
        }
        self.findings.push(Finding::new(self.url, rule, evidence));
    }

    fn threshold(&self, rule: &str, key: &str, default: usize) -> usize {
        self.options
            .get(rule)
            .and_then(|table| table.get(key))
            .and_then(toml::Value::as_integer)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(default)
    }

    fn limit(&mut self, rule: &str, value: usize, key: &str, default: usize, unit: &str) {
        let limit = self.threshold(rule, key, default);
        if (key == "min" && value < limit) || (key == "max" && value > limit) {
            self.report(rule, format!("{value} {unit} ({key} {limit})"));
        }
    }

    fn metadata(&mut self, values: &[String], category: &str, min: usize, max: usize) {
        if values.len() > 1 {
            self.report(&format!("{category}.multiple"), values.len());
        }
        let count = values.first().map_or(0, |s| s.chars().count());
        if count == 0 {
            self.report(&format!("{category}.missing"), "missing or blank");
        } else {
            self.limit(
                &format!("{category}.too-short"),
                count,
                "min",
                min,
                "characters",
            );
            self.limit(
                &format!("{category}.too-long"),
                count,
                "max",
                max,
                "characters",
            );
        }
    }
}

fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn attr<'a>(el: ElementRef<'a>, key: &str) -> &'a str {
    let value = el.attr(key).unwrap_or_default();
    match key {
        // Non-ASCII spaces in a URL are significant path characters.
        "href" | "src" | "srcset" | "action" | "data" | "poster" => value.trim_ascii(),
        _ => value.trim(),
    }
}

fn token(value: &str, token: &str) -> bool {
    value
        .split_ascii_whitespace()
        .any(|s| s.eq_ignore_ascii_case(token))
}

// Keep adjacent inline text together and separate block boundaries on both sides.
fn text(root: ElementRef<'_>, alternatives: bool) -> String {
    collect_text(root, alternatives).0
}

// Only image alternatives and aria-hidden descendants can change the visible wording.
fn collect_text(root: ElementRef<'_>, alternatives: bool) -> (String, bool) {
    let mut differs = false;
    let mut out = String::new();
    let mut stack = vec![(root.children(), false)];
    while let Some((children, block)) = stack.last_mut() {
        let Some(current) = children.next() else {
            if *block {
                out.push(' ');
            }
            stack.pop();
            continue;
        };
        if let Some(t) = current.value().as_text() {
            out.push_str(t);
        } else if let Some(child) = ElementRef::wrap(current) {
            let tag = child.value().name();
            if matches!(
                tag,
                "script" | "style" | "template" | "noscript" | "head" | "svg" | "title"
            ) || child.attr("hidden").is_some()
                || (root.value().name() == "label"
                    && matches!(tag, "select" | "textarea" | "button"))
            {
                continue;
            }
            if alternatives && attr(child, "aria-hidden").eq_ignore_ascii_case("true") {
                differs = true;
                continue;
            }
            if alternatives && tag == "img" && !attr(child, "alt").is_empty() {
                differs = true;
                out.push_str(attr(child, "alt"));
            }
            let block = matches!(
                tag,
                "address"
                    | "article"
                    | "aside"
                    | "blockquote"
                    | "br"
                    | "div"
                    | "dl"
                    | "dt"
                    | "dd"
                    | "fieldset"
                    | "figure"
                    | "figcaption"
                    | "footer"
                    | "form"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "header"
                    | "hr"
                    | "li"
                    | "main"
                    | "nav"
                    | "ol"
                    | "p"
                    | "pre"
                    | "section"
                    | "table"
                    | "td"
                    | "th"
                    | "tr"
                    | "ul"
            );
            if block {
                out.push(' ');
            }
            stack.push((child.children(), block));
        }
    }
    (normalize(&out), differs)
}

type Elements<'a> = HashMap<&'a str, ElementRef<'a>>;

fn aria_name(el: ElementRef<'_>, ids: &Elements<'_>) -> Option<String> {
    let referenced = attr(el, "aria-labelledby")
        .split_ascii_whitespace()
        .filter_map(|id| ids.get(id))
        .map(|&target| {
            let label = attr(target, "aria-label");
            if !label.is_empty() {
                normalize(label)
            } else if target.value().name() == "img" {
                normalize(attr(target, "alt"))
            } else {
                text(target, true)
            }
        })
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !referenced.is_empty() {
        return Some(referenced);
    }
    let label = attr(el, "aria-label");
    (!label.is_empty()).then(|| normalize(label))
}

fn control_name(el: ElementRef<'_>, ids: &Elements<'_>) -> String {
    if let Some(label) = aria_name(el, ids) {
        return label;
    }
    let content = match el.value().name() {
        "input" if attr(el, "type").eq_ignore_ascii_case("image") => normalize(attr(el, "alt")),
        "input" if attr(el, "type").eq_ignore_ascii_case("button") => normalize(attr(el, "value")),
        "input" | "select" | "textarea" => String::new(),
        _ => text(el, true),
    };
    if content.is_empty() {
        normalize(attr(el, "title"))
    } else {
        content
    }
}

fn add(page: &mut Page, base: &Url, raw: &str, kind: &str, text: &str) {
    if !raw.is_empty()
        && let Ok(url) = base.join(raw)
    {
        page.links.push(Link {
            url,
            kind: kind.into(),
            text: text.into(),
        });
    }
}

fn related(page: &mut Page, base: &Url, el: ElementRef<'_>) {
    let raw = attr(el, "href");
    if raw.is_empty() {
        return;
    }
    let Ok(url) = base.join(raw) else {
        return;
    };
    let rel = attr(el, "rel");
    let lang = attr(el, "hreflang");
    let alternate = token(rel, "alternate");
    let markdown = alternate
        && attr(el, "type")
            .split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/markdown"));
    // Keep resolved links for diagnostics even when they cannot define graph targets.
    let head_target = || {
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && el
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|p| p.value().name() == "head")
    };
    let kind = if token(rel, "canonical") {
        if head_target() {
            page.canonical.get_or_insert_with(|| url.clone());
        }
        "canonical"
    } else if markdown || (alternate && !lang.is_empty()) {
        if !lang.is_empty() && head_target() {
            page.hreflang
                .entry(lang.to_ascii_lowercase())
                .or_insert_with(|| url.clone());
        }
        if markdown {
            "markdown-alternate"
        } else {
            "hreflang"
        }
    } else if token(rel, "stylesheet") {
        "stylesheet"
    } else if token(rel, "icon") || token(rel, "apple-touch-icon") || token(rel, "mask-icon") {
        "image"
    } else if token(rel, "manifest") || token(rel, "search") {
        "metadata"
    } else if token(rel, "preload") {
        match attr(el, "as") {
            "style" => "stylesheet",
            "image" => "image",
            "script" => "script",
            "font" => "font",
            _ => "preload",
        }
    } else if token(rel, "modulepreload") {
        "script"
    } else if token(rel, "next") {
        "next"
    } else if token(rel, "prev") {
        "prev"
    } else if alternate {
        "alternate"
    } else {
        return;
    };
    page.links.push(Link {
        url,
        kind: kind.into(),
        text: lang.into(),
    });
}

fn srcset(page: &mut Page, base: &Url, el: ElementRef<'_>) {
    // Commas inside a URL (especially a data URL) are part of the candidate.
    let mut rest = attr(el, "srcset");
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let end = rest
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        add(
            page,
            base,
            candidate.trim_end_matches(','),
            "image",
            attr(el, "alt"),
        );
        rest = &rest[end..];
        if !candidate.ends_with(',') {
            rest = rest.split_once(',').map_or("", |(_, remaining)| remaining);
        }
    }
}

fn generic_anchor(label: &str) -> bool {
    let lower = label.to_lowercase();
    matches!(
        lower.trim_end_matches(['.', '!', '…', '›', '→']).trim_end(),
        "click"
            | "click here"
            | "here"
            | "read more"
            | "learn more"
            | "find out more"
            | "more"
            | "more info"
            | "more information"
            | "link"
            | "this link"
            | "details"
            | "view more"
    )
}

impl Audit<'_> {
    fn navigation(
        &mut self,
        page: &mut Page,
        base: &Url,
        el: ElementRef<'_>,
        ids: &Elements<'_>,
        hidden: bool,
    ) {
        let Some(raw) = el.attr("href").map(str::trim_ascii) else {
            return;
        };
        let (content, differs) = if el.value().name() == "area" {
            (normalize(attr(el, "alt")), false)
        } else {
            collect_text(el, true)
        };
        let visible = (differs && !hidden).then(|| text(el, false));
        let wording = visible.as_deref().unwrap_or(&content);
        let textless = content.is_empty() && wording.is_empty();
        let override_name =
            aria_name(el, ids).or_else(|| content.is_empty().then(|| normalize(attr(el, "title"))));
        let accessible = override_name.as_deref().unwrap_or(&content);
        if !hidden && generic_anchor(wording) {
            self.report("link.generic-anchor", format!("{wording} ({raw})"));
        } else if !hidden && accessible != wording && generic_anchor(accessible) {
            self.report("link.generic-anchor", format!("{accessible} ({raw})"));
        }
        let label = override_name.unwrap_or(content);
        if raw.is_empty() || raw == "#" {
            self.report("link.empty-href", &label);
        }
        if label.is_empty() {
            if !hidden
                || self
                    .options
                    .get("link.empty-anchor")
                    .and_then(|settings| settings.get("include_hidden"))
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false)
            {
                self.report("link.empty-anchor", raw);
            }
        } else if !hidden {
            self.limit(
                "link.long-anchor",
                label.chars().count(),
                "max",
                100,
                "characters",
            );
        }
        let Ok(url) = base.join(raw) else {
            self.report("link.invalid-href", raw);
            return;
        };
        if url.scheme() == "javascript" {
            self.report("link.javascript", &label);
            return;
        }
        if matches!(url.scheme(), "http" | "https") {
            let internal = url.host_str() == self.url.host_str()
                || crate::links::first_party(&url, self.first_party_domains);
            if !hidden && internal && textless && !label.is_empty() && el.value().name() == "a" {
                self.report("link.no-anchor-text", raw);
            }
            if token(attr(el, "rel"), "nofollow") {
                if internal {
                    self.report("link.internal-nofollow", &url);
                }
            } else if !internal {
                self.external += 1;
            } else if url[..url::Position::AfterQuery] != self.url[..url::Position::AfterQuery] {
                self.internal += 1;
            }
        }
        page.links.push(Link {
            url,
            kind: "a".into(),
            text: label,
        });
    }

    fn image(&mut self, el: ElementRef<'_>) {
        let src = ["src", "srcset"]
            .into_iter()
            .map(|key| attr(el, key))
            .find(|s| !s.is_empty())
            .unwrap_or("img");
        if attr(el, "title").is_empty() {
            self.report("image.missing-title", src);
        }
        let alt = normalize(attr(el, "alt"));
        if el.attr("alt").is_none() {
            self.report("image.missing-alt", src);
        } else if alt.is_empty() {
            if !matches!(attr(el, "role"), "none" | "presentation")
                && attr(el, "aria-hidden") != "true"
            {
                self.report("image.empty-alt", src);
            }
        } else {
            let length = alt.chars().count();
            let max = self.threshold("image.long-alt", "max", 100);
            if length > max {
                self.report(
                    "image.long-alt",
                    format!("{length} characters (max {max}) {src}"),
                );
            }
            let lower = alt.to_lowercase();
            if matches!(
                lower.as_str(),
                "image" | "photo" | "picture" | "graphic" | "img"
            ) || lower.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(
                    ext,
                    "jpg" | "jpeg" | "png" | "webp" | "gif" | "svg" | "avif"
                )
            }) {
                self.report("image.generic-alt", alt);
            }
        }
        if attr(el, "width").is_empty() || attr(el, "height").is_empty() {
            self.report("image.missing-dimensions", src);
        }
    }

    fn control(&mut self, el: ElementRef<'_>, ids: &Elements<'_>, labels: &HashSet<&str>) {
        let kind = attr(el, "type").to_ascii_lowercase();
        if el.value().name() == "input" && matches!(kind.as_str(), "hidden" | "submit" | "reset") {
            return;
        }
        if !control_name(el, ids).is_empty() {
            return;
        }
        let id = attr(el, "id");
        let wrapped = el.ancestors().filter_map(ElementRef::wrap).any(|p| {
            p.value().name() == "label" && p.attr("for").is_none() && !text(p, true).is_empty()
        });
        if wrapped || labels.contains(id) {
            return;
        }
        let rule = if el.value().name() == "button"
            || (el.value().name() == "input" && matches!(kind.as_str(), "button" | "image"))
        {
            "accessibility.empty-button"
        } else {
            "accessibility.unlabeled-control"
        };
        self.report(
            rule,
            format!("{} id={id} name={}", el.value().name(), attr(el, "name")),
        );
    }
}

fn valid_lang(lang: &str) -> bool {
    let mut parts = lang.split('-');
    let primary = parts.next().unwrap_or_default();
    let mut private = primary.eq_ignore_ascii_case("x");
    let mut needs_value = primary.len() == 1;
    if (!(2..=8).contains(&primary.len()) && !private && !primary.eq_ignore_ascii_case("i"))
        || !primary.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return false;
    }
    for s in parts {
        if !(1..=8).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
        if needs_value && !private && s.len() == 1 {
            return false;
        }
        needs_value = !private && s.len() == 1;
        private |= s.eq_ignore_ascii_case("x");
    }
    !needs_value
}

fn excludes_index(content: &str) -> bool {
    content
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .any(|s| s.eq_ignore_ascii_case("noindex") || s.eq_ignore_ascii_case("none"))
}

fn restricts_zoom(content: &str) -> bool {
    content
        .split([',', ';'])
        .filter_map(|s| s.split_once('='))
        .any(
            |(key, value)| match key.trim().to_ascii_lowercase().as_str() {
                "user-scalable" => value.trim().eq_ignore_ascii_case("no") || value.trim() == "0",
                "maximum-scale" => value.trim().parse::<f32>().is_ok_and(|n| n < 2.0),
                _ => false,
            },
        )
}

#[derive(Default)]
struct Headings {
    last: usize,
    counts: [usize; 2],
    present: [bool; 2],
    seen: HashSet<String>,
}

impl Headings {
    fn record(&mut self, audit: &mut Audit<'_>, page: &mut Page, el: ElementRef<'_>) {
        let tag = el.value().name();
        let level = usize::from(tag.as_bytes()[1] - b'0');
        let heading = text(el, true);
        if level == 1 && !heading.is_empty() && text(el, false).is_empty() {
            audit.report("h1.image-only", &heading)
        }
        if level > self.last + 1 {
            audit.report(
                "heading.skipped-level",
                format!("level {} to {tag}", self.last),
            );
        }
        self.last = level;
        if heading.is_empty() {
            audit.report("heading.empty", tag);
        } else if !self.seen.insert(heading.to_lowercase()) {
            audit.report("heading.repeated", &heading);
        }
        if level <= 2 {
            self.counts[level - 1] += 1;
            self.present[level - 1] |= !heading.is_empty();
            audit.limit(
                if level == 1 {
                    "h1.too-long"
                } else {
                    "h2.too-long"
                },
                heading.chars().count(),
                "max",
                70,
                "characters",
            );
            if level == 1 && page.h1.is_empty() {
                page.h1 = heading;
            }
        }
    }
}

// Traverse in document order without entering inert template contents.
fn elements(root: ElementRef<'_>) -> impl Iterator<Item = (ElementRef<'_>, bool)> {
    let hidden = root.attr("hidden").is_some();
    let mut stack = vec![(root.children(), hidden)];
    std::iter::once((root, hidden)).chain(std::iter::from_fn(move || {
        loop {
            let (children, parent_hidden) = stack.last_mut()?;
            let Some(node) = children.next() else {
                stack.pop();
                continue;
            };
            let Some(el) = ElementRef::wrap(node) else {
                continue;
            };
            let hidden = *parent_hidden || el.attr("hidden").is_some();
            if el.value().name() != "template" {
                stack.push((el.children(), hidden));
            }
            return Some((el, hidden));
        }
    }))
}

pub fn analyze(url: &Url, html: &Html, options: &Options) -> (Page, Vec<Finding>) {
    analyze_with_domains(url, html, options, &[])
}

pub(crate) fn analyze_with_domains(
    url: &Url,
    html: &Html,
    options: &Options,
    first_party_domains: &[String],
) -> (Page, Vec<Finding>) {
    static BODY: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("body").expect("valid body selector"));
    let mut page = Page::default();
    let mut audit = Audit {
        url,
        options,
        first_party_domains,
        findings: vec![],
        internal: 0,
        external: 0,
    };
    let root = html.root_element();
    let lang = attr(root, "lang");
    if lang.is_empty() {
        audit.report("lang.missing", "html");
    } else if !valid_lang(lang) {
        audit.report("lang.invalid", lang);
    }

    let mut ids = Elements::new();
    let mut labels = HashSet::new();
    let mut base = None;
    // Index forward references before inspecting links and controls.
    for (el, _) in elements(root) {
        let id = el.attr("id").unwrap_or_default();
        if !id.is_empty() {
            if ids.contains_key(id) {
                audit.report("accessibility.duplicate-id", id);
            } else {
                ids.insert(id, el);
            }
            page.ids.insert(id.to_owned());
        }
        match el.value().name() {
            "base" if base.is_none() && el.attr("href").is_some() => {
                base = Some(
                    url.join(attr(el, "href"))
                        .ok()
                        .filter(|u| !u.cannot_be_a_base())
                        .unwrap_or_else(|| url.clone()),
                );
            }
            "a" if !attr(el, "name").is_empty() => {
                page.ids.insert(attr(el, "name").into());
            }
            "label" if !attr(el, "for").is_empty() && !text(el, true).is_empty() => {
                labels.insert(attr(el, "for"));
            }
            _ => {}
        }
    }
    let base = base.as_ref().unwrap_or(url);
    let mut titles = vec![];
    let mut descriptions = vec![];
    let mut headings = Headings::default();
    let mut mains = 0;
    let mut first_main = None;
    for (el, hidden) in elements(root) {
        let tag = el.value().name();
        if !hidden && attr(el, "tabindex").parse::<i32>().is_ok_and(|n| n > 0) {
            audit.report("accessibility.positive-tabindex", tag);
        }
        if (tag == "main" || attr(el, "role") == "main") && !hidden {
            mains += 1;
            first_main.get_or_insert(el);
        }
        match tag {
            "title" if el.value().name.ns.as_ref() == "http://www.w3.org/1999/xhtml" => {
                let title = text(el, false);
                if !el
                    .parent()
                    .and_then(ElementRef::wrap)
                    .is_some_and(|p| p.value().name() == "head")
                {
                    audit.report("title.outside-head", &title);
                }
                titles.push(title);
            }
            "meta" => {
                let content = attr(el, "content");
                match attr(el, "name").to_ascii_lowercase().as_str() {
                    "description" => {
                        if !el
                            .parent()
                            .and_then(ElementRef::wrap)
                            .is_some_and(|p| p.value().name() == "head")
                        {
                            audit.report("description.outside-head", content);
                        }
                        descriptions.push(normalize(content));
                    }
                    "robots" | "googlebot" => page.noindex |= excludes_index(content),
                    "viewport" if restricts_zoom(content) => {
                        audit.report("accessibility.zoom-disabled", content)
                    }
                    _ => {}
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if !hidden => {
                headings.record(&mut audit, &mut page, el)
            }
            "a" | "area" => audit.navigation(&mut page, base, el, &ids, hidden),
            "link" => related(&mut page, base, el),
            "img" => {
                if !hidden {
                    audit.image(el);
                }
                add(&mut page, base, attr(el, "src"), "image", attr(el, "alt"));
                srcset(&mut page, base, el);
            }
            "source" => {
                srcset(&mut page, base, el);
                add(&mut page, base, attr(el, "src"), "media", "");
            }
            "video" | "audio" | "script" | "iframe" | "embed" | "track" => {
                if !hidden && tag == "iframe" && attr(el, "title").is_empty() {
                    audit.report("accessibility.iframe-title", attr(el, "src"));
                }
                if tag == "video" {
                    add(&mut page, base, attr(el, "poster"), "image", "");
                }
                add(&mut page, base, attr(el, "src"), tag, "");
            }
            "object" => add(&mut page, base, attr(el, "data"), "object", ""),
            "form" => add(&mut page, base, attr(el, "action"), "form", ""),
            "input" | "textarea" | "select" | "button" => {
                if tag == "input" && attr(el, "type").eq_ignore_ascii_case("image") {
                    add(&mut page, base, attr(el, "src"), "image", attr(el, "alt"));
                }
                if !hidden {
                    audit.control(el, &ids, &labels);
                }
            }
            _ => {}
        }
    }

    audit.metadata(&titles, "title", 30, 60);
    audit.metadata(&descriptions, "description", 70, 155);
    page.title = titles.into_iter().next().unwrap_or_default();
    page.description = descriptions.into_iter().next().unwrap_or_default();
    if !page.title.is_empty() && page.title.to_lowercase() == page.h1.to_lowercase() {
        audit.report("title.same-as-h1", &page.title);
    }
    for (i, tag) in ["h1", "h2"].into_iter().enumerate() {
        if !headings.present[i] {
            audit.report(&format!("{tag}.missing"), tag);
        }
        if headings.counts[i] > 1 {
            audit.report(&format!("{tag}.multiple"), headings.counts[i]);
        }
    }
    match mains {
        0 => audit.report("accessibility.missing-main", "main"),
        1 => {}
        _ => audit.report("accessibility.multiple-main", mains),
    }
    if audit.internal == 0 {
        audit.report("link.no-internal", "0 followed internal links");
    }
    audit.limit("link.high-internal", audit.internal, "max", 100, "links");
    audit.limit("link.high-external", audit.external, "max", 10, "links");

    let content = text(html.select(&BODY).next().unwrap_or(root), false);
    page.words = content.split_whitespace().count();
    if !content.is_empty() {
        // FNV-1a gives a repeatable fingerprint across crawl processes.
        page.content_hash = content.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
        if content.to_ascii_lowercase().contains("lorem ipsum") {
            audit.report("content.placeholder", "lorem ipsum");
        }
    }
    let main_words = first_main.map(|el| text(el, false).split_whitespace().count());
    audit.limit(
        "content.thin",
        main_words.unwrap_or(page.words),
        "min",
        200,
        if main_words.is_some() {
            "main words"
        } else {
            "body words"
        },
    );
    (page, audit.findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(html: &str, settings: &str) -> (Page, Vec<String>) {
        let url = Url::parse("https://example.org/dir/page").unwrap();
        let (page, findings) = analyze(
            &url,
            &Html::parse_document(html),
            &toml::from_str(settings).unwrap(),
        );
        for f in &findings {
            assert_eq!(f.url, url.as_str());
            assert!(f.severity.is_empty());
            assert!(RULES.iter().any(|r| r.id == f.rule), "{}", f.rule);
        }
        (page, findings.into_iter().map(|f| f.rule).collect())
    }

    #[test]
    fn url_attributes_preserve_non_ascii_spaces() {
        let (page, _) = run(
            r#"
            <link rel="canonical" href=" /café&nbsp; ">
            <a href=" /café&nbsp; ">Read</a>
            <img src=" /café&nbsp; " alt=" Café ">
        "#,
            "",
        );
        let canonical = page.canonical.unwrap();
        assert_eq!(canonical.path(), "/caf%C3%A9%C2%A0");
        assert_eq!(page.links.len(), 3);
        assert!(page.links.iter().all(|l| l.url == canonical));
    }

    #[test]
    fn resolves_explicit_markdown_alternates_and_keeps_language_metadata() {
        let (page, _) = run(
            r#"<base href="/guides/">
            <link rel="alternate" type="text/markdown" href="intro">
            <link rel="help ALTERNATE" type=" Text/MarkDown ; charset=utf-8" hreflang="fr-CA" href="fr?format=md#start">"#,
            "",
        );
        assert_eq!(page.links.len(), 2);
        assert_eq!(page.links[0].kind, "markdown-alternate");
        assert_eq!(
            page.links[0].url.as_str(),
            "https://example.org/guides/intro"
        );
        assert_eq!(page.links[1].kind, "markdown-alternate");
        assert_eq!(
            page.links[1].url.as_str(),
            "https://example.org/guides/fr?format=md#start"
        );
        assert_eq!(page.links[1].text, "fr-CA");
        assert_eq!(page.hreflang.len(), 1);
        assert_eq!(page.hreflang["fr-ca"], page.links[1].url);
    }

    #[test]
    fn requires_both_the_alternate_token_and_markdown_media_type() {
        let (page, _) = run(
            r#"<link rel="alternate" href="/readme.md">
            <link rel="alternate" type="text/markdown-extra" href="/other.md">
            <link rel="alternate" type="text/html" hreflang="de" href="/de">
            <link rel="not-alternate" type="text/markdown" href="/ignored">
            <link rel="alternate stylesheet" type="text/css" href="/style.css">"#,
            "",
        );
        assert_eq!(
            page.links
                .iter()
                .map(|l| l.kind.as_str())
                .collect::<Vec<_>>(),
            ["alternate", "alternate", "hreflang", "stylesheet"]
        );
        assert_eq!(page.hreflang["de"].path(), "/de");
    }

    #[test]
    fn extracts_metadata_and_resolves_resources_in_order() {
        let (p, _) = run(
            r##"<html lang="en-GB"><head>
            <title> A &amp; B </title><meta name="DESCRIPTION" content=" Two   words ">
            <meta name="robots" content="follow,NOINDEX"><base href="../root/">
            <link rel="Canonical" href="./home#top">
            <link rel="alternate" hreflang="fr-CA" href="/fr">
            <link rel="alternate StyleSheet" href="//example.org/site.css">
            <script src="app.js"></script></head>
            <body><h1 id="top">A <em>&amp;</em> B</h1><a name="old"></a>
            <a href="next#one"><img alt="Next" src="arrow.png"></a>
            <a href="#top">Up</a><img srcset="small.jpg 1x, large.jpg 2x">
            <svg><title>Icon</title></svg></body>"##,
            "",
        );
        assert_eq!(p.title, "A & B");
        assert_eq!(p.description, "Two words");
        assert_eq!(p.h1, p.title);
        assert!(p.noindex);
        assert_eq!(
            p.canonical.unwrap().as_str(),
            "https://example.org/root/home#top"
        );
        assert_eq!(p.hreflang["fr-ca"].as_str(), "https://example.org/fr");
        assert!(p.ids.contains("top") && p.ids.contains("old"));
        assert_eq!(
            p.links.iter().map(|l| l.kind.as_str()).collect::<Vec<_>>(),
            [
                "canonical",
                "hreflang",
                "stylesheet",
                "script",
                "a",
                "image",
                "a",
                "image",
                "image"
            ]
        );
        assert_eq!(p.links[4].text, "Next");
        assert_eq!(p.links[4].url.as_str(), "https://example.org/root/next#one");
        assert_eq!(p.links[6].url.as_str(), "https://example.org/root/#top");
        assert_eq!(p.links[8].url.path(), "/root/large.jpg");
    }

    #[test]
    fn body_links_remain_available_without_defining_graph_targets() {
        let (page, _) = run(
            r#"<body>
            <link rel="canonical" href="/other">
            <link rel="alternate" hreflang="fr" href="/fr">"#,
            "",
        );
        assert!(page.canonical.is_none());
        assert!(page.hreflang.is_empty());
        assert_eq!(page.links[0].kind, "canonical");
        assert_eq!(page.links[0].url.path(), "/other");
        assert_eq!(page.links[1].kind, "hreflang");
        assert_eq!(page.links[1].url.path(), "/fr");
    }

    #[test]
    fn non_web_targets_do_not_mask_the_first_valid_head_links() {
        let (page, _) = run(
            r#"<head>
            <link rel="canonical" href="mailto:editor@example.org">
            <link rel="alternate" hreflang="de" href="ftp://example.org/de">
            <link rel="canonical" href="/first">
            <link rel="canonical" href="/second">
            <link rel="alternate" hreflang="DE" href="http://example.org/de">
            <link rel="alternate" hreflang="de" href="/second-de">"#,
            "",
        );
        assert_eq!(page.canonical.unwrap().path(), "/first");
        assert_eq!(page.hreflang["de"].as_str(), "http://example.org/de");
        assert_eq!(page.links.len(), 6);
    }

    #[test]
    fn thin_content_uses_first_visible_landmark_or_falls_back_to_body() {
        let settings = r#"["content.thin"]
            min = 2"#;
        let (page, rules) = run(
            r#"<template><main>Template text</main></template>
            <main hidden>Hidden text</main>
            <div hidden><main>Nested text</main></div>
            <div role="main">Short</div><main>More words</main>"#,
            settings,
        );
        assert_eq!(page.words, 3);
        assert!(rules.iter().any(|r| r == "content.thin"));
        assert!(rules.iter().any(|r| r == "accessibility.multiple-main"));

        let (_, rules) = run("<main></main><p>Enough words</p>", settings);
        assert!(rules.iter().any(|r| r == "content.thin"));

        let (_, rules) = run(
            "<div hidden><main>Short</main></div><p>Enough words</p>",
            settings,
        );
        assert!(!rules.iter().any(|r| r == "content.thin"));
        assert!(rules.iter().any(|r| r == "accessibility.missing-main"));
    }

    #[test]
    fn ignores_inert_markup_and_normalizes_body_text() {
        let (p, rules) = run(
            r#"<template><base href="/wrong/"><meta name="robots" content="none">
            <a href="bad" id="bad">Hidden</a><h1>Wrong</h1></template>
            <div hidden><h1>Hidden</h1><input></div>
            <h1>Hel<em>lo</em></h1><p>two<br>three</p><script>more</script>
            <style>p {color:red}</style><a href="next">four</a>"#,
            "",
        );
        assert!(!p.noindex);
        assert!(!p.ids.contains("bad"));
        assert_eq!(p.links.len(), 1);
        assert_eq!(p.links[0].url.path(), "/dir/next");
        assert_eq!(p.h1, "Hello");
        assert_eq!(p.words, 4);
        assert!(
            !rules
                .iter()
                .any(|r| r == "accessibility.unlabeled-control" || r == "h1.multiple")
        );
        assert_ne!(p.content_hash, 0);
        assert_eq!(
            p.content_hash,
            run("Hello  two three four", "").0.content_hash
        );
        assert_ne!(
            p.content_hash,
            run("Hello two three five", "").0.content_hash
        );
    }

    #[test]
    fn applies_inclusive_thresholds_in_unicode_characters_and_words() {
        let html = format!(
            "<title>{}</title><meta name=description content='{}'><main><h1>{}</h1><h2>Examples</h2></main>",
            "é".repeat(60),
            "d".repeat(70),
            "a".repeat(70)
        );
        let (_, rules) = run(&html, "");
        assert!(!rules.iter().any(|r| r.contains("too-")));
        let (_, rules) = run(
            &html,
            r#"
            ["title.too-long"]
            max=59
            ["description.too-short"]
            min=71
            ["h1.too-long"]
            max=69
            ["content.thin"]
            min=2
        "#,
        );
        for rule in ["title.too-long", "description.too-short", "h1.too-long"] {
            assert!(rules.iter().any(|r| r == rule));
        }
        assert!(!rules.iter().any(|r| r == "content.thin"));
    }

    #[test]
    fn checks_default_cutoffs_and_first_headings() {
        for (tag, rule, limit, below) in [
            ("title", "title.too-short", 30, true),
            ("title", "title.too-long", 60, false),
            ("meta", "description.too-short", 70, true),
            ("meta", "description.too-long", 155, false),
            ("h1", "h1.too-long", 70, false),
            ("h2", "h2.too-long", 70, false),
            ("p", "content.thin", 200, true),
        ] {
            for count in [limit - 1, limit, limit + 1] {
                let html = match tag {
                    "meta" => format!("<meta name=description content='{}'>", "é".repeat(count)),
                    "p" => format!("<p>{}</p>", "word ".repeat(count)),
                    _ => format!("<{tag}>{}</{tag}>", "é".repeat(count)),
                };
                let fires = if below { count < limit } else { count > limit };
                assert_eq!(
                    run(&html, "").1.iter().any(|r| r == rule),
                    fires,
                    "{rule} at {count}"
                );
                let key = if below { "min" } else { "max" };
                let settings = format!("[\"{rule}\"]\n{key}={count}");
                assert!(!run(&html, &settings).1.iter().any(|r| r == rule));
            }
        }
    }

    fn evidence<'a>(findings: &'a [Finding], rule: &str) -> Vec<&'a str> {
        findings
            .iter()
            .filter(|f| f.rule == rule)
            .map(|f| f.evidence.as_str())
            .collect()
    }

    #[test]
    fn checks_visible_wording_once_and_preserves_accessible_names() {
        let html = Html::parse_document(
            r#"
            <a href="/one" aria-label="Read the guide"><b>Here</b></a>
            <a href="/two" aria-labelledby="label">Click here!</a>
            <span id="label">Open the handbook</span>
            <a href="/three" aria-label="More">Learn more</a>
            <a href="/four" aria-label="Details">Full schedule</a>
            <a href="/five">Here<img alt="Open the guide"></a>
            <div hidden><a href="/hidden" aria-label="Menu">Here</a></div>
            <a href="/six">Here<span hidden> extra</span> today</a>"#,
        );
        let url = Url::parse("https://example.org").unwrap();
        let (page, findings) = analyze(&url, &html, &Options::new());
        assert_eq!(page.links[0].text, "Read the guide");
        assert_eq!(page.links[1].text, "Open the handbook");
        assert_eq!(
            evidence(&findings, "link.generic-anchor"),
            [
                "Here (/one)",
                "Click here! (/two)",
                "Learn more (/three)",
                "Details (/four)",
                "Here (/five)"
            ]
        );
    }

    #[test]
    fn flags_only_named_internal_anchors_without_text_or_image_alternatives() {
        let html = Html::parse_document(
            r#"
            <a href="/menu" aria-label="Menu"><svg></svg></a>
            <a href="http://example.org/help" aria-labelledby="label"><img alt=" "></a>
            <span id="label">Help</span>
            <a href="next" title="Next"><span hidden>hidden</span></a>
            <a href="/logo" aria-labelledby="logo"></a><img id="logo" alt="Home">
            <a hidden href="/hidden" aria-label="Menu"></a>
            <a href="/unnamed"><img></a>
            <a href="/picture" aria-label="Photo"><img alt="River"></a>
            <a href="/icon" title="Reports"><span aria-hidden="true">Reports</span></a>
            <a href="https://other.example/" title="External"></a>
            <a href="mailto:help@example.org" title="Email"></a>
            <area href="/map" title="Map">"#,
        );
        let url = Url::parse("https://example.org").unwrap();
        let (_, findings) = analyze(&url, &html, &Options::new());
        assert_eq!(
            evidence(&findings, "link.no-anchor-text"),
            ["/menu", "http://example.org/help", "next", "/logo"]
        );
        assert_eq!(evidence(&findings, "link.empty-anchor"), ["/unnamed"]);
    }

    #[test]
    fn identifies_missing_image_titles_and_long_alternatives_by_source() {
        let html = Html::parse_document(
            r#"
            <img src="one.png" srcset="other.png 2x" alt="café">
            <img srcset="two.png 2x" alt="five!" title="  ">
            <img src="three.png" alt="abc" title="Photo"><img alt="">"#,
        );
        let url = Url::parse("https://example.org").unwrap();
        let (_, findings) = analyze(
            &url,
            &html,
            &toml::from_str(
                r#"["image.long-alt"]
            max=3"#,
            )
            .unwrap(),
        );
        assert_eq!(
            evidence(&findings, "image.missing-title"),
            ["one.png", "two.png 2x", "img"]
        );
        assert_eq!(
            evidence(&findings, "image.long-alt"),
            [
                "4 characters (max 3) one.png",
                "5 characters (max 3) two.png 2x"
            ]
        );
    }

    #[test]
    fn image_only_links_require_a_name() {
        let (page, rules) = run(
            r#"<a href="/one"><img src="/one.png"></a>
            <a href="/two"><img src="/two.png" alt="Two"></a>"#,
            "",
        );
        assert_eq!(page.links[0].text, "");
        assert_eq!(page.links[2].text, "Two");
        assert_eq!(
            rules.iter().filter(|r| *r == "link.empty-anchor").count(),
            1
        );
        assert_eq!(
            rules.iter().filter(|r| *r == "image.missing-alt").count(),
            1
        );
    }

    #[test]
    fn distinguishes_accessible_names_from_control_values() {
        let (p, rules) = run(
            r#"<input id="field"><label for="field">Query</label>
            <label><select><option>One</option></select></label>
            <label><textarea>Value</textarea></label><input type="hidden">
            <button><span aria-hidden="true">×</span></button>
            <button aria-label="Close"></button>
            <a href="/" aria-labelledby="later"></a><span id="later">Home</span>"#,
            "",
        );
        assert_eq!(p.links[0].text, "Home");
        assert_eq!(
            rules
                .iter()
                .filter(|r| *r == "accessibility.unlabeled-control")
                .count(),
            2
        );
        assert_eq!(
            rules
                .iter()
                .filter(|r| *r == "accessibility.empty-button")
                .count(),
            1
        );
    }

    #[test]
    fn reports_on_page_quality_without_assigning_severities() {
        let (_, rules) = run(
            r#"<html lang="en-x"><title></title><title>Another</title>
            <meta name=description><meta name=description content=other>
            <meta name=viewport content="width=device-width, user-scalable=no">
            <h1 id="same">Title</h1><h3></h3><h1 id="same">Title</h1>
            <a href="javascript:void(0)">Click here</a><a href=""></a>
            <a href="/next" rel="NOFOLLOW">Next</a>
            <img src="one"><img src="two" alt=""><img alt="picture.png">
            <iframe src="/frame"></iframe><p>Lorem ipsum</p>"#,
            "",
        );
        for rule in [
            "title.missing",
            "title.multiple",
            "description.missing",
            "description.multiple",
            "heading.empty",
            "heading.skipped-level",
            "heading.repeated",
            "h1.multiple",
            "h2.missing",
            "link.javascript",
            "link.empty-href",
            "link.empty-anchor",
            "link.generic-anchor",
            "link.internal-nofollow",
            "image.missing-alt",
            "image.empty-alt",
            "image.generic-alt",
            "lang.invalid",
            "content.placeholder",
            "accessibility.duplicate-id",
            "accessibility.zoom-disabled",
            "accessibility.iframe-title",
        ] {
            assert!(rules.iter().any(|r| r == rule), "{rule}");
        }
    }
}
