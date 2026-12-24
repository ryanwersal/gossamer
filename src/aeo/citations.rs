//! Compare recorded answer citations with the local crawl.

use crate::{Finding, Options, Response, Rule, Setting, Site, graph, http};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

const MISSING: Rule = Rule::new("citation.missing", "warn", "Answer cites no owned URL");
const WRONG: Rule = Rule::new(
    "citation.wrong-destination",
    "warn",
    "Answer misses the expected topic pages",
)
.settings(&[Setting::Boolean("resolve_redirects")]);
const BROKEN: Rule = Rule::new(
    "citation.broken",
    "error",
    "Cited page returned an HTTP error",
);
const REDIRECT: Rule = Rule::new("citation.redirect", "warn", "Cited URL redirects");
const NOINDEX: Rule = Rule::new("citation.noindex", "warn", "Cited page is marked noindex");
const UNVERIFIED: Rule = Rule::new(
    "citation.unverified",
    "info",
    "Crawl cannot verify the cited page",
);

pub const RULES: &[Rule] = &[MISSING, WRONG, BROKEN, REDIRECT, NOINDEX, UNVERIFIED];

#[derive(Deserialize)]
#[serde(untagged)]
enum Addresses {
    One(String),
    Many(Vec<String>),
}

impl Addresses {
    fn parse(self, root: &Url, expected: bool) -> Result<BTreeSet<Url>> {
        let values = match self {
            Self::One(value) => vec![value],
            Self::Many(values) => values,
        };
        let mut urls = BTreeSet::new();
        for value in values {
            let mut url = Url::parse(value.trim()).context("expected an absolute URL")?;
            validate(&url)?;
            if expected {
                url.set_fragment(None);
            }
            if url.origin() == root.origin() {
                urls.insert(url);
            } else {
                ensure!(!expected, "expected page must share the root origin");
            }
        }
        Ok(urls)
    }
}

fn validate(url: &Url) -> Result<()> {
    ensure!(http::safe(url), "expected HTTP(S) URL without credentials");
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    provider: String,
    query: String,
    #[serde(alias = "url")]
    urls: Addresses,
    #[serde(alias = "expected_url")]
    expected_urls: Option<Addresses>,
    #[serde(rename = "date")]
    _date: Option<String>,
    #[serde(rename = "evidence")]
    _evidence: Option<serde::de::IgnoredAny>,
    #[serde(rename = "metadata")]
    _metadata: Option<serde::de::IgnoredAny>,
}

/// Evaluate each answer independently. Repeated identical findings collapse.
pub fn analyze(root: &Url, site: &Site, observations: &str) -> Result<Vec<Finding>> {
    analyze_with_options(root, site, observations, &Options::new())
}

pub fn analyze_with_options(
    root: &Url,
    site: &Site,
    observations: &str,
    options: &Options,
) -> Result<Vec<Finding>> {
    let destinations = graph::redirect_destinations(root, site);
    analyze_resolved(root, site, observations, options, &destinations)
}

pub(crate) fn analyze_resolved(
    root: &Url,
    site: &Site,
    observations: &str,
    options: &Options,
    destinations: &BTreeMap<Url, Url>,
) -> Result<Vec<Finding>> {
    validate(root)?;
    let mut root = root.clone();
    root.set_fragment(None);
    let answers: Vec<Observation> =
        serde_json::from_str(observations).context("invalid citation observations")?;
    let resolve = options
        .get(WRONG.id)
        .and_then(|settings| settings.get("resolve_redirects"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    let mut findings = BTreeSet::new();
    for (i, answer) in answers.into_iter().enumerate() {
        answer
            .check(&root, site, destinations, resolve, &mut findings)
            .with_context(|| format!("citation observation {}", i + 1))?;
    }
    Ok(findings.into_iter().collect())
}

fn issue(response: &Response) -> Option<(Rule, String)> {
    match response.status {
        401 | 403 | 408 | 429 | 500..=599 => {
            Some((UNVERIFIED, format!("HTTP {}", response.status)))
        }
        400..=499 => Some((BROKEN, format!("HTTP {}", response.status))),
        200..=299 if response.error.is_none() => match &response.page {
            Some(page) if page.noindex => Some((NOINDEX, "page marked noindex".into())),
            Some(_) => None,
            None => Some((UNVERIFIED, "no parsed page".into())),
        },
        _ => Some((UNVERIFIED, "no usable response".into())),
    }
}

impl Observation {
    fn check(
        self,
        root: &Url,
        site: &Site,
        destinations: &BTreeMap<Url, Url>,
        resolve: bool,
        findings: &mut BTreeSet<Finding>,
    ) -> Result<()> {
        let provider = self.provider.trim();
        let query = self.query.trim();
        ensure!(
            !provider.is_empty() && !query.is_empty(),
            "provider and query must be nonempty"
        );
        let owned = self.urls.parse(root, false).context("invalid cited URLs")?;
        let expected = match self.expected_urls {
            Some(values) => {
                let urls = values.parse(root, true).context("invalid expected URLs")?;
                ensure!(!urls.is_empty(), "expected URLs cannot be empty");
                urls
            }
            None => BTreeSet::new(),
        };
        let context = format!("provider={provider:?} query={query:?}");
        let mut emit = |url: &Url, rule: Rule, detail: &str| {
            findings.insert(Finding::new(url, rule.id, format!("{context} {detail}")));
        };
        if owned.is_empty() {
            emit(
                expected.first().unwrap_or(root),
                MISSING,
                "no owned citation",
            );
            return Ok(());
        }
        let mut matched = expected.is_empty();
        for source in &owned {
            let mut url = source.clone();
            url.set_fragment(None);
            matched |= expected.contains(&url);
            if site.robots_blocked.contains(&url) {
                emit(source, UNVERIFIED, "blocked by robots.txt");
                continue;
            }
            let Some(response) = site.responses.get(&url) else {
                emit(source, UNVERIFIED, "not in crawl");
                continue;
            };
            if !http::is_redirect(response.status) {
                if let Some((rule, reason)) = issue(response) {
                    emit(source, rule, &reason);
                }
                continue;
            }

            let detail =
                graph::redirect_evidence(source, response.status, http::location(response));
            emit(source, REDIRECT, &detail);
            let Some(target) = destinations.get(&url) else {
                emit(
                    source,
                    UNVERIFIED,
                    "no verified same-origin redirect destination",
                );
                continue;
            };
            let terminal = &site.responses[target];
            if let Some((rule, reason)) = issue(terminal) {
                let label = &target[..url::Position::AfterPath];
                emit(source, rule, &format!("final {label} ({reason})"));
            } else if resolve {
                matched |= expected.contains(target);
            }
        }
        if !matched {
            let targets = expected
                .iter()
                .map(Url::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            for url in &owned {
                emit(url, WRONG, &format!("expected one of {targets}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Page;
    use serde_json::json;

    fn root() -> Url {
        Url::parse("https://example.org/").unwrap()
    }

    fn check(site: &Site, rows: serde_json::Value) -> Vec<Finding> {
        analyze(&root(), site, &rows.to_string()).unwrap()
    }

    fn redirect(site: &mut Site, from: &str, to: &str) {
        site.responses.insert(
            root().join(from).unwrap(),
            Response {
                status: 308,
                location: Some(root().join(to).unwrap()),
                ..Response::default()
            },
        );
    }

    fn resolved(site: &Site, rows: &serde_json::Value) -> Vec<Finding> {
        let options = toml::from_str(
            r#"
            ["citation.wrong-destination"]
            resolve_redirects = true
        "#,
        )
        .unwrap();
        analyze_with_options(&root(), site, &rows.to_string(), &options).unwrap()
    }

    #[test]
    fn only_opted_in_matching_accepts_a_working_final_page() {
        let mut site = Site::default();
        redirect(&mut site, "old", "middle");
        redirect(&mut site, "middle", "guide?v=2#part");
        site.responses.insert(
            root().join("guide?v=2").unwrap(),
            Response {
                status: 200,
                page: Some(Page::default()),
                ..Response::default()
            },
        );
        let source = root().join("old#intro").unwrap();
        let mut rows = json!([{"provider":"p","query":"q","url":source,
            "expected_urls":[root(), root().join("guide?v=2").unwrap()]}]);
        let exact = check(&site, rows.clone());
        assert_eq!(exact.len(), 2);
        assert!(exact.iter().any(|f| f.rule == WRONG.id));
        let findings = resolved(&site, &rows);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, REDIRECT.id);
        assert_eq!(findings[0].url, source.as_str());
        rows[0]["expected_urls"] = json!([root().join("guide?v=1").unwrap()]);
        assert!(resolved(&site, &rows).iter().any(|f| f.rule == WRONG.id));
        rows[0]["expected_urls"] = json!([source]);
        assert_eq!(check(&site, rows), findings);
    }

    #[test]
    fn final_issues_stay_on_the_citation_and_hide_redirect_queries() {
        for (status, rule) in [
            (404, BROKEN),
            (410, BROKEN),
            (401, UNVERIFIED),
            (403, UNVERIFIED),
            (408, UNVERIFIED),
            (429, UNVERIFIED),
            (503, UNVERIFIED),
            (204, UNVERIFIED),
            (200, NOINDEX),
        ] {
            let mut site = Site::default();
            redirect(&mut site, "old", "end?token=secret");
            site.responses.insert(
                root().join("end?token=secret").unwrap(),
                Response {
                    status,
                    page: (status == 200).then(|| Page {
                        noindex: true,
                        ..Page::default()
                    }),
                    ..Response::default()
                },
            );
            let source = root().join("old").unwrap();
            let findings = check(&site, json!([{"provider":"p","query":"q","url":source}]));
            assert_eq!(findings.len(), 2, "{status}");
            assert!(
                findings
                    .iter()
                    .all(|f| f.url == source.as_str() && !f.evidence.contains("secret"))
            );
            assert!(findings.iter().any(|f| f.rule == REDIRECT.id));
            assert!(
                findings
                    .iter()
                    .any(|f| f.rule == rule.id && f.evidence.contains("/end"))
            );
        }
    }

    #[test]
    fn unverified_redirects_are_owned_but_cannot_satisfy_a_different_expected_url() {
        let mut site = Site::default();
        redirect(&mut site, "old", "end");
        let end = root().join("end").unwrap();
        let rows = json!([{"provider":"p","query":"q","url":root().join("old").unwrap(),"expected_url":end}]);
        let check_unresolved = |site: &Site| {
            let findings = resolved(site, &rows);
            assert_eq!(findings.len(), 3);
            for rule in [REDIRECT, UNVERIFIED, WRONG] {
                assert!(findings.iter().any(|f| f.rule == rule.id), "{findings:?}");
            }
        };
        check_unresolved(&site);
        redirect(&mut site, "end", "old");
        check_unresolved(&site);
        redirect(&mut site, "end", "https://other.test/");
        check_unresolved(&site);
        site.responses.get_mut(&end).unwrap().location = None;
        check_unresolved(&site);
        site.responses.insert(
            end.clone(),
            Response {
                status: 404,
                ..Response::default()
            },
        );
        site.robots_blocked.insert(end.clone());
        check_unresolved(&site);
        let direct = check(&site, json!([{"provider":"p","query":"q","url":end}]));
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].rule, UNVERIFIED.id);
        site.robots_blocked.clear();
        let findings = resolved(&site, &rows);
        assert!(findings.iter().any(|f| f.rule == BROKEN.id));
        assert!(findings.iter().any(|f| f.rule == WRONG.id));
    }

    #[test]
    fn external_and_empty_answers_are_missing() {
        let findings = check(
            &Site::default(),
            json!([
                {"provider":"a","query":"one","urls":[]},
                {"provider":"a","query":"two","url":"https://example.org.other.test/","expected_url":"https://example.org/topic"}
            ]),
        );
        assert_eq!(findings.len(), 2);
        assert!(
            findings
                .iter()
                .all(|f| f.rule == "citation.missing" && f.severity.is_empty())
        );
        assert_eq!(findings[1].url, "https://example.org/topic");
    }

    #[test]
    fn matching_any_expected_page_suffices_and_fragments_are_ignored() {
        let mut site = Site::default();
        site.responses.insert(
            root(),
            Response {
                status: 200,
                page: Some(Page::default()),
                ..Response::default()
            },
        );
        let mut row = json!({"provider":"p","query":"q","urls":["https://example.org/#part","https://other.test/"],"expected_urls":["https://example.org/other","https://example.org/"]});
        assert!(check(&site, json!([row])).is_empty());
        row["expected_urls"] = json!(["https://example.org/?topic=1"]);
        let findings = check(&site, json!([row]));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "citation.wrong-destination");
        assert!(findings[0].evidence.contains("?topic=1"));
    }

    #[test]
    fn classifies_only_observed_crawl_results() {
        for (status, rule) in [
            (404, "citation.broken"),
            (503, "citation.unverified"),
            (200, "citation.noindex"),
            (0, "citation.unverified"),
            (403, "citation.unverified"),
            (429, "citation.unverified"),
            (204, "citation.unverified"),
        ] {
            let mut site = Site::default();
            site.responses.insert(
                root(),
                Response {
                    status,
                    page: (status == 200).then(|| Page {
                        noindex: true,
                        ..Page::default()
                    }),
                    ..Response::default()
                },
            );
            let findings = check(&site, json!([{"provider":"p","query":"q","url":root()}]));
            assert_eq!(findings.len(), 1);
            assert_eq!(findings[0].rule, rule);
        }
    }

    #[test]
    fn stable_across_reordering_duplicate_citations_and_metadata() {
        let site = Site::default();
        let a = json!({"provider":"p","query":"q","urls":[root(),"https://example.org/b"],"date":"2026-01-01"});
        let b = json!({"provider":"p","query":"q","urls":["https://example.org/b",root(),root()],"date":"2026-01-02","evidence":"notes","metadata":{"model":"v2"}});
        let findings = check(&site, json!([a]));
        assert_eq!(findings.len(), 2);
        assert!(findings.iter().all(|f| f.rule == "citation.unverified"));
        assert_eq!(findings, check(&site, json!([b, a])));
    }

    #[test]
    fn root_fragments_and_redirect_credentials_stay_out_of_reports() {
        let mut site = Site::default();
        site.responses.insert(
            root(),
            Response {
                status: 302,
                location: Some(Url::parse("https://user:secret@example.org/next").unwrap()),
                ..Response::default()
            },
        );
        let rows = json!([
            {"provider":"p","query":"q","urls":[]},
            {"provider":"p","query":"q","url":root()}
        ]);
        let findings = analyze(&root().join("#a").unwrap(), &site, &rows.to_string()).unwrap();
        assert_eq!(findings, check(&site, rows));
        assert_eq!(findings.len(), 3);
        assert!(findings.iter().all(|f| !f.evidence.contains("secret")));
    }

    #[test]
    fn rejects_invalid_inputs_instead_of_reporting_missing() {
        for row in [
            json!({"provider":"p","query":"q"}),
            json!({"provider":" ","query":"q","urls":[]}),
            json!({"provider":"p","query":"q","url":"/relative"}),
            json!({"provider":"p","query":"q","url":"file:///page"}),
            json!({"provider":"p","query":"q","urls":[],"expected_urls":[]}),
            json!({"provider":"p","query":"q","urls":[],"expected_url":"https://other.test/"}),
        ] {
            assert!(analyze(&root(), &Site::default(), &json!([row]).to_string()).is_err());
        }
    }
}
