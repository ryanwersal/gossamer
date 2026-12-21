use crate::{Finding, Options, Response, Rule};
use url::Url;

pub struct Check {
    pub rule: Rule,
    evaluate: fn(&Response, &toml::Table) -> Option<String>,
}

fn limit(settings: &toml::Table, default: u64) -> u64 {
    settings
        .get("max")
        .and_then(toml::Value::as_integer)
        .and_then(|v| v.try_into().ok())
        .unwrap_or(default)
}

pub const CHECKS: &[Check] = &[
    Check {
        rule: Rule::new(
            "content.soft-404",
            "warn",
            "Successful page has a not-found title or heading",
        ),
        evaluate: |r, _| {
            let page = r.page.as_ref()?;
            [&page.title, &page.h1]
                .into_iter()
                .find(|s| {
                    let lower = s.to_lowercase();
                    let heading = lower
                        .split(['|', '—', '–'])
                        .next()
                        .unwrap_or_default()
                        .trim();
                    matches!(
                        heading,
                        "404"
                            | "page not found"
                            | "404 not found"
                            | "404 - page not found"
                            | "page not found (404)"
                    )
                })
                .cloned()
        },
    },
    Check {
        rule: Rule::new(
            "page.large",
            "info",
            "HTML body exceeds the configured byte budget",
        ),
        evaluate: |r, options| {
            (r.page.is_some() && r.bytes as u64 > limit(options, 2_000_000))
                .then(|| format!("{} bytes", r.bytes))
        },
    },
    Check {
        rule: Rule::new(
            "image.large",
            "info",
            "Image exceeds the configured byte budget",
        ),
        evaluate: |r, options| {
            ((200..300).contains(&r.status)
                && r.headers.get("content-type")?.starts_with("image/")
                && r.bytes as u64 > limit(options, 100_000))
            .then(|| {
                if r.error.is_some() {
                    format!("at least {} bytes", r.bytes)
                } else {
                    format!("{} bytes", r.bytes)
                }
            })
        },
    },
    Check {
        rule: Rule::new(
            "http.slow",
            "info",
            "Request exceeds the time budget in milliseconds",
        ),
        evaluate: |r, options| {
            (r.elapsed_ms > limit(options, 3000)).then(|| format!("{} ms", r.elapsed_ms))
        },
    },
];

pub fn analyze(url: &Url, response: &Response, options: &Options, findings: &mut Vec<Finding>) {
    let empty = toml::Table::new();
    for check in CHECKS {
        if let Some(evidence) =
            (check.evaluate)(response, options.get(check.rule.id).unwrap_or(&empty))
        {
            findings.push(Finding::new(url, check.rule.id, evidence));
        }
    }
}
