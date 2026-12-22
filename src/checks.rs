use crate::{Finding, Response, Rule, Setting, config::Policy};
use url::Url;

/// A response check pairs its configuration with one independent evaluator.
/// Add an entry to [`CHECKS`] to register it for both crawl and replay.
///
/// ```
/// use gossamer::{Rule, Setting, Response, checks::Check, config::Config};
/// use url::Url;
///
/// let check = Check {
///     rule: Rule::new("budget.bytes", "info", "Response exceeds the byte budget")
///         .plugin("budget")
///         .settings(&[Setting::Integer("max")]),
///     evaluate: |response, settings| {
///         let max = settings.get("max").and_then(toml::Value::as_integer).unwrap_or(1000);
///         (response.bytes as u64 > max as u64).then(|| format!("{} bytes", response.bytes))
///     },
/// };
/// let config: Config = toml::from_str(r#"
///     [rules."budget.bytes"]
///     severity = "error"
///     max = 100
/// "#)?;
/// let (_, _, _, policy) = config.compile(&[check.rule])?;
/// let url = Url::parse("https://example.org/")?;
/// let response = Response { bytes: 101, ..Response::default() };
/// let mut findings: Vec<_> = check.run(&url, &response, &policy).into_iter().collect();
/// policy.apply(&mut findings)?;
/// assert_eq!(findings[0].severity, "error");
/// # Ok::<(), anyhow::Error>(())
/// ```
pub struct Check {
    pub rule: Rule,
    pub evaluate: fn(&Response, &toml::Table) -> Option<String>,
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
        )
        .settings(&[Setting::Integer("max")]),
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
        )
        .settings(&[Setting::Integer("max")]),
        evaluate: |r, options| {
            ((200..300).contains(&r.status)
                && crate::http::is_image(r)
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
            "asset.heavy",
            "warn",
            "Image, media, font, script, stylesheet, PDF or WebAssembly exceeds the byte budget",
        )
        .settings(&[Setting::Integer("max")]),
        evaluate: |r, options| {
            let max = limit(options, 1_000_000);
            if r.status != 200 || r.bytes as u64 <= max || !crate::http::is_asset(r) {
                return None;
            }
            let bound = if r.error.is_some() { "at least " } else { "" };
            Some(format!(
                "{}: {bound}{} bytes (max {max})",
                crate::http::media_type(r),
                r.bytes
            ))
        },
    },
    Check {
        rule: Rule::new(
            "http.slow",
            "info",
            "Request exceeds the time budget in milliseconds",
        )
        .settings(&[Setting::Integer("max")]),
        evaluate: |r, options| {
            (r.elapsed_ms > limit(options, 3000)).then(|| format!("{} ms", r.elapsed_ms))
        },
    },
];

impl Check {
    pub fn run(&self, url: &Url, response: &Response, policy: &Policy) -> Option<Finding> {
        if policy.disabled(self.rule.id, url) {
            return None;
        }
        let empty = toml::Table::new();
        let settings = policy.options.get(self.rule.id).unwrap_or(&empty);
        let evidence = (self.evaluate)(response, settings)?;
        Some(Finding::new(url, self.rule.id, evidence))
    }
}

pub fn analyze(url: &Url, response: &Response, policy: &Policy, findings: &mut Vec<Finding>) {
    findings.extend(
        CHECKS
            .iter()
            .filter_map(|check| check.run(url, response, policy)),
    );
}

pub(crate) fn asset_sources(findings: &mut [Finding], sources: &[(String, Url)]) {
    let mut examples = findings
        .iter_mut()
        .filter(|f| f.rule == "asset.heavy")
        .map(|f| (f.url.as_str(), (&mut f.evidence, None::<&str>)))
        .collect::<std::collections::HashMap<_, _>>();
    if examples.is_empty() {
        return;
    }
    for (source, target) in sources {
        if let Some((_, example)) = examples.get_mut(&target[..url::Position::AfterQuery])
            && example.is_none_or(|prev| source.as_str() < prev)
        {
            *example = Some(source);
        }
    }
    for (evidence, example) in examples.into_values() {
        if let Some(source) = example {
            evidence.push_str(", linked from ");
            evidence.push_str(source.split_once('?').map_or(source, |(path, _)| path));
        }
    }
}
