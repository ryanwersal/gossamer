use crate::{Finding, Options, Response, Rule};
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;
use std::sync::LazyLock;
use toml::value::Datetime;
use url::Url;

pub const RULES: &[Rule] = &[
    Rule::new(
        "answers.snippet-blocked",
        "warn",
        "Google Search text snippets are explicitly disabled",
    ),
    Rule::new(
        "answers.excluded-content",
        "info",
        "Main content text is excluded from snippets",
    ),
    Rule::new(
        "answers.article-shell",
        "warn",
        "Article has scripts but no body text in supplied HTML",
    ),
    Rule::new(
        "answers.empty-answer",
        "warn",
        "A marked question or answer has no answer content",
    ),
    Rule::new(
        "answers.section-links",
        "info",
        "Question headings lack fragment targets",
    ),
    Rule::new(
        "answers.date-order",
        "warn",
        "Article modification precedes publication",
    ),
    Rule::new(
        "answers.author-identity",
        "info",
        "Declared article author has no usable identity",
    ),
];

fn restriction(value: &str, header: bool) -> Option<&'static str> {
    let lower = value.to_ascii_lowercase();
    let mut applies = true;
    for part in lower.split(',') {
        let mut directive = part.trim();
        if header
            && let Some((name, rest)) = directive.split_once(':')
            && !matches!(
                name.trim(),
                "max-snippet" | "max-image-preview" | "max-video-preview" | "unavailable_after"
            )
            && (name.trim() == "*" || name.trim().starts_with(|c: char| c.is_ascii_alphabetic()))
            && !name.trim().contains(char::is_whitespace)
        {
            applies = matches!(name.trim(), "googlebot" | "*");
            directive = rest.trim();
        }
        if !applies {
            continue;
        }
        if directive
            .split_ascii_whitespace()
            .any(|token| token == "nosnippet")
        {
            return Some("nosnippet");
        }
        static ZERO: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?:^|\s)max-snippet\s*:\s*0+(?:\s|$)")
                .expect("valid snippet pattern")
        });
        if ZERO.is_match(directive) {
            return Some("max-snippet:0");
        }
    }
    None
}

fn earlier(published: &str, modified: &str) -> bool {
    let (Ok(p), Ok(m)) = (
        published.trim().parse::<Datetime>(),
        modified.trim().parse::<Datetime>(),
    ) else {
        return false;
    };
    p.date.is_some()
        && m.date.is_some()
        && p.offset == m.offset
        && (m.date < p.date
            || (m.date == p.date && m.time.is_some() && p.time.is_some() && m.time < p.time))
}

fn values(value: &Value) -> impl Iterator<Item = &Value> {
    std::iter::once(value).chain(value.as_array().into_iter().flatten())
}

fn identified(v: &Value) -> bool {
    values(v).any(|author| {
        [
            author,
            &author["name"],
            &author["@id"],
            &author["url"],
            &author["sameAs"],
        ]
        .iter()
        .any(|field| field.as_str().is_some_and(|s| !s.trim().is_empty()))
    })
}

fn article_data(v: &Value, report: &mut impl FnMut(&str, &str)) {
    if let Some(items) = v.as_array() {
        for item in items {
            article_data(item, report);
        }
    } else if let Some(object) = v.as_object() {
        if values(&v["@type"]).filter_map(Value::as_str).any(|kind| {
            matches!(
                kind.rsplit(['/', '#', ':']).next(),
                Some("Article" | "BlogPosting" | "NewsArticle")
            )
        }) {
            if let (Some(p), Some(m)) = (v["datePublished"].as_str(), v["dateModified"].as_str())
                && earlier(p, m)
            {
                report(
                    "answers.date-order",
                    &format!("published {p}, modified {m}"),
                );
            }
            if let Some(author) = object.get("author")
                && !identified(author)
            {
                report(
                    "answers.author-identity",
                    "article author has no name, URL, sameAs or @id",
                );
            }
        }
        for item in object.values() {
            article_data(item, report);
        }
    }
}

fn attr<'a>(el: ElementRef<'a>, key: &str) -> &'a str {
    el.attr(key).unwrap_or_default().trim()
}

fn excluded(el: ElementRef<'_>) -> bool {
    matches!(el.value().name(), "span" | "div" | "section") && el.attr("data-nosnippet").is_some()
}

fn ignored(el: ElementRef<'_>) -> bool {
    matches!(
        el.value().name(),
        "template" | "style" | "script" | "noscript" | "nav" | "aside" | "footer"
    ) || el.attr("hidden").is_some()
}

fn content(el: ElementRef<'_>, skip: &[&str], media: bool) -> bool {
    el.descendants().any(|node| {
        (node.value().as_text().is_some_and(|s| !s.trim().is_empty())
            || (media
                && ElementRef::wrap(node).is_some_and(|e| {
                    !ignored(e)
                        && matches!(
                            e.value().name(),
                            "video" | "audio" | "img" | "iframe" | "object" | "svg" | "canvas"
                        )
                })))
            && !node
                .ancestors()
                .filter_map(ElementRef::wrap)
                .take_while(|p| *p != el)
                .any(|p| {
                    ignored(p)
                        || skip.contains(&p.value().name())
                        || (media
                            && matches!(
                                attr(p, "itemprop"),
                                "author" | "datePublished" | "dateModified"
                            ))
                })
    })
}

fn has_target(el: ElementRef<'_>) -> bool {
    !attr(el, "id").is_empty()
        || el.descendent_elements().any(|e| {
            !attr(e, "id").is_empty() || (e.value().name() == "a" && !attr(e, "name").is_empty())
        })
        || el.parent().and_then(ElementRef::wrap).is_some_and(|p| {
            matches!(p.value().name(), "section" | "div")
                && !attr(p, "id").is_empty()
                && p.child_elements().next() == Some(el)
        })
}

pub fn analyze(url: &Url, html: &Html, response: &Response, _options: &Options) -> Vec<Finding> {
    static SIGNALS: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse("meta,script,article,main,[role=main],[itemprop~='articleBody'],[data-nosnippet],h2,h3,details,[itemtype]").expect("valid answer signal selector")
    });
    let mut findings = Vec::new();
    let mut report = |rule: &str, evidence: &str| {
        findings.push(Finding::new(
            url,
            rule,
            evidence.chars().take(180).collect::<String>(),
        ))
    };
    let mut blocked = response.headers.iter().find_map(|(key, v)| {
        if key.eq_ignore_ascii_case("x-robots-tag") {
            v.lines()
                .find_map(|line| restriction(line, true))
                .map(|d| format!("X-Robots-Tag {d}"))
        } else {
            None
        }
    });
    let mut published = None;
    let mut modified = None;
    let mut excluded_main = false;
    let mut scripts = false;
    let mut articles = Vec::new();
    let mut bodies = Vec::new();
    let mut questions = 0;
    let mut unlinked = 0;
    for el in html.select(&SIGNALS) {
        let tag = el.value().name();
        if el
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|p| matches!(p.value().name(), "template" | "noscript"))
        {
            continue;
        }
        if tag == "meta" {
            let content = attr(el, "content");
            let name = attr(el, "name").to_ascii_lowercase();
            if blocked.is_none() && matches!(name.as_str(), "robots" | "googlebot") {
                blocked = restriction(content, false).map(|d| format!("meta {name} {d}"));
            }
            match attr(el, "property").to_ascii_lowercase().as_str() {
                "article:published_time" => published = Some(content),
                "article:modified_time" => modified = Some(content),
                _ => {}
            }
            continue;
        }
        if tag == "script" {
            match attr(el, "type").to_ascii_lowercase().as_str() {
                "application/ld+json" => {
                    if let Ok(v) = serde_json::from_str(&el.text().collect::<String>()) {
                        article_data(&v, &mut report);
                    }
                }
                "" | "module" | "text/javascript" | "application/javascript" => {
                    scripts |=
                        !attr(el, "src").is_empty() || el.text().any(|s| !s.trim().is_empty())
                }
                _ => {}
            }
            continue;
        }
        if ignored(el) || el.ancestors().filter_map(ElementRef::wrap).any(ignored) {
            continue;
        }
        let primary = |e: ElementRef<'_>| {
            matches!(e.value().name(), "main" | "article")
                || attr(e, "role") == "main"
                || attr(e, "itemprop")
                    .split_ascii_whitespace()
                    .any(|t| t == "articleBody")
        };
        let in_main = primary(el) || el.ancestors().filter_map(ElementRef::wrap).any(primary);
        if !excluded_main
            && in_main
            && (excluded(el) || el.ancestors().filter_map(ElementRef::wrap).any(excluded))
            && content(el, &[], false)
        {
            excluded_main = true;
        }
        if tag == "article" {
            articles.push(el);
        }
        if attr(el, "itemprop")
            .split_ascii_whitespace()
            .any(|s| s == "articleBody")
        {
            bodies.push(el);
        }
        if matches!(tag, "h2" | "h3")
            && in_main
            && el
                .text()
                .collect::<String>()
                .trim_end()
                .ends_with(['?', '？', '؟'])
        {
            questions += 1;
            if !has_target(el) {
                unlinked += 1;
            }
        }
        if tag == "details"
            && el.child_elements().any(|c| {
                c.value().name() == "summary"
                    && c.text()
                        .collect::<String>()
                        .trim_end()
                        .ends_with(['?', '？', '؟'])
            })
            && !content(el, &["summary"], true)
        {
            report(
                "answers.empty-answer",
                "question disclosure contains only its summary",
            );
        }
        if attr(el, "itemtype").split_ascii_whitespace().any(|s| {
            matches!(
                s,
                "https://schema.org/Question" | "http://schema.org/Question"
            )
        }) && attr(el, "itemref").is_empty()
            && el.ancestors().filter_map(ElementRef::wrap).any(|p| {
                matches!(
                    attr(p, "itemtype"),
                    "https://schema.org/FAQPage" | "http://schema.org/FAQPage"
                )
            })
            && !el.descendent_elements().any(|e| {
                attr(e, "itemprop")
                    .split_ascii_whitespace()
                    .any(|t| matches!(t, "acceptedAnswer" | "suggestedAnswer"))
            })
        {
            report(
                "answers.empty-answer",
                "FAQ Question has no answer property",
            );
        }
        if attr(el, "itemtype")
            .split_ascii_whitespace()
            .any(|s| matches!(s, "https://schema.org/Answer" | "http://schema.org/Answer"))
            && !content(el, &[], true)
            && !el
                .descendent_elements()
                .any(|e| attr(e, "itemprop") == "text" && !attr(e, "content").is_empty())
            && attr(el, "itemref").is_empty()
        {
            report("answers.empty-answer", "empty Answer element");
        }
    }
    if let Some(reason) = blocked {
        report("answers.snippet-blocked", &reason);
    }
    if excluded_main {
        report(
            "answers.excluded-content",
            "data-nosnippet covers text in main or article content",
        );
    }
    if scripts {
        let body = match (bodies.as_slice(), articles.as_slice()) {
            ([body], _) => Some(*body),
            ([], [article]) => Some(*article),
            _ => None,
        };
        if let Some(body) = body
            && !content(
                body,
                &["header", "h1", "h2", "h3", "h4", "h5", "h6", "time"],
                true,
            )
        {
            report(
                "answers.article-shell",
                "check rendered article against supplied HTML",
            );
        }
    }
    if questions >= 2 && unlinked > 0 {
        report(
            "answers.section-links",
            &format!("{unlinked} of {questions} question headings have no fragment target"),
        );
    }
    if let (Some(p), Some(m)) = (published, modified)
        && earlier(p, m)
    {
        report(
            "answers.date-order",
            &format!("published {p}, modified {m}"),
        );
    }
    findings.sort();
    findings.dedup();
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(html: &str, header: &str) -> Vec<String> {
        let mut response = Response::default();
        response
            .headers
            .insert("X-Robots-Tag".into(), header.into());
        analyze(
            &Url::parse("https://example.org/").unwrap(),
            &Html::parse_document(html),
            &response,
            &Options::new(),
        )
        .into_iter()
        .map(|f| {
            assert!(RULES.iter().any(|r| r.id == f.rule));
            assert!(f.severity.is_empty());
            f.rule
        })
        .collect()
    }

    #[test]
    fn scopes_search_restrictions_and_consolidates_evidence() {
        for value in [
            "nosnippet",
            "googlebot: index, MAX-SNIPPET: 0",
            "other: follow, googlebot: nosnippet",
            "index follow max-snippet:0",
        ] {
            assert_eq!(check("", value), ["answers.snippet-blocked"]);
        }
        assert_eq!(
            check(
                "<meta name=Robots content='max-snippet:0'><meta name=googlebot content=nosnippet>",
                ""
            ),
            ["answers.snippet-blocked"]
        );
        assert!(check("<meta name=googlebot-news content=nosnippet><meta name=robots content='max-snippet:-1'>","max-snippet:50, other: noindex, nosnippet").is_empty());
    }

    #[test]
    fn limits_exclusions_to_supported_elements_in_primary_content() {
        assert!(check("<main data-nosnippet><p>Text</p><nav><div data-nosnippet>menu</div></nav></main><span data-nosnippet>footer</span>","").is_empty());
        for html in [
            "<main><section data-nosnippet=false>Text</section></main>",
            "<div data-nosnippet><article>Body</article></div>",
        ] {
            assert_eq!(check(html, ""), ["answers.excluded-content"]);
        }
    }

    #[test]
    fn distinguishes_empty_shells_from_static_articles() {
        assert_eq!(
            check(
                "<article><header><img src='logo'></header><h1>Title</h1><div id=root></div></article><script src='app.js'></script>",
                ""
            ),
            ["answers.article-shell"]
        );
        for html in [
            "<article><p>Short answer.</p></article><script src='app.js'></script>",
            "<article><video></video></article><script src='app.js'></script>",
            "<main>Plain HTML</main>",
            "<article><script type='application/ld+json'>{}</script></article>",
        ] {
            assert!(check(html, "").is_empty());
        }
    }

    #[test]
    fn checks_disclosures_faq_and_question_fragment_targets() {
        let html = "<main><section id=a><h2>First?</h2></section><h3>Second?</h3><details><summary>Why?<svg></svg></summary></details></main>";
        assert_eq!(
            check(html, ""),
            ["answers.empty-answer", "answers.section-links"]
        );
        assert_eq!(
            check(
                "<div itemscope itemtype='https://schema.org/FAQPage'><div itemscope itemtype='https://schema.org/Question'>Why?</div></div>",
                ""
            ),
            ["answers.empty-answer"]
        );
        assert!(check("<div itemscope itemtype='https://schema.org/Answer'><meta itemprop=text content='Yes'></div><details><summary>Why?</summary>Because.</details>","").is_empty());
    }

    #[test]
    fn compares_dates_only_when_unambiguous_and_accepts_identity_references() {
        let html = r#"<script type="application/ld+json">{"@graph":[{"@type":["Article"],"datePublished":"2025-03-01","dateModified":"2025-02-28","author":{"@type":"Person"}}]}</script>"#;
        assert_eq!(
            check(html, ""),
            ["answers.author-identity", "answers.date-order"]
        );
        assert!(
            check(
                &html
                    .replace("2025-02-28", "2025-03-02")
                    .replace("@type\":\"Person", "@id\":\"#author"),
                ""
            )
            .is_empty()
        );
        assert!(!earlier(
            "2025-01-02T01:00:00+02:00",
            "2025-01-01T23:20:00Z"
        ));
        assert_eq!(
            check(
                "<meta property='article:published_time' content='2025-02-01'><meta property='article:modified_time' content='2024-02-01'>",
                ""
            ),
            ["answers.date-order"]
        );
    }
}
