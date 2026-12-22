//! Compare recorded answer citations with the local crawl.

use crate::{Finding, Rule, Site};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::BTreeSet;
use url::Url;

const MISSING: Rule = Rule::new("citation.missing", "warn", "Answer cites no owned URL");
const WRONG: Rule = Rule::new(
    "citation.wrong-destination",
    "warn",
    "Answer misses the expected topic pages",
);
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
            url.set_fragment(None);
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
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none(),
        "expected HTTP(S) URL without credentials"
    );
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
    validate(root)?;
    let mut root = root.clone();
    root.set_fragment(None);
    let answers: Vec<Observation> =
        serde_json::from_str(observations).context("invalid citation observations")?;
    let mut findings = BTreeSet::new();
    for (i, answer) in answers.into_iter().enumerate() {
        answer
            .check(&root, site, &mut findings)
            .with_context(|| format!("citation observation {}", i + 1))?;
    }
    Ok(findings.into_iter().collect())
}

impl Observation {
    fn check(self, root: &Url, site: &Site, findings: &mut BTreeSet<Finding>) -> Result<()> {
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
        if !expected.is_empty() && owned.is_disjoint(&expected) {
            let targets = expected
                .iter()
                .map(Url::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            for url in &owned {
                emit(url, WRONG, &format!("expected one of {targets}"));
            }
        }
        for url in owned {
            let Some(response) = site.responses.get(&url) else {
                emit(&url, UNVERIFIED, "not in crawl");
                continue;
            };
            match response.status {
                status if crate::http::is_redirect(status) => {
                    match response
                        .location
                        .as_ref()
                        .filter(|target| validate(target).is_ok())
                    {
                        Some(target) => emit(&url, REDIRECT, &format!("redirects to {target}")),
                        None => emit(
                            &url,
                            REDIRECT,
                            "redirect without a reportable HTTP(S) target",
                        ),
                    }
                }
                401 | 403 | 429 => emit(&url, UNVERIFIED, "access restricted or rate limited"),
                400..=599 => emit(&url, BROKEN, &format!("HTTP {}", response.status)),
                200..=299 if response.error.is_none() => match &response.page {
                    Some(page) if page.noindex => emit(&url, NOINDEX, "page marked noindex"),
                    Some(_) => {}
                    None => emit(&url, UNVERIFIED, "no parsed page"),
                },
                _ => emit(&url, UNVERIFIED, "no usable response"),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Page, Response};
    use serde_json::json;

    fn root() -> Url {
        Url::parse("https://example.org/").unwrap()
    }

    fn check(site: &Site, rows: serde_json::Value) -> Vec<Finding> {
        analyze(&root(), site, &rows.to_string()).unwrap()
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
            (503, "citation.broken"),
            (301, "citation.redirect"),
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
                    location: (status == 301).then(|| root().join("new").unwrap()),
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
        assert_eq!(findings.len(), 2);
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
