use crate::{Finding, Options, Rule, Setting};
use scraper::{ElementRef, Html, Node};
use std::collections::HashSet;
use url::{Host, Url};

pub const RULES: &[Rule] = &[
    Rule::new(
        "accessibility.invalid-role",
        "warn",
        "No recognized concrete ARIA role",
    ),
    Rule::new(
        "accessibility.broken-idref",
        "warn",
        "ARIA reference points to a missing ID",
    ),
    Rule::new("document.missing-doctype", "warn", "Missing HTML doctype"),
    Rule::new(
        "document.invalid-doctype",
        "warn",
        "Doctype name is not html",
    ),
    Rule::new(
        "document.multiple-base",
        "warn",
        "Multiple base href declarations",
    ),
    Rule::new(
        "document.multiple-charset",
        "warn",
        "Multiple character encoding declarations",
    ),
    Rule::new(
        "document.multiple-viewport",
        "warn",
        "Multiple viewport declarations",
    ),
    Rule::new(
        "document.outside-head",
        "warn",
        "Base, character encoding or viewport declaration outside head",
    ),
    Rule::new(
        "link.localhost",
        "warn",
        "Reference to a loopback or unspecified host",
    )
    .settings(&[Setting::Boolean("include_same_host")]),
    Rule::new(
        "link.staging",
        "warn",
        "Reference to a development or staging host",
    ),
    Rule::new(
        "link.placeholder",
        "info",
        "Reference to a reserved example or placeholder domain",
    ),
    Rule::new(
        "document.cross-origin-base",
        "warn",
        "Base URL redirects relative references to another origin",
    ),
];

const ROLES: &str = "
alert alertdialog application article banner blockquote button caption cell checkbox
code columnheader combobox complementary contentinfo definition deletion dialog directory
document emphasis feed figure form generic grid gridcell group heading image img insertion
link list listbox listitem log main mark marquee math menu menubar menuitem menuitemcheckbox
menuitemradio meter navigation none note option paragraph presentation progressbar radio
radiogroup region row rowgroup rowheader scrollbar search searchbox separator slider
spinbutton status strong subscript suggestion superscript switch tab table tablist tabpanel
term textbox time timer toolbar tooltip tree treegrid treeitem comment associationlist
associationlistitemkey associationlistitemvalue graphics-document graphics-object graphics-symbol
doc-abstract doc-acknowledgments doc-afterword doc-appendix doc-backlink doc-biblioentry
doc-bibliography doc-biblioref doc-chapter doc-colophon doc-conclusion doc-cover doc-credit
doc-credits doc-dedication doc-endnote doc-endnotes doc-epigraph doc-epilogue doc-errata
doc-example doc-footnote doc-foreword doc-glossary doc-glossref doc-index doc-introduction
doc-noteref doc-notice doc-pagebreak doc-pagefooter doc-pageheader doc-pagelist doc-part
doc-preface doc-prologue doc-pullquote doc-qna doc-subtitle doc-tip doc-toc";

const REFERENCES: &[&str] = &[
    "aria-activedescendant",
    "aria-controls",
    "aria-describedby",
    "aria-details",
    "aria-errormessage",
    "aria-flowto",
    "aria-labelledby",
    "aria-owns",
];

fn environment(url: &Url) -> Option<&'static str> {
    match url.host()? {
        Host::Ipv4(ip) if ip.is_loopback() || ip.is_unspecified() => Some("link.localhost"),
        Host::Ipv6(ip)
            if ip.is_loopback()
                || ip.is_unspecified()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v| v.is_loopback() || v.is_unspecified()) =>
        {
            Some("link.localhost")
        }
        Host::Domain(host) => {
            let host = host.trim_end_matches('.');
            let suffix = |domain: &str| {
                host == domain
                    || host
                        .strip_suffix(domain)
                        .is_some_and(|prefix| prefix.ends_with('.'))
            };
            if suffix("localhost") {
                Some("link.localhost")
            } else if host.rsplit('.').skip(1).any(|label| {
                matches!(
                    label,
                    "stage" | "staging" | "dev" | "development" | "preview" | "sandbox" | "uat"
                )
            }) || suffix("test")
                || suffix("local")
            {
                Some("link.staging")
            } else if [
                "example",
                "invalid",
                "example.org",
                "example.net",
                "example.com",
            ]
            .into_iter()
            .any(suffix)
            {
                Some("link.placeholder")
            } else {
                None
            }
        }
        _ => None,
    }
}

fn declaration(el: ElementRef<'_>) -> Option<&'static str> {
    match el.value().name() {
        "base" if el.attr("href").is_some() => Some("base"),
        "meta"
            if el.attr("charset").is_some()
                || (el
                    .attr("http-equiv")
                    .is_some_and(|v| v.eq_ignore_ascii_case("content-type"))
                    && el.attr("content").is_some_and(|v| {
                        v.split(';').skip(1).any(|p| {
                            p.split_once('=')
                                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("charset"))
                        })
                    })) =>
        {
            Some("charset")
        }
        "meta"
            if el
                .attr("name")
                .is_some_and(|v| v.eq_ignore_ascii_case("viewport")) =>
        {
            Some("viewport")
        }
        _ => None,
    }
}

pub fn analyze(url: &Url, html: &Html, options: &Options) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut report = |rule: &str, evidence: &str| {
        findings.push(Finding::new(
            url,
            rule,
            evidence.chars().take(240).collect::<String>(),
        ));
    };
    let root = html.tree.root();
    if matches!(root.value(), Node::Document) {
        match root.children().find_map(|node| node.value().as_doctype()) {
            None => report("document.missing-doctype", "expected <!doctype html>"),
            Some(d) if !d.name().eq_ignore_ascii_case("html") => {
                report("document.invalid-doctype", d.name())
            }
            _ => {}
        }
    }
    let mut elements = Vec::new();
    let mut stack = vec![root.children()];
    while let Some(children) = stack.last_mut() {
        let Some(node) = children.next() else {
            stack.pop();
            continue;
        };
        if let Some(el) = ElementRef::wrap(node) {
            elements.push(el);
            if el.value().name() != "template" {
                stack.push(el.children());
            }
        }
    }
    let ids = elements
        .iter()
        .filter_map(|el| el.attr("id"))
        .collect::<HashSet<_>>();
    let mut declarations = HashSet::new();
    let mut base = url.clone();
    for &el in &elements {
        if let Some(kind) = declaration(el) {
            if !el
                .parent()
                .and_then(ElementRef::wrap)
                .is_some_and(|p| p.value().name() == "head")
            {
                report("document.outside-head", kind);
            }
            if !declarations.insert(kind) {
                report(&format!("document.multiple-{kind}"), kind);
            } else if kind == "base"
                && let Some(href) = el.attr("href")
                && let Ok(target) = url.join(href)
                && !target.cannot_be_a_base()
            {
                if matches!(target.scheme(), "https" | "http") && target.origin() != url.origin() {
                    report(
                        "document.cross-origin-base",
                        &target.origin().ascii_serialization(),
                    );
                }
                base = target;
            }
        }
        if let Some(role) = el.attr("role")
            && !role.split_ascii_whitespace().any(|r| {
                ROLES
                    .split_ascii_whitespace()
                    .any(|known| known.eq_ignore_ascii_case(r))
            })
        {
            report(
                "accessibility.invalid-role",
                &format!("{} role={role}", el.value().name()),
            );
        }
        for &key in REFERENCES {
            if let Some(value) = el.attr(key) {
                if key == "aria-activedescendant" && value.split_ascii_whitespace().count() > 1 {
                    report("accessibility.broken-idref", &format!("{key}={value}"));
                    continue;
                }
                for id in value
                    .split_ascii_whitespace()
                    .filter(|id| !ids.contains(*id))
                {
                    report("accessibility.broken-idref", &format!("{key}={id}"));
                }
            }
        }
    }
    let include_local = options
        .get("link.localhost")
        .and_then(|o| o.get("include_same_host"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    let source = url.host_str().unwrap_or_default().trim_end_matches('.');
    for el in elements {
        let tag = el.value().name();
        let keys: &[&str] = match tag {
            "a" | "area" | "base" | "use" | "image" => &["href"],
            "link" => &["href", "imagesrcset"],
            "script" | "audio" | "iframe" | "embed" | "track" => &["src"],
            "img" | "source" => &["src", "srcset"],
            "video" => &["src", "poster"],
            "form" => &["action"],
            "button" => &["formaction"],
            "input" => &["formaction", "src"],
            "object" => &["data"],
            _ => continue,
        };
        for &key in keys {
            let Some(value) = el.attr(key) else {
                continue;
            };
            let parent = if tag == "base" { url } else { &base };
            let mut check = |raw: &str| {
                if let Ok(target) = parent.join(raw.trim_ascii())
                    && matches!(target.scheme(), "http" | "https")
                    && let Some(rule) = environment(&target)
                    && (target
                        .host_str()
                        .is_some_and(|h| h.trim_end_matches('.') != source)
                        || (include_local && rule == "link.localhost"))
                {
                    report(
                        rule,
                        &format!("{tag}[{key}] {}", target.origin().ascii_serialization()),
                    );
                }
            };
            if key.ends_with("srcset") {
                let mut rest = value;
                while !rest.is_empty() {
                    rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
                    let end = rest
                        .find(|c: char| c.is_ascii_whitespace())
                        .unwrap_or(rest.len());
                    let candidate = &rest[..end];
                    check(candidate.trim_end_matches(','));
                    rest = &rest[end..];
                    if !candidate.ends_with(',') {
                        rest = rest.split_once(',').map_or("", |(_, tail)| tail);
                    }
                }
            } else {
                check(value);
            }
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(html: &str) -> Vec<String> {
        analyze(
            &Url::parse("https://site.dev/").unwrap(),
            &Html::parse_document(html),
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
    fn resolves_forward_idrefs_and_role_fallbacks() {
        let issues = rules(
            r#"<!doctype html><div role="custom button" aria-labelledby="first last" aria-controls="missing"></div>
        <span id="first"></span><span id="last"></span><span role="widget"></span>
        <template><div id="missing" role="bogus"></div></template>"#,
        );
        assert_eq!(
            issues,
            ["accessibility.broken-idref", "accessibility.invalid-role"]
        );
        let fragment = Html::parse_fragment("<div role='unknown'></div>");
        assert_eq!(
            analyze(
                &Url::parse("https://example.org").unwrap(),
                &fragment,
                &Options::new()
            )
            .len(),
            1
        );
    }

    #[test]
    fn flags_document_declarations_without_guessing_omitted_tags() {
        assert_eq!(rules("<p>Text"), ["document.missing-doctype"]);
        assert_eq!(rules("<!doctype bogus>"), ["document.invalid-doctype"]);
        assert_eq!(
            rules(
                "<!doctype html><meta charset=utf-8><meta charset=utf-8><base href='/a'><base href='/b'><body><meta name=viewport>"
            ),
            [
                "document.multiple-charset",
                "document.multiple-base",
                "document.outside-head"
            ]
        );
    }

    #[test]
    fn checks_distinct_staging_hosts_and_single_idrefs() {
        let html = Html::parse_document(
            r#"<!doctype html><div id="a" action="//localhost" aria-activedescendant="a b"></div>
        <img id="b" srcset="/pic 1x, //staging.other.org/img 2x">"#,
        );
        let issues = analyze(
            &Url::parse("https://site.test").unwrap(),
            &html,
            &Options::new(),
        );
        assert_eq!(
            issues.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>(),
            ["accessibility.broken-idref", "link.staging"]
        );
    }

    #[test]
    fn checks_resolved_hosts_and_excludes_lookalikes() {
        let issues = rules(
            r#"<!doctype html><a href="/local">Here</a>
            <a href="http://localhost.:9000/a">A</a><img src="//127.3.2.1/img">
            <script src="https://[::1]/js"></script><form action="//staging.site.dev">
            <a href="//example.org">Demo</a><a href="//localhost.public.dev">Lookalike</a>
            <a href="/?next=https://localhost">Parameter</a>"#,
        );
        assert_eq!(
            issues,
            [
                "link.localhost",
                "link.localhost",
                "link.localhost",
                "link.staging",
                "link.placeholder"
            ]
        );
        assert_eq!(
            rules("<!doctype html><base href='https://cdn.site.dev/'><img src='pic'>"),
            ["document.cross-origin-base"]
        );
    }
}
