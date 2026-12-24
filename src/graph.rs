use crate::{Finding, Options, Page, Response, Rule, Setting, Site, http};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use url::Url;

pub const RULES: &[Rule] = &[
    Rule::new(
        "graph.orphan",
        "warn",
        "No other internal page links to this page.",
    )
    .settings(&[Setting::Boolean("include_nonindexable")]),
    Rule::new(
        "graph.unreachable",
        "warn",
        "Internal links to this page are disconnected from the crawl root.",
    ),
    Rule::new(
        "graph.depth",
        "warn",
        "The shortest navigation path exceeds the click limit.",
    )
    .settings(&[
        Setting::Integer("max"),
        Setting::Boolean("include_nonindexable"),
    ]),
    Rule::new(
        "sitemap.missing",
        "warn",
        "An indexable page is absent from the sitemap.",
    ),
    Rule::new("sitemap.redirect", "warn", "A sitemap entry redirects."),
    Rule::new(
        "sitemap.noindex",
        "warn",
        "A sitemap page requests exclusion from the index.",
    ),
    Rule::new(
        "sitemap.non-canonical",
        "warn",
        "A sitemap page declares a different canonical URL.",
    ),
    Rule::new("duplicate.title", "warn", "Multiple pages share a title.")
        .settings(&[Setting::Boolean("include_nonindexable")]),
    Rule::new(
        "duplicate.description",
        "warn",
        "Multiple pages share a meta description.",
    )
    .settings(&[Setting::Boolean("include_nonindexable")]),
    Rule::new(
        "duplicate.h1",
        "warn",
        "Multiple pages share a primary heading.",
    )
    .settings(&[Setting::Boolean("include_nonindexable")]),
    Rule::new(
        "duplicate.content",
        "warn",
        "Multiple pages share a content hash.",
    )
    .settings(&[Setting::Boolean("include_nonindexable")]),
    Rule::new(
        "canonical.unavailable",
        "error",
        "The canonical target returned an HTTP error or could not be fetched.",
    ),
    Rule::new(
        "canonical.blocked",
        "warn",
        "Robots.txt blocked the canonical target.",
    ),
    Rule::new("canonical.redirect", "warn", "The canonical URL redirects."),
    Rule::new(
        "canonical.noindex",
        "error",
        "The canonical target requests exclusion from the index.",
    )
    .settings(&[Setting::Boolean("ignore_when_all_noindex")]),
    Rule::new(
        "canonical.chain",
        "warn",
        "The canonical target points to another canonical URL.",
    ),
    Rule::new(
        "canonical.loop",
        "error",
        "Canonical declarations form a cycle.",
    ),
    Rule::new(
        "hreflang.missing-self",
        "warn",
        "The language alternatives omit the current page.",
    ),
    Rule::new(
        "hreflang.missing-return",
        "error",
        "A language alternative does not link back.",
    ),
    Rule::new(
        "hreflang.conflicting-language",
        "warn",
        "The language code conflicts with the target's self-reference.",
    ),
    Rule::new(
        "hreflang.redirect",
        "warn",
        "A language alternative redirects.",
    ),
    Rule::new(
        "hreflang.noindex",
        "error",
        "A language alternative requests exclusion from the index.",
    ),
    Rule::new(
        "hreflang.non-canonical",
        "warn",
        "A language alternative declares another canonical URL.",
    ),
    Rule::new(
        "redirect.broken-target",
        "error",
        "A same-origin redirect ends at a recorded HTTP 404 or 410.",
    ),
    Rule::new(
        "redirect.invalid-target",
        "warn",
        "A redirect has no usable HTTP(S) Location.",
    ),
    Rule::new(
        "link.noncanonical",
        "info",
        "Review internal links to pages that declare another verified canonical URL.",
    )
    .optional(),
    Rule::new(
        "redirect.chain",
        "warn",
        "A redirect leads to another redirect.",
    ),
    Rule::new("redirect.loop", "error", "A redirect leads back to itself."),
    Rule::new(
        "redirect.internal-link",
        "warn",
        "Internal link redirects. Link directly to the intended destination.",
    )
    .settings(&[Setting::Boolean("permanent_only")]),
];

type Responses<'a> = BTreeMap<Url, &'a Response>;
type Edges = BTreeMap<Url, Url>;

fn key(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

fn html(response: &Response) -> Option<&Page> {
    if (200..300).contains(&response.status) {
        response.page.as_ref()
    } else {
        None
    }
}

pub(crate) fn redirect_evidence(link: &Url, status: u16, location: Option<&Url>) -> String {
    let Some(location) = location.filter(|url| http::safe(url)) else {
        return format!("{link} (HTTP {status}, no usable Location)");
    };
    let mut next = http::redirect_target(link, location.clone());
    // A server-generated Location can contain signed query parameters.
    if next.query().is_some() {
        next.set_query(Some("[redacted]"));
    }
    format!("{link} (HTTP {status} -> {next})")
}

fn alternate(url: &Url, page: &Page) -> Option<Url> {
    page.canonical
        .as_ref()
        .map(key)
        .filter(|target| target != url)
}

fn target_label(target: &Url) -> String {
    format!("{}{}", target.origin().ascii_serialization(), target.path())
}

fn canonical_failure(source: &Url, target: &Url, site: &Site) -> Option<Finding> {
    let (rule, reason) = if site.robots_blocked.contains(target) {
        ("canonical.blocked", "blocked by robots.txt".to_owned())
    } else {
        let response = site.responses.get(target)?;
        let reason = match response.status {
            status @ 400..=599 => format!("HTTP {status}"),
            0 if response.error.is_some() => "fetch failed".to_owned(),
            status if response.error.is_some() => format!("fetch failed (HTTP {status})"),
            _ => return None,
        };
        ("canonical.unavailable", reason)
    };
    Some(Finding::new(
        source,
        rule,
        format!("{}: {reason}", target_label(target)),
    ))
}

fn enabled(options: &Options, rule: &str, setting: &str) -> bool {
    options
        .get(rule)
        .and_then(|table| table.get(setting))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false)
}

pub(crate) fn report_redirect(status: u16, options: &Options) -> bool {
    http::is_redirect(status)
        && (matches!(status, 301 | 308)
            || !enabled(options, "redirect.internal-link", "permanent_only"))
}

pub(crate) fn location(response: &Response) -> Option<&Url> {
    if response
        .headers
        .get("location")
        .is_some_and(|value| value.trim().is_empty())
    {
        return None;
    }
    response
        .location
        .as_ref()
        .filter(|target| http::safe(target))
}

pub(crate) fn redirect_destinations(root: &Url, site: &Site) -> BTreeMap<Url, Url> {
    resolve_redirects(root, site, None)
}

fn resolve_redirects(root: &Url, site: &Site, findings: Option<&mut Vec<Finding>>) -> Edges {
    let origin = root.origin();
    let mut edges = Edges::new();
    for (url, response) in &site.responses {
        if http::is_redirect(response.status)
            && response.error.is_none()
            && http::safe(url)
            && url.origin() == origin
            && !site.robots_blocked.contains(url)
            && let Some(target) = location(response)
            && target.origin() == origin
        {
            edges.insert(key(url), key(target));
        }
    }
    let mut resolved = paths(&edges, "redirect.chain", "redirect.loop", findings);
    // A path can stop at an uncaptured URL or at a redirect in a cycle.
    resolved.retain(|_, end| {
        !site.robots_blocked.contains(end)
            && site.responses.get(end).is_some_and(|r| {
                r.error.is_none() && (200..=599).contains(&r.status) && !http::is_redirect(r.status)
            })
    });
    resolved
}

fn verified_alias<'a>(href: &Url, alias: &'a Response, site: &Site) -> Option<&'a Url> {
    let page = alias.page.as_ref()?;
    let canonical = page.canonical.as_ref()?;
    if canonical == href
        || page.noindex
        || alias.status != 200
        || canonical.origin() != href.origin()
    {
        return None;
    }
    for url in [href, canonical] {
        if url.query().is_some()
            || url.fragment().is_some()
            || !http::safe(url)
            || site.robots_blocked.contains(url)
        {
            return None;
        }
    }
    let dest = site.responses.get(canonical)?;
    let final_page = dest.page.as_ref()?;
    (dest.status == 200
        && dest.error.is_none()
        && !final_page.noindex
        && final_page.canonical.as_ref() == Some(canonical))
    .then_some(canonical)
}

pub fn analyze(root: &Url, site: &Site, options: &Options) -> Vec<Finding> {
    analyze_with_coverage(root, site, options, true)
}

/// An incomplete sitemap can confirm membership but cannot establish absence.
pub fn analyze_with_coverage(
    root: &Url,
    site: &Site,
    options: &Options,
    complete: bool,
) -> Vec<Finding> {
    analyze_site(root, site, options, complete).0
}

pub(crate) fn analyze_site(
    root: &Url,
    site: &Site,
    options: &Options,
    complete: bool,
) -> (Vec<Finding>, Edges) {
    let origin = root.origin();
    let responses: Responses = site
        .responses
        .iter()
        .filter(|(url, response)| url.origin() == origin && response.error.is_none())
        .map(|(url, response)| (key(url), response))
        .collect();
    let sitemap: BTreeSet<_> = site
        .sitemap
        .iter()
        .filter(|url| url.origin() == origin)
        .map(key)
        .collect();
    let max_depth = options
        .get("graph.depth")
        .and_then(|table| table.get("max"))
        .and_then(toml::Value::as_integer)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(3);

    let include_depth = enabled(options, "graph.depth", "include_nonindexable");
    let include_orphans = enabled(options, "graph.orphan", "include_nonindexable");
    let ignore_noindex_targets = enabled(options, "canonical.noindex", "ignore_when_all_noindex")
        && responses
            .values()
            .filter_map(|response| html(response))
            .all(|page| page.noindex);

    let mut findings = Vec::new();
    let mut canonicals = Edges::new();
    let mut navigation = BTreeMap::new();
    let mut indexable = BTreeSet::new();
    for (url, response) in &responses {
        let listed = sitemap.contains(url);
        if http::is_redirect(response.status) {
            if let Some(target) = location(response) {
                if listed {
                    findings.push(Finding::new(url, "sitemap.redirect", target_label(target)));
                }
            } else if http::safe(url) && !site.robots_blocked.contains(url) {
                findings.push(Finding::new(
                    url,
                    "redirect.invalid-target",
                    format!("HTTP {}: no usable Location", response.status),
                ));
            }
            continue;
        }
        let Some(page) = html(response) else { continue };
        let mut links = BTreeSet::new();
        let mut reported = BTreeSet::new();
        for link in page.links.iter().filter(|link| link.kind == "a") {
            let target = key(&link.url);
            let Some(dest) = responses.get(&target) else {
                continue;
            };
            if report_redirect(dest.status, options)
                && http::safe(&link.url)
                && reported.insert(&link.url)
            {
                findings.push(Finding::new(
                    url,
                    "redirect.internal-link",
                    redirect_evidence(&link.url, dest.status, location(dest)),
                ));
            } else if response.status == 200
                && !page.noindex
                && target != *url
                && let Some(canonical) = verified_alias(&link.url, dest, site)
                && reported.insert(&link.url)
            {
                findings.push(Finding::new(
                    url,
                    "link.noncanonical",
                    format!("{target} declares {canonical}"),
                ));
            }
            if target != *url {
                links.insert(target);
            }
        }
        navigation.insert(url.clone(), links);
        if listed && page.noindex {
            findings.push(Finding::new(url, "sitemap.noindex", "noindex"));
        }
        if let Some(target) = alternate(url, page) {
            if listed {
                findings.push(Finding::new(
                    url,
                    "sitemap.non-canonical",
                    target_label(&target),
                ));
            }
            if let Some(dest) = responses.get(&target) {
                if http::is_redirect(dest.status) {
                    findings.push(Finding::new(url, "canonical.redirect", &target));
                } else if !ignore_noindex_targets && html(dest).is_some_and(|p| p.noindex) {
                    findings.push(Finding::new(url, "canonical.noindex", &target));
                }
            }
            if target.origin() == origin {
                findings.extend(canonical_failure(url, &target, site));
                canonicals.insert(url.clone(), target);
            }
        } else if !page.noindex {
            indexable.insert(url);
            if complete && !listed && !sitemap.is_empty() {
                findings.push(Finding::new(
                    url,
                    "sitemap.missing",
                    "URL absent from sitemap",
                ));
            }
        }
        languages(url, page, &responses, &mut findings);
    }

    let destinations = resolve_redirects(root, site, Some(&mut findings));
    for (start, end) in &destinations {
        let status = site.responses[end].status;
        if matches!(status, 404 | 410) {
            findings.push(Finding::new(
                start,
                "redirect.broken-target",
                format!(
                    "{} (HTTP {}) ends at {} (HTTP {status})",
                    target_label(start),
                    responses[start].status,
                    target_label(end)
                ),
            ));
        }
    }
    paths(
        &canonicals,
        "canonical.chain",
        "canonical.loop",
        Some(&mut findings),
    );
    let root = key(root);
    let mut linked = BTreeSet::new();
    for (source, links) in &navigation {
        for link in links {
            let target = destinations.get(link).unwrap_or(link);
            if source != target {
                linked.insert(target);
            }
        }
    }
    let start = destinations.get(&root).unwrap_or(&root);
    let depths = click_depths(start, &navigation, &destinations);
    for url in navigation.keys() {
        let eligible = indexable.contains(url);
        match depths.get(url) {
            Some(depth) if (eligible || include_depth) && *depth > max_depth => {
                findings.push(Finding::new(
                    url,
                    "graph.depth",
                    format!("{depth} clicks (maximum {max_depth})"),
                ))
            }
            None if (eligible || include_orphans) && !linked.contains(url) => findings.push(
                Finding::new(url, "graph.orphan", "No incoming navigation links"),
            ),
            None if eligible && navigation.contains_key(start) => findings.push(Finding::new(
                url,
                "graph.unreachable",
                format!("No navigation path from {root}"),
            )),
            _ => {}
        }
    }
    for entry in &sitemap {
        if let Some(response) = responses.get(entry)
            && response.page.is_none()
            && response.status == 200
            && !linked.contains(entry)
            && entry != start
        {
            findings.push(Finding::new(
                entry,
                "graph.orphan",
                "Sitemap resource has no incoming navigation links",
            ));
        }
    }
    duplicates(&responses, &indexable, options, &mut findings);
    findings.sort_unstable();
    (findings, destinations)
}

fn click_depths(
    root: &Url,
    navigation: &BTreeMap<Url, BTreeSet<Url>>,
    destinations: &Edges,
) -> BTreeMap<Url, usize> {
    let mut queue = VecDeque::from([(root, 0)]);
    let mut depths = BTreeMap::new();
    while let Some((url, depth)) = queue.pop_front() {
        if depths.contains_key(url) {
            continue;
        }
        depths.insert(url.clone(), depth);
        if let Some(links) = navigation.get(url) {
            queue.extend(
                links
                    .iter()
                    .map(|next| (destinations.get(next).unwrap_or(next), depth + 1)),
            );
        }
    }
    depths
}

// Each URL has at most one successor. Cache completed paths to avoid walking shared tails again.
fn paths(
    edges: &Edges,
    chain_rule: &str,
    loop_rule: &str,
    mut findings: Option<&mut Vec<Finding>>,
) -> Edges {
    let mut resolved = Edges::new();
    for start in edges.keys() {
        let mut path = Vec::new();
        let mut positions = BTreeMap::new();
        let mut current = start;
        let terminal = loop {
            let Some(next) = edges.get(current) else {
                break current.clone();
            };
            if let Some(end) = resolved.get(current) {
                break end.clone();
            }
            if let Some(index) = positions.insert(current, path.len()) {
                for member in path.drain(index..) {
                    if let Some(out) = &mut findings {
                        out.push(Finding::new(
                            member,
                            loop_rule,
                            format!("Points to {} in cycle", target_label(&edges[member])),
                        ));
                    }
                    resolved.insert(Url::clone(member), current.clone());
                }
                break current.clone();
            }
            path.push(current);
            current = next;
        };
        for url in path {
            let next = &edges[url];
            if let Some(out) = &mut findings
                && let Some(after) = edges.get(next)
            {
                out.push(Finding::new(
                    url,
                    chain_rule,
                    format!("{} -> {}", target_label(next), target_label(after)),
                ));
            }
            resolved.insert(url.clone(), terminal.clone());
        }
    }
    resolved
}

fn languages(url: &Url, page: &Page, responses: &Responses<'_>, findings: &mut Vec<Finding>) {
    if page.hreflang.is_empty() {
        return;
    }
    if !page.hreflang.values().any(|target| key(target) == *url) {
        findings.push(Finding::new(
            url,
            "hreflang.missing-self",
            "No self-reference",
        ));
    }
    for (language, target) in &page.hreflang {
        let target = key(target);
        if target == *url {
            continue;
        }
        let Some(response) = responses.get(&target) else {
            continue;
        };
        let evidence = format!("{language} -> {target}");
        if http::is_redirect(response.status) {
            findings.push(Finding::new(url, "hreflang.redirect", evidence));
            continue;
        }
        let Some(other) = html(response) else {
            continue;
        };
        if other.noindex {
            findings.push(Finding::new(url, "hreflang.noindex", &evidence));
        }
        if let Some(canonical) = alternate(&target, other) {
            findings.push(Finding::new(
                url,
                "hreflang.non-canonical",
                format!("{evidence} canonicalizes to {}", target_label(&canonical)),
            ));
        }
        if !other.hreflang.values().any(|back| key(back) == *url) {
            findings.push(Finding::new(url, "hreflang.missing-return", &evidence));
        }
        let mut codes = other
            .hreflang
            .iter()
            .filter(|(code, dest)| !code.eq_ignore_ascii_case("x-default") && key(dest) == target)
            .map(|(code, _)| code.as_str());
        if !language.eq_ignore_ascii_case("x-default")
            && let Some(first) = codes.next()
            && !first.eq_ignore_ascii_case(language)
            && !codes.any(|code| code.eq_ignore_ascii_case(language))
        {
            findings.push(Finding::new(
                url,
                "hreflang.conflicting-language",
                format!("{evidence} identifies itself as {first}"),
            ));
        }
    }
}

fn duplicates(
    responses: &Responses,
    indexable: &BTreeSet<&Url>,
    options: &Options,
    findings: &mut Vec<Finding>,
) {
    let mut groups = BTreeMap::new();
    for (url, response) in responses {
        let Some(page) = html(response) else { continue };
        let eligible = indexable.contains(url);
        let include = |rule| eligible || enabled(options, rule, "include_nonindexable");
        for (rule, value) in [
            ("duplicate.title", &page.title),
            ("duplicate.description", &page.description),
            ("duplicate.h1", &page.h1),
        ] {
            if !include(rule) {
                continue;
            }
            let normalized = value
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            if !normalized.is_empty() {
                groups
                    .entry((rule, normalized))
                    .or_insert_with(Vec::new)
                    .push(url);
            }
        }
        if page.content_hash != 0 && include("duplicate.content") {
            groups
                .entry(("duplicate.content", page.content_hash.to_string()))
                .or_default()
                .push(url);
        }
    }
    for ((rule, _), urls) in groups {
        if urls.len() < 2 {
            continue;
        }
        for url in &urls {
            let peer = if *url == urls[0] { urls[1] } else { urls[0] };
            findings.push(Finding::new(
                url,
                rule,
                format!("{} pages including {peer}", urls.len()),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Link;

    fn url(path: &str) -> Url {
        Url::parse("https://example.org/")
            .unwrap()
            .join(path)
            .unwrap()
    }

    fn page(links: &[&str]) -> Page {
        Page {
            links: links
                .iter()
                .map(|path| Link {
                    kind: "a".into(),
                    url: url(path),
                    text: String::new(),
                })
                .collect(),
            ..Page::default()
        }
    }

    fn add(site: &mut Site, path: &str, page: Page) {
        site.responses.insert(
            url(path),
            Response {
                status: 200,
                page: Some(page),
                ..Response::default()
            },
        );
    }

    fn redirect(site: &mut Site, path: &str, dest: &str) {
        site.responses.insert(
            url(path),
            Response {
                status: 301,
                location: Some(url(dest)),
                ..Response::default()
            },
        );
    }

    fn affected(findings: &[Finding], rule: &str) -> Vec<Url> {
        findings
            .iter()
            .filter(|f| f.rule == rule)
            .map(|f| url(&f.url))
            .collect()
    }

    #[test]
    fn navigation_counts_clicks_and_distinguishes_disconnected_groups() {
        let mut site = Site::default();
        redirect(&mut site, "/", "/start");
        let mut start = page(&["/a", "/old#one", "/old#two", "/old#one"]);
        for kind in ["image", "canonical", "hreflang", "script", "stylesheet"] {
            start.links.push(Link {
                kind: kind.into(),
                url: url("/alone"),
                text: String::new(),
            });
        }
        add(&mut site, "/start", start);
        add(&mut site, "/a", page(&["/b"]));
        redirect(&mut site, "/old", "/b");
        add(&mut site, "/b", page(&["/c#section"]));
        add(&mut site, "/c", page(&["/a"]));
        add(&mut site, "/alone", page(&["/alone#top"]));
        add(&mut site, "/x", page(&["/y"]));
        add(&mut site, "/y", page(&["/x"]));
        add(&mut site, "https://other.example/", page(&["/alone"]));
        let options = Options::from([("graph.depth".into(), toml::from_str("max = 1").unwrap())]);
        let f = analyze(&url("/"), &site, &options);
        assert_eq!(affected(&f, "graph.depth"), [url("/c")]);
        assert_eq!(affected(&f, "graph.orphan"), [url("/alone")]);
        assert_eq!(affected(&f, "graph.unreachable"), [url("/x"), url("/y")]);
        let redirects: Vec<_> = f
            .into_iter()
            .filter(|item| item.rule == "redirect.internal-link")
            .collect();
        assert_eq!(
            redirects,
            ["one", "two"].map(|id| Finding::new(
                url("/start"),
                "redirect.internal-link",
                format!("https://example.org/old#{id} (HTTP 301 -> https://example.org/b#{id})"),
            ))
        );
    }

    #[test]
    fn internal_redirects_match_the_first_response_even_when_the_destination_succeeds() {
        let mut site = Site::default();
        let statuses = [200, 204, 206, 300, 301, 302, 303, 304, 307, 308, 404, 503];
        let mut source = page(&["/unknown", "https://elsewhere.test/old"]);
        redirect(&mut site, "https://elsewhere.test/old", "/final");
        for status in statuses {
            let target = url(&format!("/go?s={status}"));
            source.links.push(Link {
                kind: "a".into(),
                url: target.clone(),
                text: String::new(),
            });
            site.responses.insert(
                target,
                Response {
                    status,
                    location: Some(url("/final")),
                    ..Default::default()
                },
            );
        }
        add(&mut site, "/", source);
        add(&mut site, "/final", page(&[]));

        for (permanent_only, expected) in [
            (false, vec![301, 302, 303, 307, 308]),
            (true, vec![301, 308]),
        ] {
            let options = toml::from_str(&format!(
                "['redirect.internal-link']\npermanent_only = {permanent_only}"
            ))
            .unwrap();
            let found: Vec<_> = analyze(&url("/"), &site, &options)
                .into_iter()
                .filter(|f| f.rule == "redirect.internal-link")
                .map(|f| f.evidence)
                .collect();
            let expected: Vec<_> = expected.into_iter().map(|status| {
                format!("https://example.org/go?s={status} (HTTP {status} -> https://example.org/final)")
            }).collect();
            assert_eq!(found, expected);
        }
    }

    #[test]
    fn evidence_respects_explicit_fragments_and_does_not_disclose_redirect_secrets() {
        let mut site = Site::default();
        add(&mut site, "/", page(&["/old#start", "/invalid", "/go"]));
        redirect(&mut site, "/old", "/new?token=secret#end");
        redirect(&mut site, "/invalid", "https://user:secret@example.org/new");
        redirect(&mut site, "/go", "https://elsewhere.test/welcome");
        let found: Vec<_> = analyze(&url("/"), &site, &Options::new())
            .into_iter()
            .filter(|f| f.rule == "redirect.internal-link")
            .map(|f| f.evidence)
            .collect();
        assert_eq!(
            found,
            [
                "https://example.org/go (HTTP 301 -> https://elsewhere.test/welcome)",
                "https://example.org/invalid (HTTP 301, no usable Location)",
                "https://example.org/old#start (HTTP 301 -> https://example.org/new?[redacted]#end)",
            ]
        );
    }

    #[test]
    fn verified_redirects_report_only_terminal_missing_or_gone_responses() {
        let mut site = Site::default();
        redirect(&mut site, "/a", "/old#section");
        redirect(&mut site, "/b", "/old");
        redirect(&mut site, "/old", "/missing?token=secret#end");
        site.responses.get_mut(&url("/old")).unwrap().status = 308;
        let mut expected = Edges::new();
        for start in ["/a", "/b", "/old"] {
            expected.insert(url(start), url("/missing?token=secret"));
        }
        for (path, status) in [
            ("/missing?token=secret", 404),
            ("/gone", 410),
            ("/ok", 200),
            ("/busy", 503),
            ("/login", 401),
            ("/limited", 429),
        ] {
            site.responses.insert(
                url(path),
                Response {
                    status,
                    ..Response::default()
                },
            );
            if status != 404 {
                let start = format!("/to{path}");
                redirect(&mut site, &start, path);
                expected.insert(url(&start), url(path));
            }
        }
        assert_eq!(redirect_destinations(&url("/"), &site), expected);
        let f = analyze(&url("/"), &site, &Options::new());
        assert_eq!(affected(&f, "redirect.chain"), [url("/a"), url("/b")]);
        assert_eq!(
            affected(&f, "redirect.broken-target"),
            [url("/a"), url("/b"), url("/old"), url("/to/gone")]
        );
        assert!(f.iter().all(|item| !item.evidence.contains("secret")));
        assert!(f.iter().any(|item| item.rule == "redirect.broken-target"
            && item.evidence
                == "https://example.org/old (HTTP 308) ends at https://example.org/missing (HTTP 404)"));
        assert!(f.iter().any(|item| item.rule == "redirect.broken-target"
            && item.evidence == "https://example.org/a (HTTP 301) ends at https://example.org/missing (HTTP 404)"));
    }

    #[test]
    fn incomplete_or_unsafe_redirects_never_confirm_a_destination() {
        let mut site = Site::default();
        for (start, end) in [
            ("/in", "/loop"),
            ("/loop", "/loop"),
            ("/unknown", "/unseen"),
            ("/off", "https://other.test/back"),
            ("https://other.test/back", "/dead"),
            ("/unsafe", "https://user:secret@example.org/dead"),
            ("/blocked", "/dead"),
            ("/via", "/blocked"),
            ("/restricted", "/private"),
            ("/fetch", "/error"),
            ("/blank", "/blank"),
            ("https://user:secret@example.org/start", "/dead"),
        ] {
            redirect(&mut site, start, end);
        }
        site.responses
            .get_mut(&url("/blank"))
            .unwrap()
            .headers
            .insert("location".into(), " ".into());
        site.responses.insert(
            url("/invalid"),
            Response {
                status: 302,
                ..Response::default()
            },
        );
        site.robots_blocked
            .extend([url("/blocked"), url("/private")]);
        for target in [
            "/dead",
            "/private",
            "https://user:secret@example.org/dead",
            "/error",
        ] {
            site.responses.insert(
                url(target),
                Response {
                    status: 404,
                    error: (target == "/error").then(|| "failure".into()),
                    ..Response::default()
                },
            );
        }
        assert!(redirect_destinations(&url("/"), &site).is_empty());
        let f = analyze(&url("/"), &site, &Options::new());
        assert_eq!(
            affected(&f, "redirect.invalid-target"),
            [url("/blank"), url("/invalid"), url("/unsafe")]
        );
        assert!(affected(&f, "redirect.broken-target").is_empty());
        assert_eq!(affected(&f, "redirect.loop"), [url("/loop")]);
    }

    #[test]
    fn noncanonical_links_require_a_verified_self_canonical_and_distinct_plain_hrefs() {
        let mut site = Site::default();
        let source = page(&[
            "/alias",
            "/alias",
            "/other",
            "/hidden",
            "/unverified",
            "/chain",
            "/query",
            "/fragment",
            "/outside",
            "/missing",
            "/to-hidden",
        ]);
        add(&mut site, "/", source.clone());
        add(&mut site, "/second", page(&["/alias"]));
        add(
            &mut site,
            "/excluded",
            Page {
                noindex: true,
                ..source
            },
        );
        add(
            &mut site,
            "/variants",
            page(&["/alias#part", "/alias?sort=name"]),
        );
        for (path, canonical) in [
            ("/alias", "/final"),
            ("/other", "/final"),
            ("/alias?sort=name", "/final"),
            ("/hidden", "/final"),
            ("/to-hidden", "/private"),
            ("/private", "/private"),
            ("/unverified", "/plain"),
            ("/chain", "/alias"),
            ("/query", "/final?query"),
            ("/fragment", "/final#part"),
            ("/outside", "https://other.test/"),
            ("https://other.test/", "https://other.test/"),
            ("/missing", "/unknown"),
            ("/final", "/final"),
            ("/final?query", "/final?query"),
        ] {
            add(
                &mut site,
                path,
                Page {
                    canonical: Some(url(canonical)),
                    noindex: matches!(path, "/private" | "/hidden"),
                    ..Page::default()
                },
            );
        }
        add(&mut site, "/plain", page(&[]));
        let f = analyze(&url("/"), &site, &Options::new());
        let pairs: Vec<_> = f
            .iter()
            .filter(|f| f.rule == "link.noncanonical")
            .map(|f| (url(&f.url), f.evidence.as_str()))
            .collect();
        let alias = "https://example.org/alias declares https://example.org/final";
        assert_eq!(
            pairs,
            [
                (url("/"), alias),
                (
                    url("/"),
                    "https://example.org/other declares https://example.org/final"
                ),
                (url("/second"), alias),
            ]
        );
        assert!(
            RULES
                .iter()
                .any(|r| r.id == "link.noncanonical" && !r.recommended && r.severity == "info")
        );
    }

    #[test]
    fn incomplete_paths_preserve_verified_hops_only() {
        let mut site = Site::default();
        redirect(&mut site, "/", "/old");
        redirect(&mut site, "/old", "/unknown");
        for (path, dest) in [("/a", "/b"), ("/b", "/unknown")] {
            add(
                &mut site,
                path,
                Page {
                    canonical: Some(url(dest)),
                    ..Page::default()
                },
            );
        }
        add(&mut site, "/x", page(&["/y"]));
        add(&mut site, "/y", page(&["/x"]));
        let f = analyze(&url("/"), &site, &Options::new());
        assert_eq!(affected(&f, "redirect.chain"), [url("/")]);
        assert_eq!(affected(&f, "canonical.chain"), [url("/a")]);
        assert_eq!(f.len(), 2);
    }

    #[test]
    fn canonical_failures_identify_the_source_without_exposing_target_secrets() {
        for (status, failed, reason) in [
            (404, false, "HTTP 404"),
            (503, false, "HTTP 503"),
            (0, true, "fetch failed"),
            (200, true, "fetch failed (HTTP 200)"),
        ] {
            let mut site = Site::default();
            let target = url("https://user:secret@example.org/target?token=secret#section");
            add(
                &mut site,
                "/source",
                Page {
                    canonical: Some(target.clone()),
                    ..Page::default()
                },
            );
            site.responses.insert(
                key(&target),
                Response {
                    status,
                    error: failed.then(|| "private error".into()),
                    ..Response::default()
                },
            );
            assert_eq!(
                analyze(&url("/source"), &site, &Options::new()),
                [Finding::new(
                    url("/source"),
                    "canonical.unavailable",
                    format!("https://example.org/target: {reason}")
                )]
            );
        }
    }

    #[test]
    fn related_findings_omit_sensitive_canonical_target_details() {
        let mut site = Site::default();
        for (source, target) in [
            ("/", "/middle"),
            (
                "/middle",
                "https://user:secret@example.org/end?token=secret",
            ),
        ] {
            add(
                &mut site,
                source,
                Page {
                    canonical: Some(url(target)),
                    ..Page::default()
                },
            );
        }
        site.sitemap.insert(url("/middle"));
        site.robots_blocked
            .insert(url("https://user:secret@example.org/end?token=secret"));
        let findings = analyze(&url("/"), &site, &Options::new());
        assert_eq!(affected(&findings, "canonical.chain"), [url("/")]);
        assert_eq!(
            affected(&findings, "sitemap.non-canonical"),
            [url("/middle")]
        );
        assert_eq!(affected(&findings, "canonical.blocked"), [url("/middle")]);
        assert!(findings.iter().all(|f| !f.evidence.contains("secret")));
    }

    #[test]
    fn canonical_blocking_requires_explicit_same_origin_evidence() {
        let mut site = Site::default();
        for (source, target) in [
            ("/source", "/restricted?token=secret#top"),
            ("/other", "/restricted"),
            ("/external", "https://other.example/restricted"),
            ("/outside", "https://other.example/error"),
        ] {
            add(
                &mut site,
                source,
                Page {
                    canonical: Some(url(target)),
                    ..Page::default()
                },
            );
        }
        site.robots_blocked.extend([
            url("/restricted?token=secret"),
            url("https://other.example/restricted"),
        ]);
        site.responses.insert(
            url("https://other.example/error"),
            Response {
                status: 500,
                ..Response::default()
            },
        );
        assert_eq!(
            analyze(&url("/source"), &site, &Options::new()),
            [Finding::new(
                url("/source"),
                "canonical.blocked",
                "https://example.org/restricted: blocked by robots.txt"
            )]
        );
    }

    #[test]
    fn loops_exclude_feeders_and_self_canonicals() {
        let mut site = Site::default();
        for (path, dest) in [("/a", "/b"), ("/b", "/c"), ("/c", "/b"), ("/d", "/d")] {
            redirect(&mut site, path, dest);
            add(
                &mut site,
                &format!("/pages{path}"),
                Page {
                    canonical: Some(url(&format!("/pages{dest}"))),
                    ..Page::default()
                },
            );
        }
        let f = analyze(&url("/pages/d"), &site, &Options::new());
        assert_eq!(
            affected(&f, "redirect.loop"),
            [url("/b"), url("/c"), url("/d")]
        );
        assert_eq!(
            affected(&f, "canonical.loop"),
            [url("/pages/b"), url("/pages/c")]
        );
        assert_eq!(affected(&f, "redirect.chain"), [url("/a")]);
        assert_eq!(affected(&f, "canonical.chain"), [url("/pages/a")]);
        assert_eq!(f.len(), 7);
    }

    #[test]
    fn duplicates_compare_only_indexable_internal_pages() {
        let mut site = Site::default();
        let original = Page {
            title: "Some Title".into(),
            description: "A description".into(),
            h1: "Heading".into(),
            content_hash: 42,
            ..page(&["/copy", "/1", "/2"])
        };
        add(&mut site, "/", original.clone());
        add(
            &mut site,
            "/copy",
            Page {
                title: " SOME\n title ".into(),
                ..original.clone()
            },
        );
        add(&mut site, "/1", page(&[]));
        add(&mut site, "/2", page(&[]));
        add(&mut site, "http://example.org/", original.clone());
        add(
            &mut site,
            "/private",
            Page {
                noindex: true,
                ..original.clone()
            },
        );
        add(
            &mut site,
            "/alias",
            Page {
                canonical: Some(url("/")),
                ..original
            },
        );
        let f = analyze(&url("/"), &site, &Options::new());
        for field in ["title", "description", "h1", "content"] {
            assert_eq!(
                affected(&f, &format!("duplicate.{field}")),
                [url("/"), url("/copy")]
            );
        }
        assert_eq!(f.len(), 8);
    }

    #[test]
    fn sitemap_and_alternates_use_observed_target_state() {
        let mut site = Site::default();
        let mut home = page(&[]);
        for (lang, path) in [
            ("fr", "/fr"),
            ("de", "/old"),
            ("es", "/unknown"),
            ("it", "https://other.example/"),
        ] {
            home.hreflang.insert(lang.into(), url(path));
        }
        add(&mut site, "/", home);
        add(&mut site, "https://other.example/", page(&[]));
        redirect(&mut site, "/old", "/");
        add(
            &mut site,
            "/fr",
            Page {
                noindex: true,
                canonical: Some(url("/old")),
                hreflang: BTreeMap::from([("fr-CA".into(), url("/fr"))]),
                ..Page::default()
            },
        );
        add(
            &mut site,
            "/alias",
            Page {
                canonical: Some(url("/fr")),
                ..Page::default()
            },
        );
        site.sitemap
            .extend([url("/fr"), url("/old"), url("/unknown")]);
        let f = analyze(&url("/"), &site, &Options::new());
        for rule in [
            "hreflang.missing-self",
            "hreflang.missing-return",
            "hreflang.conflicting-language",
            "hreflang.redirect",
            "hreflang.non-canonical",
            "hreflang.noindex",
            "sitemap.missing",
        ] {
            assert_eq!(affected(&f, rule), [url("/")], "{rule}");
        }
        for rule in [
            "sitemap.noindex",
            "sitemap.non-canonical",
            "canonical.redirect",
        ] {
            assert_eq!(affected(&f, rule), [url("/fr")]);
        }
        assert_eq!(affected(&f, "sitemap.redirect"), [url("/old")]);
        assert_eq!(affected(&f, "canonical.noindex"), [url("/alias")]);
        assert_eq!(affected(&f, "canonical.chain"), [url("/alias")]);
        assert_eq!(f.len(), 13);
        assert!(
            f.iter()
                .all(|item| item.severity.is_empty()
                    && RULES.iter().any(|rule| rule.id == item.rule))
        );
    }

    #[test]
    fn incomplete_sitemaps_suppress_only_missing_entries() {
        let mut site = Site::default();
        add(&mut site, "/", page(&["/old"]));
        redirect(&mut site, "/old", "/");
        site.sitemap.insert(url("/old"));
        let root = url("/");
        let options = Options::new();
        let mut complete = analyze(&root, &site, &options);
        assert_eq!(affected(&complete, "sitemap.missing"), [url("/")]);
        assert_eq!(affected(&complete, "sitemap.redirect"), [url("/old")]);
        assert_eq!(affected(&complete, "redirect.internal-link"), [url("/")]);
        complete.retain(|finding| finding.rule != "sitemap.missing");
        assert_eq!(
            analyze_with_coverage(&root, &site, &options, false),
            complete
        );
    }

    #[test]
    fn staging_options_are_independent_for_each_rule() {
        let mut site = Site::default();
        let original = Page {
            title: "Same".into(),
            description: "Description".into(),
            h1: "Heading".into(),
            content_hash: 42,
            ..page(&["/linked"])
        };
        add(&mut site, "/", original.clone());
        add(
            &mut site,
            "/alias",
            Page {
                canonical: Some(url("https://other.example/")),
                ..original.clone()
            },
        );
        add(
            &mut site,
            "/hidden",
            Page {
                noindex: true,
                ..original.clone()
            },
        );
        add(
            &mut site,
            "/linked",
            Page {
                noindex: true,
                ..page(&[])
            },
        );
        add(&mut site, "https://other.example/", original);
        site.sitemap.insert(url("/"));
        let mut options: Options = toml::from_str(
            r#"
            ["graph.depth"]
            max = 0
            ["graph.orphan"]
            include_nonindexable = false
        "#,
        )
        .unwrap();
        assert!(analyze(&url("/"), &site, &options).is_empty());
        for rule in [
            "graph.orphan",
            "duplicate.title",
            "duplicate.description",
            "duplicate.h1",
            "duplicate.content",
        ] {
            options.insert(
                rule.into(),
                toml::from_str("include_nonindexable = true").unwrap(),
            );
            let f = analyze(&url("/"), &site, &options);
            let mut expected = vec![url("/alias"), url("/hidden")];
            if rule != "graph.orphan" {
                expected.insert(0, url("/"));
            }
            assert_eq!(affected(&f, rule), expected);
            assert_eq!(f.len(), expected.len());
            options.remove(rule);
        }
    }

    #[test]
    fn suppress_noindex_targets_only_on_explicitly_configured_all_noindex_sites() {
        let mut site = Site::default();
        let hidden = Page {
            noindex: true,
            ..Page::default()
        };
        add(
            &mut site,
            "/",
            Page {
                canonical: Some(url("/target")),
                ..hidden.clone()
            },
        );
        add(&mut site, "/target", hidden);
        add(&mut site, "https://other.example/", page(&[]));
        let options: Options = toml::from_str(
            r#"["canonical.noindex"]
            ignore_when_all_noindex = true"#,
        )
        .unwrap();
        assert_eq!(
            affected(
                &analyze(&url("/"), &site, &Options::new()),
                "canonical.noindex"
            ),
            [url("/")]
        );
        assert!(analyze(&url("/"), &site, &options).is_empty());
        add(
            &mut site,
            "/other",
            Page {
                canonical: Some(url("https://other.example/")),
                ..Page::default()
            },
        );
        assert_eq!(
            affected(&analyze(&url("/"), &site, &options), "canonical.noindex"),
            [url("/")]
        );
    }
}
