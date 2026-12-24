use crate::{Finding, Link, Options, Rule, Site, http};
use pulldown_cmark::{Parser, html};
use scraper::{ElementRef, Html};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

pub const RULES: &[Rule] = &[
    Rule::new(
        "markdown.alternate-broken",
        "error",
        "Advertised Markdown export returned an HTTP error",
    ),
    Rule::new(
        "markdown.alternate-format",
        "error",
        "Advertised Markdown export returned a different format",
    ),
    Rule::new(
        "markdown.canonical-mismatch",
        "info",
        "Markdown export and its referring HTML page declare different canonical URLs",
    )
    .optional(),
    Rule::new(
        "markdown.html-fallback",
        "error",
        "Markdown endpoint returned an HTML document",
    ),
    Rule::new(
        "markdown.empty",
        "error",
        "Markdown contains no readable content",
    ),
    Rule::new(
        "markdown.boilerplate",
        "warn",
        "Only a title, placeholder or access prompt was found",
    ),
    Rule::new(
        "markdown.encoding",
        "warn",
        "Markdown contains replacement or NUL characters",
    ),
    Rule::new("markdown.title", "warn", "Expected a single nonempty H1"),
    Rule::new(
        "markdown.heading",
        "warn",
        "Empty heading or skipped heading level",
    ),
    Rule::new(
        "markdown.title-mismatch",
        "warn",
        "Markdown title differs from the HTML sibling",
    ),
    Rule::new(
        "markdown.llms-broken",
        "error",
        "An index destination returned an error",
    ),
    Rule::new(
        "markdown.llms-stale",
        "warn",
        "An index destination redirects",
    ),
];

pub(crate) fn compatible(response: &crate::Response) -> bool {
    let mime = http::media_type(response);
    mime.is_empty() || mime.eq_ignore_ascii_case("text/plain") || http::is_markdown(response)
}

pub(crate) fn check_alternates(
    targets: &BTreeMap<Url, BTreeSet<Url>>,
    site: &Site,
    documents: &BTreeMap<Url, String>,
    max_redirects: u8,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (target, sources) in targets {
        let mut current = target.clone();
        for _ in 0..=max_redirects {
            let Some(response) = site.responses.get(&current) else {
                break;
            };
            if !response.markdown_requested || response.error.is_some() {
                break;
            }
            let status = response.status;
            let (rule, detail) = match status {
                status if http::is_redirect(status) => {
                    let Some(next) = http::location(response) else {
                        break;
                    };
                    if !http::safe(next) || next.origin() != target.origin() {
                        break;
                    }
                    current = next.clone();
                    current.set_fragment(None);
                    continue;
                }
                401 | 403 | 408 | 429 => break,
                400..=599 => ("markdown.alternate-broken", format!("HTTP {status}")),
                200 if !compatible(response) => (
                    "markdown.alternate-format",
                    format!("HTTP 200 {}", http::media_type(response)),
                ),
                200 if documents
                    .get(&current)
                    .is_some_and(|body| fallback(body.trim_start_matches('\u{feff}'))) =>
                {
                    ("markdown.alternate-format", "HTTP 200 HTML document".into())
                }
                _ => break,
            };
            let evidence = if &current == target {
                format!("{target} ({detail})")
            } else {
                format!("{target} → {current} ({detail})")
            };
            findings.extend(
                sources
                    .iter()
                    .map(|source| Finding::new(source, rule, &evidence)),
            );
            break;
        }
    }
    findings
}

fn mapped(source: &Url, target: &Url, production: Option<&Url>) -> Url {
    if production.is_some_and(|p| p.origin() == target.origin()) {
        let mut url = source.clone();
        url.set_path(target.path());
        url.set_query(target.query());
        url.set_fragment(target.fragment());
        url
    } else {
        target.clone()
    }
}

pub(crate) fn check_canonicals(
    site: &Site,
    documents: &BTreeMap<Url, String>,
    production: Option<&Url>,
) -> Vec<Finding> {
    use crate::meta::header_canonical;

    let mut findings = Vec::new();
    for (source, response) in &site.responses {
        let Some(page) = &response.page else { continue };
        if response.status != 200 || response.error.is_some() {
            continue;
        }
        let map = |url: &Url| mapped(source, url, production);
        let targets: BTreeSet<_> = page
            .links
            .iter()
            .filter(|l| l.kind == "markdown-alternate" && http::safe(&l.url))
            .map(|l| {
                let mut target = map(&l.url);
                target.set_fragment(None);
                target
            })
            .filter(|u| u != source && u.origin() == source.origin())
            .collect();
        if targets.is_empty() {
            continue;
        }

        let Ok(header) = header_canonical(source, response) else {
            continue;
        };
        let Some(canonical) = page.canonical.as_ref().or(header.as_ref()) else {
            continue;
        };
        let expected = map(canonical);
        if !http::safe(canonical)
            || canonical.fragment().is_some()
            || header.as_ref().is_some_and(|u| map(u) != expected)
            || page
                .links
                .iter()
                .any(|l| l.kind == "canonical" && (!http::safe(&l.url) || map(&l.url) != expected))
        {
            continue;
        }
        for target in targets {
            let (Some(export), Some(body)) = (site.responses.get(&target), documents.get(&target))
            else {
                continue;
            };
            let body = body.trim_start_matches('\u{feff}');
            if export.status != 200
                || export.error.is_some()
                || !compatible(export)
                || body.trim().is_empty()
                || fallback(body)
            {
                continue;
            }
            if let Ok(Some(declared)) = header_canonical(&target, export)
                && map(&declared) != expected
            {
                findings.push(Finding::new(
                    source,
                    "markdown.canonical-mismatch",
                    format!("{target} declares {declared}, HTML declares {canonical}"),
                ));
            }
        }
    }
    findings
}

fn index(url: &Url) -> bool {
    url.path().ends_with("/llms.txt")
}

fn fallback(body: &str) -> bool {
    fn first_line(body: &str) -> &str {
        let trimmed = body.trim_start();
        let indent = body[..body.len() - trimmed.len()]
            .rsplit(['\n', '\r'])
            .next()
            .unwrap_or_default();
        if indent.contains('\t') || indent.len() >= 4 {
            ""
        } else {
            trimmed
        }
    }
    let mut start = first_line(body);
    while let Some((_, rest)) = start.strip_prefix("<!--").and_then(|s| s.split_once("-->")) {
        start = first_line(rest);
    }
    ["<!doctype html", "<html", "<head", "<body"]
        .iter()
        .any(|prefix| {
            start
                .get(..prefix.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
                && start[prefix.len()..].starts_with(['>', ' ', '\t', '\r', '\n'])
        })
}

pub(super) fn render(body: &str) -> Html {
    use pulldown_cmark::Options as Md;
    let mut output = String::new();
    let flags = Md::ENABLE_TABLES
        | Md::ENABLE_STRIKETHROUGH
        | Md::ENABLE_HEADING_ATTRIBUTES
        | Md::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Md::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS;
    html::push_html(&mut output, Parser::new_ext(body, flags));
    let mut doc = Html::parse_fragment(&output);
    // Exclude inert content from both element traversal and inline label text.
    let templates: Vec<_> = elements(&doc)
        .filter(|el| el.value().name() == "template")
        .map(|el| el.id())
        .collect();
    for id in templates {
        if let Some(mut node) = doc.tree.get_mut(id) {
            node.detach();
        }
    }
    doc
}

fn elements(doc: &Html) -> impl Iterator<Item = ElementRef<'_>> {
    doc.tree.root().descendants().filter_map(ElementRef::wrap)
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// Keep invalid declarations so GEO can distinguish them from ordinary paragraphs.
pub(super) fn base_urls(doc: &Html) -> impl Iterator<Item = Option<Url>> + '_ {
    doc.root_element()
        .child_elements()
        .take_while(|el| el.value().name() != "h2")
        .filter(|el| el.value().name() == "p")
        .filter_map(|el| {
            let first = el.first_child()?.value().as_text()?;
            let raw = first
                .lines()
                .next()?
                .trim()
                .strip_prefix("Base URL:")?
                .trim();
            let parsed = Url::parse(raw).ok().filter(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.has_host()
                    && !raw.contains(char::is_whitespace)
            });
            Some(parsed.map(|mut url| {
                if !url.path().ends_with('/') {
                    url.set_path(&format!("{}/", url.path()));
                }
                url
            }))
        })
}

fn destinations(url: &Url, doc: &Html) -> Vec<Link> {
    let base = if index(url) {
        base_urls(doc).flatten().next()
    } else {
        None
    };
    let base = base.as_ref().unwrap_or(url);
    elements(doc)
        .filter_map(|el| {
            let (href, label) = match el.value().name() {
                "a" => (el.attr("href")?, text(el)),
                "img" => (
                    el.attr("src")?,
                    el.attr("alt").unwrap_or_default().to_owned(),
                ),
                _ => return None,
            };
            if href.trim_ascii().is_empty() {
                return None;
            }
            let url = base.join(href).ok()?;
            matches!(url.scheme(), "http" | "https").then(|| Link {
                url,
                kind: "markdown".into(),
                text: label,
            })
        })
        .collect()
}

pub fn links(url: &Url, body: &str) -> Vec<Link> {
    let body = body.trim_start_matches('\u{feff}');
    if fallback(body) {
        return vec![];
    }
    destinations(url, &render(body))
}

fn normalized(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn sibling(url: &Url, site: &Site, title: &str) -> Option<String> {
    let path = url
        .path()
        .strip_suffix(".md")
        .or_else(|| url.path().strip_suffix(".markdown"))?;
    let mut candidate = url.clone();
    candidate.set_fragment(None);
    let mut paths = Vec::new();
    if let Some(dir) = path.strip_suffix("/index") {
        paths.push(format!("{dir}/"));
    }
    paths.extend([path.to_owned(), format!("{path}.html"), format!("{path}/")]);
    for path in paths {
        candidate.set_path(&path);
        let Some(response) = site.responses.get(&candidate) else {
            continue;
        };
        let Some(page) = response
            .page
            .as_ref()
            .filter(|_| (200..300).contains(&response.status))
        else {
            continue;
        };
        let labels = [page.h1.trim(), page.title.trim()];
        let Some(label) = labels.iter().find(|s| !s.is_empty()) else {
            continue;
        };
        if labels.iter().any(|s| normalized(s) == normalized(title)) {
            return None;
        }
        return Some(format!("{candidate}: {label} vs {title}"));
    }
    None
}

fn check_index(
    url: &Url,
    doc: &Html,
    site: &Site,
    production: Option<&Url>,
    out: &mut Vec<Finding>,
) {
    let mut seen = BTreeSet::new();
    for link in destinations(url, doc) {
        let mut key = mapped(url, &link.url, production);
        key.set_fragment(None);
        if !seen.insert(key.clone()) {
            continue;
        }
        let Some(response) = site.responses.get(&key) else {
            continue;
        };
        let rule = match response.status {
            status if http::is_redirect(status) => "markdown.llms-stale",
            400..=599 => "markdown.llms-broken",
            0 if response.error.is_some() => "markdown.llms-broken",
            _ => continue,
        };
        out.push(Finding::new(
            url,
            rule,
            format!("{} HTTP {}", link.url, response.status),
        ));
    }
}

pub fn analyze(
    url: &Url,
    body: &str,
    site: &Site,
    _options: &Options,
    production: Option<&Url>,
) -> Vec<Finding> {
    let root_index = url.path() == "/llms.txt" && url.query().is_none();
    let body = body.trim_start_matches('\u{feff}');
    let mut out = Vec::new();
    if fallback(body) {
        if !root_index {
            out.push(Finding::new(url, "markdown.html-fallback", "HTML document"))
        }
        return out;
    }
    if body.contains(['\0', '\u{fffd}']) {
        out.push(Finding::new(
            url,
            "markdown.encoding",
            "NUL or Unicode replacement character",
        ));
    }
    let doc = render(body);
    if index(url) {
        check_index(url, &doc, site, production, &mut out);
    }
    let visible = doc
        .tree
        .root()
        .descendants()
        .filter_map(|node| {
            let value: &str = match node.value() {
                scraper::Node::Text(value) => value.as_ref(),
                scraper::Node::Element(el) if el.name() == "img" => el.attr("alt")?,
                _ => return None,
            };
            (!node
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|el| matches!(el.value().name(), "script" | "style")))
            .then_some(value)
        })
        .collect::<Vec<&str>>()
        .join("");
    let visible = normalized(&visible);
    if visible.is_empty() {
        if !root_index || !body.trim().is_empty() {
            out.push(Finding::new(url, "markdown.empty", "No readable text"));
        }
        return out;
    }
    let mut titles = Vec::new();
    let mut previous = 0;
    for el in elements(&doc) {
        let level = match el.value().name() {
            "h1" => 1,
            "h2" => 2,
            "h3" => 3,
            "h4" => 4,
            "h5" => 5,
            "h6" => 6,
            _ => continue,
        };
        let heading = text(el);
        if (heading.is_empty() && level != 1)
            || (!index(url) && previous > 0 && level > previous + 1)
        {
            out.push(Finding::new(
                url,
                "markdown.heading",
                format!("H{previous} to H{level}: {heading}"),
            ));
        }
        previous = level;
        if level == 1 {
            titles.push(heading)
        }
    }
    let title = titles.first().map(String::as_str).unwrap_or_default();
    if !root_index && (titles.len() != 1 || title.is_empty()) {
        out.push(Finding::new(
            url,
            "markdown.title",
            format!("{} H1 headings, first: {title}", titles.len()),
        ));
    }
    if !index(url)
        && titles.len() == 1
        && !title.is_empty()
        && let Some(diff) = sibling(url, site, title)
    {
        out.push(Finding::new(url, "markdown.title-mismatch", diff));
    }
    let rest = visible
        .strip_prefix(&normalized(title))
        .unwrap_or(&visible)
        .trim();
    if (!index(url) && rest.is_empty())
        || matches!(
            rest.trim_end_matches(['.', '!']),
            "loading"
                | "coming soon"
                | "under construction"
                | "please enable javascript"
                | "enable javascript to continue"
                | "access denied"
                | "page not found"
                | "404 not found"
                | "just a moment"
                | "sign in to continue"
        )
    {
        out.push(Finding::new(
            url,
            "markdown.boilerplate",
            "No substantive body or placeholder text",
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Page, Response};

    fn page(path: &str) -> Url {
        Url::parse("https://example.org/")
            .unwrap()
            .join(path)
            .unwrap()
    }
    fn rules(path: &str, body: &str) -> Vec<String> {
        analyze(&page(path), body, &Site::default(), &Options::new(), None)
            .into_iter()
            .map(|f| f.rule)
            .collect()
    }

    #[test]
    fn ignores_template_links_images_headings_and_label_text() {
        let body = r#"# Docs

<template><h1>Example</h1><a href="/gone">Hidden</a><img src="/gone.png"></template>

<a href="/guide">Guide<template>Hidden</template></a>"#;
        let url = page("docs/llms.txt");
        let found = links(&url, body);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, page("guide"));
        assert_eq!(found[0].text, "Guide");
        let mut site = Site::default();
        site.responses.insert(
            page("gone"),
            Response {
                status: 404,
                ..Default::default()
            },
        );
        assert!(analyze(&url, body, &site, &Options::new(), None).is_empty());
    }

    #[test]
    fn index_base_uses_only_the_first_line_of_an_intro_paragraph() {
        let body = "# Docs\n\nBase URL: https://example.org/docs\nFollow intro...\n\n## Files\n\n- [Guide](guide.md)";
        for path in ["llms.txt", "nested/llms.txt"] {
            let found = links(&page(path), body);
            assert_eq!(found[0].url, page("docs/guide.md"));
        }
    }

    #[test]
    fn nested_index_resolves_base_and_checks_recorded_outcomes() {
        let url = page("docs/llms.txt");
        let body = "\u{feff}# Docs\n\nBase URL: https://prod.example.org/v1\n\n## Guides\n\n- [**Old**][ref]\n- [Gone](gone.md?q=1#x)\n- [Other](other.md)\n\n[ref]: old.md#intro\n\n`[code](skip)`";
        let links = links(&url, body);
        assert_eq!(links.len(), 3);
        assert_eq!(
            links[0].url.as_str(),
            "https://prod.example.org/v1/old.md#intro"
        );
        assert_eq!(links[0].text, "Old");
        let mut site = Site::default();
        for (path, status) in [("v1/old.md", 301), ("v1/gone.md?q=1", 404)] {
            site.responses.insert(
                page(path),
                Response {
                    status,
                    ..Default::default()
                },
            );
        }
        let production = Url::parse("https://prod.example.org/").unwrap();
        let found = analyze(&url, body, &site, &Options::new(), Some(&production));
        assert_eq!(
            found.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>(),
            ["markdown.llms-stale", "markdown.llms-broken"]
        );
    }

    #[test]
    fn separates_root_checks_and_ignores_code_examples() {
        assert!(rules("llms.txt", "<html>oops").is_empty());
        assert!(rules("llms.txt", "").is_empty());
        assert_eq!(
            rules("sub/llms.txt", "<!--proxy-->\n<HTML lang=en>"),
            ["markdown.html-fallback"]
        );
        assert_eq!(rules("doc.md", "<!--hidden-->"), ["markdown.empty"]);
        assert_eq!(
            rules("doc.md", "# Status\n\nComing soon."),
            ["markdown.boilerplate"]
        );
        assert_eq!(
            rules("doc.md", "# One\n### Three\n# Two"),
            ["markdown.heading", "markdown.title"]
        );
        assert!(rules("doc.md", "# Examples\n\n```html\n<html>\n```").is_empty());
        assert_eq!(
            links(&page("a.md"), "![alt](img.svg#i)\n\n```\n[skip](bad)\n```").len(),
            1
        );
    }

    #[test]
    fn preserves_indented_examples_and_image_descriptions() {
        let body = "    <html>\n\n# Diagram\n\n![Architecture](diagram.svg)";
        assert!(rules("doc.md", body).is_empty());
        assert_eq!(links(&page("doc.md"), body).len(), 1);
        assert!(rules("doc.md", "# Diagram\n\n![Architecture](diagram.svg)").is_empty());
    }

    fn pair(html: &str, header: &str) -> Site {
        let source = page("alias");
        let (parsed, _) =
            crate::page::analyze(&source, &Html::parse_document(html), &Options::new());
        let mut site = Site::default();
        site.responses.insert(
            source,
            Response {
                status: 200,
                page: Some(parsed),
                ..Response::default()
            },
        );
        site.responses.insert(
            page("guide.md?q=1"),
            Response {
                status: 200,
                headers: BTreeMap::from([
                    ("link".into(), header.into()),
                    ("content-type".into(), "text/markdown".into()),
                ]),
                ..Response::default()
            },
        );
        site
    }

    const GUIDE: &str = r#"<link rel="canonical" href="/guide/">
        <link rel="alternate" type="text/markdown" href="/guide.md?q=1#intro">"#;

    #[test]
    fn canonical_comparison_uses_captured_exports_and_declared_html_aliases() {
        let docs = BTreeMap::from([(page("guide.md?q=1"), "# Guide".into())]);
        let site = pair(GUIDE, r#"<guide/>; rel="Canonical""#);
        assert!(check_canonicals(&site, &docs, None).is_empty());

        let html =
            format!(r#"{GUIDE}<link rel="alternate" type="text/markdown" href="/guide.md?q=1">"#)
                .replace("/guide.md", "https://live.test/guide.md");
        let site = pair(
            &html,
            r#"</other,a>; title="Doc, page"; rel="canonical", </fr>; rel=alternate"#,
        );
        let production = page("https://live.test/");
        let findings = check_canonicals(&site, &docs, Some(&production));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "markdown.canonical-mismatch");
        assert_eq!(findings[0].url, page("alias").as_str());
        assert!(findings[0].evidence.contains("/other,a"));
        assert!(findings[0].evidence.contains("/guide/"));

        let site = pair(&html, "<https://live.test/guide/>; rel=canonical");
        assert!(check_canonicals(&site, &docs, Some(&production)).is_empty());
    }

    #[test]
    fn canonical_comparison_requires_unambiguous_evidence() {
        let docs = BTreeMap::from([(page("guide.md?q=1"), "# Guide".into())]);
        for header in [
            "",
            "</other>; rel=alternate",
            "</other>; rel=canonical, </x>; rel=canonical",
            "</other>; rel=canonical; rel=canonical",
            r#"</other>; rel=""canonical"""#,
            r#"</other>; rel=canonical; title="a"b""#,
            "<bad%XX>; rel=canonical",
            "</other>; rel=\"canonical",
            "</other>; rel=canonical; anchor=\"/x\"",
            "<https://user@example.org/>; rel=canonical",
            "<bad path>; rel=canonical",
            "<javascript:void(0)>; rel=canonical",
        ] {
            assert!(
                check_canonicals(&pair(GUIDE, header), &docs, None).is_empty(),
                "{header}"
            );
        }
        let header = "</other>; rel=canonical";
        for html in [
            GUIDE.replace("canonical", "help"),
            GUIDE.replace("text/markdown", "text/plain"),
            format!("{GUIDE}<link rel=canonical href='/second'>"),
        ] {
            assert!(check_canonicals(&pair(&html, header), &docs, None).is_empty());
        }
        let mut site = pair(&GUIDE.replace("canonical", "help"), header);
        site.responses
            .get_mut(&page("alias"))
            .unwrap()
            .headers
            .insert("link".into(), "</guide/>; rel=canonical".into());
        assert_eq!(check_canonicals(&site, &docs, None).len(), 1);

        let mut site = pair(GUIDE, header);
        let export = page("guide.md?q=1");
        site.responses.get_mut(&export).unwrap().status = 404;
        assert!(check_canonicals(&site, &docs, None).is_empty());
        site.responses.get_mut(&export).unwrap().status = 200;
        site.responses.get_mut(&export).unwrap().error = Some("truncated".into());
        assert!(check_canonicals(&site, &docs, None).is_empty());
        site.responses.get_mut(&export).unwrap().error = None;
        assert!(check_canonicals(&site, &BTreeMap::new(), None).is_empty());
        let fallback = BTreeMap::from([(page("guide.md?q=1"), "<html>error".into())]);
        assert!(check_canonicals(&site, &fallback, None).is_empty());
        site.responses
            .get_mut(&page("alias"))
            .unwrap()
            .headers
            .insert("link".into(), "</second>; rel=canonical".into());
        assert!(check_canonicals(&site, &docs, None).is_empty());
    }

    #[test]
    fn compares_sibling_titles() {
        let mut site = Site::default();
        site.responses.insert(
            page("guide/"),
            Response {
                status: 200,
                page: Some(Page {
                    h1: "User Guide".into(),
                    title: "User Guide | Docs".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let check = |body| analyze(&page("guide/index.md"), body, &site, &Options::new(), None);
        assert!(check("# User *guide*\n\nSteps here.").is_empty());
        assert_eq!(
            check("# Different\n\nSteps here.")[0].rule,
            "markdown.title-mismatch"
        );
    }
}
