//! Join offline page metrics to existing diagnostics without changing severity.

use crate::{Finding, http};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Number;
use std::collections::BTreeMap;
use url::Url;

#[derive(Clone, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
struct Period {
    start: String,
    end: String,
}

impl Period {
    fn validate(&self) -> Result<()> {
        for value in [&self.start, &self.end] {
            let parsed = value
                .parse::<toml::value::Datetime>()
                .context("invalid period date")?;
            ensure!(
                parsed.date.is_some_and(|date| date.year > 0)
                    && parsed.time.is_none()
                    && parsed.to_string() == *value,
                "expected a valid YYYY-MM-DD date"
            );
        }
        ensure!(self.start <= self.end, "period ends before it starts");
        Ok(())
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "camelCase")]
enum Scope {
    Overall,
    GenerativeAi,
}

#[derive(Clone, Copy, Deserialize, Serialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "camelCase")]
enum SearchType {
    Web,
    Image,
    Video,
    News,
    Discover,
    GoogleNews,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GoogleRow {
    keys: [Url; 1],
    clicks: Number,
    impressions: Number,
    #[serde(rename = "ctr")]
    _ctr: Option<f64>,
    #[serde(rename = "position")]
    _position: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BingRow {
    url: Url,
    citations: u64,
}

#[derive(Deserialize)]
#[serde(tag = "source", rename_all = "lowercase", deny_unknown_fields)]
enum Export {
    Gsc {
        period: Period,
        scope: Scope,
        search_type: SearchType,
        rows: Vec<GoogleRow>,
    },
    Bing {
        period: Period,
        rows: Vec<BingRow>,
    },
}

#[derive(Serialize)]
#[serde(tag = "source", rename_all = "lowercase")]
enum Metrics {
    Gsc {
        scope: Scope,
        search_type: SearchType,
        clicks: Number,
        impressions: Number,
    },
    Bing {
        citations: u64,
    },
}

#[derive(Serialize)]
struct Observation {
    period: Period,
    #[serde(flatten)]
    metrics: Metrics,
}

impl Observation {
    fn key(&self) -> (&Period, Option<(Scope, SearchType)>) {
        let series = match &self.metrics {
            Metrics::Gsc {
                scope, search_type, ..
            } => Some((*scope, *search_type)),
            Metrics::Bing { .. } => None,
        };
        (&self.period, series)
    }

    fn active(&self) -> bool {
        match &self.metrics {
            Metrics::Gsc {
                clicks,
                impressions,
                ..
            } => [clicks, impressions]
                .iter()
                .any(|n| n.as_f64().is_some_and(|v| v > 0.0)),
            Metrics::Bing { citations } => *citations > 0,
        }
    }
}

fn page_key(mut url: Url) -> Result<String> {
    ensure!(
        http::safe(&url),
        "expected an HTTP(S) page URL without credentials"
    );
    url.set_fragment(None);
    Ok(url.into())
}

pub struct Visibility(BTreeMap<String, Vec<Observation>>);

/// Validate the entire file, including rows that may have no matching findings.
pub fn parse(input: &str) -> Result<Visibility> {
    let exports: Vec<Export> = serde_json::from_str(input).context("invalid visibility JSON")?;
    ensure!(
        !exports.is_empty(),
        "expected at least one visibility export"
    );
    let mut data = Visibility(BTreeMap::new());
    for (i, export) in exports.into_iter().enumerate() {
        data.import(export)
            .with_context(|| format!("visibility export {}", i + 1))?;
    }
    for rows in data.0.values_mut() {
        rows.sort_unstable_by(|a, b| a.key().cmp(&b.key()));
        ensure!(
            !rows.windows(2).any(|pair| pair[0].key() == pair[1].key()),
            "duplicate visibility row for page, period and series"
        );
    }
    Ok(data)
}

impl Visibility {
    fn import(&mut self, export: Export) -> Result<()> {
        match export {
            Export::Gsc {
                period,
                scope,
                search_type,
                rows,
            } => {
                period.validate()?;
                for (i, row) in rows.into_iter().enumerate() {
                    let [url] = row.keys;
                    let key = page_key(url).with_context(|| format!("row {}", i + 1))?;
                    for n in [&row.clicks, &row.impressions] {
                        ensure!(
                            n.is_u64()
                                || n.as_f64()
                                    .is_some_and(|v| (0.0..9_007_199_254_740_992.0).contains(&v)
                                        && v.fract() == 0.0),
                            "row {} requires exact nonnegative whole clicks and impressions",
                            i + 1
                        );
                    }
                    self.0.entry(key).or_default().push(Observation {
                        period: period.clone(),
                        metrics: Metrics::Gsc {
                            scope,
                            search_type,
                            clicks: row.clicks,
                            impressions: row.impressions,
                        },
                    });
                }
            }
            Export::Bing { period, rows } => {
                period.validate()?;
                for (i, row) in rows.into_iter().enumerate() {
                    let key = page_key(row.url).with_context(|| format!("row {}", i + 1))?;
                    self.0.entry(key).or_default().push(Observation {
                        period: period.clone(),
                        metrics: Metrics::Bing {
                            citations: row.citations,
                        },
                    });
                }
            }
        }
        Ok(())
    }

    /// Group all findings by page. Activity affects ordering only.
    pub fn report(&self, findings: &[Finding]) -> Result<String> {
        #[derive(Serialize)]
        struct Page<'a> {
            url: String,
            observations: &'a [Observation],
            findings: Vec<&'a Finding>,
        }
        let mut groups = BTreeMap::<String, Vec<&Finding>>::new();
        for finding in findings {
            let key = Url::parse(&finding.url)
                .ok()
                .and_then(|url| page_key(url).ok())
                .unwrap_or_else(|| finding.url.clone());
            groups.entry(key).or_default().push(finding);
        }
        let mut pages = Vec::with_capacity(groups.len());
        for (url, mut findings) in groups {
            findings.sort_unstable();
            let observations = self.0.get(&url).map_or(&[][..], Vec::as_slice);
            pages.push(Page {
                url,
                observations,
                findings,
            });
        }
        pages.sort_by_cached_key(|page| !page.observations.iter().any(Observation::active));
        Ok(serde_json::to_string_pretty(&pages)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn example() -> Vec<Value> {
        let input = include_str!("../docs/visibility.md")
            .split("```json")
            .nth(1)
            .unwrap()
            .split("```")
            .next()
            .unwrap();
        serde_json::from_str(input).unwrap()
    }

    fn report(exports: &[Value], findings: &[Finding]) -> Value {
        let data = parse(&serde_json::to_string(exports).unwrap()).unwrap();
        serde_json::from_str(&data.report(findings).unwrap()).unwrap()
    }

    #[test]
    fn separates_sources_scopes_and_periods_without_losing_findings() {
        let mut exports = example();
        let mut previous = exports[2].clone();
        previous["period"] = json!({"start":"2024-02-29","end":"2024-02-29"});
        exports.push(previous);
        let mut findings = vec![
            Finding::new("a.md", "local.missing-file", "a"),
            Finding::new("https://EXAMPLE.org/guide#intro", "http.error", "404"),
            Finding::new("https://example.org/guide", "title.missing", ""),
            Finding::new("a.md", "local.missing-file", "a"),
        ];
        findings[1].severity = "warn".into();
        let pages = report(&exports, &findings);
        assert_eq!(pages.as_array().unwrap().len(), 2);
        assert_eq!(pages[0]["url"], "https://example.org/guide");
        assert_eq!(pages[0]["findings"], json!([findings[1], findings[2]]));
        assert_eq!(pages[1]["findings"], json!([findings[0], findings[3]]));
        assert_eq!(pages[1]["observations"], json!([]));
        let rows = &pages[0]["observations"];
        assert_eq!(rows.as_array().unwrap().len(), 4);
        assert_eq!(rows[0]["period"]["start"], "2024-02-29");
        assert_eq!(rows[1]["source"], "bing");
        assert_eq!(rows[1]["citations"], 3);
        assert_eq!(rows[2]["scope"], "overall");
        assert_eq!(rows[2]["clicks"], 4);
        assert_eq!(rows[3]["scope"], "generativeAi");
        assert_eq!(rows[3]["impressions"], 8);
        exports.reverse();
        findings.reverse();
        assert_eq!(report(&exports, &findings), pages);
    }

    #[test]
    fn distinguishes_observed_activity_zero_counts_and_missing_pages() {
        let mut exports = example();
        exports[0]["rows"] = json!([
            {"keys":["https://example.org/a"],"clicks":0,"impressions":0},
            {"keys":["https://example.org/z?q=1"],"clicks":0.0,"impressions":2.0,"ctr":0,"position":1.5}
        ]);
        exports.remove(1);
        let findings = ["a", "z?q=2", "z?q=1", "guide"]
            .map(|path| Finding::new(format!("https://example.org/{path}"), "http.error", "404"));
        let pages = report(&exports, &findings);
        assert_eq!(pages[0]["url"], findings[3].url);
        assert_eq!(pages[1]["url"], findings[2].url);
        assert_eq!(pages[2]["observations"][0]["impressions"], 0);
        assert_eq!(pages[3]["observations"], json!([]));
        assert_eq!(report(&exports, &[]), json!([]));
    }

    #[test]
    fn validates_exports_before_any_findings_are_available() {
        for invalid in ["[]", "{}", r#"[{"source":"bing","rows":[]}]"#] {
            assert!(parse(invalid).is_err());
        }
        for (path, value) in [
            ("/0/source", json!("unknown")),
            ("/0/scope", json!("unknown")),
            ("/0/search_type", json!("Web")),
            ("/0/rows/0/clicks", json!(1e20)),
            ("/0/period/start", json!("2025-02-29")),
            ("/0/period/end", json!("2025-12-31")),
            ("/0/rows/0/keys", json!(["https://example.org/", "query"])),
            ("/0/rows/0/clicks", json!(-1)),
            ("/0/rows/0/impressions", json!(1.5)),
            ("/2/rows/0/url", json!("file:///x")),
            ("/2/rows/0/url", json!("https://user@example.org/")),
            ("/2/rows/0/citations", json!(-1)),
        ] {
            let mut input = Value::Array(example());
            *input.pointer_mut(path).unwrap() = value;
            assert!(parse(&input.to_string()).is_err(), "{path}");
        }
        let mut exports = example();
        let mut duplicate = exports[0].clone();
        duplicate["rows"][0]["keys"] = json!(["https://example.org/guide#section"]);
        exports.push(duplicate);
        assert!(parse(&json!(exports).to_string()).is_err());
    }
}
