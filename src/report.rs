//! In-memory report rendering and baseline comparison.

use crate::{Finding, Rule};
use anyhow::{Result, bail};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

/// Render findings without changing their assigned severities or input order
/// (except for grouping in text and HTML reports).
pub fn format(findings: &[Finding], rules: &[Rule], format: &str) -> Result<String> {
    match format {
        "text" => Ok(text(findings, rules)),
        "html" => html(findings, rules),
        "json" => Ok(serde_json::to_string_pretty(findings)?),
        "sarif" => Ok(serde_json::to_string_pretty(&sarif(findings, rules))?),
        "csv" => Ok(csv(findings)),
        _ => bail!("unknown report format {format:?} (expected text, html, json, sarif or csv)"),
    }
}

/// Return the first occurrence of each new (URL, rule, evidence) tuple in
/// `after` order. Severity changes alone do not introduce a new issue.
pub fn diff(before: &[Finding], after: &[Finding]) -> Vec<Finding> {
    fn identity(f: &Finding) -> (&str, &str, &str) {
        (&f.url, &f.rule, &f.evidence)
    }

    let mut seen: HashSet<_> = before.iter().map(identity).collect();
    after
        .iter()
        .filter(|f| seen.insert(identity(f)))
        .cloned()
        .collect()
}

fn severity<'a>(finding: &'a Finding, rule: Option<&Rule>) -> &'a str {
    if finding.severity.is_empty() {
        rule.map_or("warn", |r| r.severity)
    } else {
        &finding.severity
    }
}

fn text(findings: &[Finding], rules: &[Rule]) -> String {
    if findings.is_empty() {
        return "No findings.\n".into();
    }

    let mut groups = BTreeMap::new();
    for finding in findings {
        let rule = rules.iter().find(|r| r.id == finding.rule);
        let key = (severity(finding, rule), &finding.rule);
        groups.entry(key).or_insert_with(Vec::new).push(finding);
    }

    let mut out = String::new();
    for ((level, id), group) in groups {
        writeln!(
            out,
            "[{}] {} ({})",
            level.escape_debug(),
            id.escape_debug(),
            group.len()
        )
        .expect("writing to a String is infallible");
        if matches!(
            id.as_str(),
            "aeo.content-signal" | "structured-data.breadcrumb" | "link.noncanonical"
        ) {
            let mut by_evidence = BTreeMap::new();
            for f in group {
                by_evidence
                    .entry(f.evidence.as_str())
                    .or_insert_with(Vec::new)
                    .push(f.url.as_str());
            }
            for (evidence, urls) in by_evidence {
                writeln!(out, "  {} ({})", evidence.escape_debug(), urls.len())
                    .expect("writing to a String is infallible");
                for url in urls {
                    writeln!(out, "    {}", url.escape_debug())
                        .expect("writing to a String is infallible");
                }
            }
            continue;
        }
        for finding in group {
            writeln!(
                out,
                "  {}  {}",
                finding.url.escape_debug(),
                finding.evidence.escape_debug()
            )
            .expect("writing to a String is infallible");
        }
    }
    out
}

fn html(findings: &[Finding], rules: &[Rule]) -> Result<String> {
    let registry: BTreeMap<_, _> = rules.iter().map(|r| (r.id, r)).collect();
    let mut groups = BTreeMap::new();
    for f in findings {
        let level = severity(f, registry.get(f.rule.as_str()).copied());
        let key = (f.rule.as_str(), level, f.evidence.as_str());
        groups
            .entry(key)
            .or_insert_with(Vec::new)
            .push(f.url.as_str());
    }
    let mut rows: Vec<_> = groups
        .into_iter()
        .map(|((id, level, evidence), sources)| (id, level, evidence, sources))
        .collect();
    rows.sort_by_key(|(_, level, _, sources)| {
        let priority = match *level {
            "error" => 0,
            "warn" => 1,
            _ => 2,
        };
        (priority, std::cmp::Reverse(sources.len()))
    });

    // HTML parsers recognize script end tags even inside JSON strings.
    let data = serde_json::to_string(&rows)?.replace('<', r"\u003c");
    Ok(include_str!("report.html").replace("__DATA__", &data))
}

fn csv(findings: &[Finding]) -> String {
    let mut out = String::from("url,rule,evidence,severity\r\n");
    for f in findings {
        for (i, field) in [&f.url, &f.rule, &f.evidence, &f.severity]
            .iter()
            .enumerate()
        {
            if i > 0 {
                out.push(',');
            }
            if field.contains([',', '"', '\r', '\n']) {
                out.push('"');
                out.push_str(&field.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(field);
            }
        }
        out.push_str("\r\n");
    }
    out
}

fn sarif_level(severity: &str) -> &'static str {
    match severity {
        "error" => "error",
        "info" => "note",
        _ => "warning",
    }
}

fn artifact_uri(source: &str) -> String {
    if source.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) {
        return source.to_owned();
    }

    const PATH: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~')
        .remove(b'/');
    let encode = |path: &str| utf8_percent_encode(path, PATH).to_string();

    // A saved report can contain Windows paths even when diff runs on Unix.
    let disk = source.strip_prefix(r"\\?\").unwrap_or(source);
    if matches!(disk.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()) {
        return format!(
            "file:///{}{}",
            &disk[..2],
            encode(&disk[2..].replace('\\', "/"))
        );
    }
    if let Some(unc) = source
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| source.strip_prefix(r"\\"))
        .or_else(|| source.strip_prefix("//"))
    {
        return format!("file://{}", encode(&unc.replace('\\', "/")));
    }
    // Relative paths carry no platform metadata. On Unix a backslash is literal.
    let path = if cfg!(windows) {
        encode(&source.replace('\\', "/"))
    } else {
        encode(source)
    };
    if path.starts_with('/') {
        format!("file://{path}")
    } else {
        path
    }
}

fn sarif(findings: &[Finding], rules: &[Rule]) -> Value {
    let mut registry = BTreeMap::new();
    for rule in rules {
        registry.insert(rule.id, Some(rule));
    }
    for finding in findings {
        registry.entry(&finding.rule).or_insert(None);
    }

    let descriptors: Vec<_> = registry
        .iter()
        .map(|(id, rule)| {
            let mut descriptor = json!({"id": id});
            if let Some(rule) = rule {
                descriptor["shortDescription"] = json!({"text": rule.description});
                descriptor["defaultConfiguration"] = json!({"level": sarif_level(rule.severity)});
            }
            descriptor
        })
        .collect();

    let results: Vec<_> = findings
        .iter()
        .map(|finding| {
            let rule = registry[finding.rule.as_str()];
            let message = if finding.evidence.is_empty() {
                rule.map_or(finding.rule.as_str(), |r| r.description)
            } else {
                &finding.evidence
            };
            json!({
                "ruleId": finding.rule,
                "level": sarif_level(severity(finding, rule)),
                "message": {"text": message},
                "locations": [{"physicalLocation": {"artifactLocation": {"uri": artifact_uri(&finding.url)}}}]
            })
        })
        .collect();

    json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {"driver": {"name": "gossamer", "rules": descriptors}},
            "results": results
        }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &[Rule] = &[
        Rule::new("page.title", "error", "Missing title"),
        Rule::new("links.target", "warn", "Broken link"),
    ];

    fn broken(path: &str, target: &str) -> Finding {
        Finding::new(
            format!("https://example.org/{path}"),
            "links.target",
            target,
        )
    }

    #[test]
    fn text_groups_without_dropping_occurrences() {
        let a = broken("a", "missing");
        let b = broken("b", "missing");
        let mut c = broken("a", "other");
        c.severity = "error".into();
        let report = format(&[a.clone(), c, b, a], RULES, "text").unwrap();
        assert_eq!(report.matches("[warn] links.target (3)").count(), 1);
        assert!(report.contains("[error] links.target (1)"));
        assert_eq!(report.matches("https://example.org/a  missing").count(), 2);
        assert!(report.contains("https://example.org/b  missing"));
        assert!(report.contains("https://example.org/a  other"));
    }

    #[test]
    fn text_groups_repeated_preferences_without_mixing_overrides() {
        let mut rows = ["a", "b", "c", "d"]
            .map(|path| Finding::new(path, "aeo.content-signal", "ai-train=no"));
        rows[2].severity = "error".into();
        rows[3].evidence = "ai-train=yes".into();
        let text = format(&rows, RULES, "text").unwrap();
        assert!(text.contains("ai-train=no (2)\n    a\n    b\n"));
        assert!(text.contains("ai-train=no (1)\n    c\n"));
        assert!(text.contains("ai-train=yes (1)\n    d\n"));
        assert_eq!(
            serde_json::from_str::<Vec<Finding>>(&format(&rows, RULES, "json").unwrap()).unwrap(),
            rows
        );
    }

    #[test]
    fn text_keeps_untrusted_evidence_on_one_line() {
        let f = broken("a", "Δ\r\n[error] fake\x1b[2J");
        let report = format(&[f], RULES, "text").unwrap();
        assert_eq!(report.lines().count(), 2);
        assert!(report.contains(r"https://example.org/a  Δ\r\n[error] fake\u{1b}[2J"));
    }

    #[test]
    fn html_groups_by_exact_evidence_rule_and_effective_severity() {
        let a = broken("a", "same");
        let mut b = broken("b", "same");
        b.severity = "warn".into();
        let mut error = a.clone();
        error.severity = "error".into();
        let other = Finding::new("local.md", "custom.rule", "same");
        let rows = html_data(&[a.clone(), b, a, error, other, broken("c", "same ")]);
        assert_eq!(
            rows,
            json!([
                ["links.target", "error", "same", ["https://example.org/a"]],
                [
                    "links.target",
                    "warn",
                    "same",
                    [
                        "https://example.org/a",
                        "https://example.org/b",
                        "https://example.org/a"
                    ]
                ],
                ["custom.rule", "warn", "same", ["local.md"]],
                ["links.target", "warn", "same ", ["https://example.org/c"]]
            ])
        );
        assert_eq!(html_data(&[]), json!([]));
    }

    fn html_data(findings: &[Finding]) -> Value {
        let report = format(findings, RULES, "html").unwrap();
        let doc = scraper::Html::parse_document(&report);
        let mut scripts = doc
            .select(&scraper::Selector::parse("script").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(scripts.len(), 2);
        let data = scripts.remove(0);
        assert_eq!(data.attr("type"), Some("application/json"));
        serde_json::from_str(&data.text().collect::<String>()).unwrap()
    }

    #[test]
    fn html_preserves_untrusted_fields_without_closing_the_data_block() {
        let payload = "</ScRiPt><script>alert('x')</script><!--\nΔ & __DATA__";
        let mut f = Finding::new("javascript:alert(1)", payload, payload);
        f.severity = payload.into();
        assert_eq!(
            html_data(&[f]),
            json!([[payload, payload, payload, ["javascript:alert(1)"]]])
        );
    }

    #[test]
    fn html_retains_large_source_lists() {
        let findings = vec![broken("a", "same"); 110_000];
        let rows = html_data(&findings);
        assert_eq!(rows[0][3].as_array().unwrap().len(), findings.len());
    }

    #[test]
    fn json_round_trips_as_a_baseline() {
        let findings = [broken("b", "Δ\n\"quoted\""), broken("a", "target")];
        let report = format(&findings, RULES, "json").unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<Finding>>(&report).unwrap(),
            findings
        );
    }

    #[test]
    fn csv_quotes_every_column_when_needed() {
        let mut f = broken("a,b", "a \"quote\"\r\nΔ");
        f.severity = "warn".into();
        assert_eq!(
            format(&[f], RULES, "csv").unwrap(),
            "url,rule,evidence,severity\r\n\"https://example.org/a,b\",links.target,\"a \"\"quote\"\"\r\nΔ\",warn\r\n"
        );
    }

    #[test]
    fn sarif_encodes_local_paths_and_preserves_web_urls() {
        let cases = [
            ("docs/a#b.md", "docs/a%23b.md"),
            ("../a b/Δ?%20.md", "../a%20b/%CE%94%3F%2520.md"),
            ("draft:one.md", "draft%3Aone.md"),
            ("/tmp/a b.md", "file:///tmp/a%20b.md"),
            (r"C:\docs\a b.md", "file:///C:/docs/a%20b.md"),
            (r"\\?\C:\docs\a.md", "file:///C:/docs/a.md"),
            (r"\\server\share\a#b", "file://server/share/a%23b"),
            (r"\\?\UNC\server\share\a.md", "file://server/share/a.md"),
            ("//server/share/a.md", "file://server/share/a.md"),
            (
                "HTTPS://example.org/a%20b?q=1#x",
                "HTTPS://example.org/a%20b?q=1#x",
            ),
            ("http://example.org/a", "http://example.org/a"),
        ];
        let findings = cases.map(|(path, _)| Finding::new(path, "links.target", "missing"));
        let report = sarif(&findings, RULES);
        for (i, (_, expected)) in cases.iter().enumerate() {
            assert_eq!(
                report["runs"][0]["results"][i]["locations"][0]["physicalLocation"]["artifactLocation"]
                    ["uri"],
                *expected
            );
        }
    }

    #[test]
    fn relative_backslashes_follow_the_local_filesystem() {
        let expected = if cfg!(windows) {
            "docs/a.md"
        } else {
            "docs%5Ca.md"
        };
        assert_eq!(artifact_uri(r"docs\a.md"), expected);
    }

    #[test]
    fn sarif_links_results_to_rules_and_respects_overrides() {
        let mut info = broken("a", "missing");
        info.severity = "info".into();
        let title = Finding::new(&info.url, "page.title", "");
        let other = Finding::new(&info.url, "extra.check", "detail");
        let report = format(&[info, title, other], RULES, "sarif").unwrap();
        let doc: Value = serde_json::from_str(&report).unwrap();
        assert_eq!(doc["version"], "2.1.0");
        let run = &doc["runs"][0];
        let rules = &run["tool"]["driver"]["rules"];
        let results = &run["results"];
        assert_eq!(results.as_array().unwrap().len(), 3);
        for result in results.as_array().unwrap() {
            assert!(
                rules
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|r| r["id"] == result["ruleId"])
            );
        }
        assert_eq!(
            results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "https://example.org/a"
        );
        assert_eq!(results[0]["message"]["text"], "missing");
        assert_eq!(results[0]["level"], "note");
        assert_eq!(results[1]["level"], "error");
        assert_eq!(results[1]["message"]["text"], "Missing title");
        assert_eq!(results[2]["level"], "warning");
    }

    #[test]
    fn empty_reports_and_unsupported_format() {
        assert_eq!(format(&[], &[], "text").unwrap(), "No findings.\n");
        assert_eq!(format(&[], &[], "json").unwrap(), "[]");
        assert_eq!(
            format(&[], &[], "csv").unwrap(),
            "url,rule,evidence,severity\r\n"
        );
        let empty: Value = serde_json::from_str(&format(&[], RULES, "sarif").unwrap()).unwrap();
        assert_eq!(empty["runs"][0]["results"], json!([]));
        assert!(format(&[], &[], "xml").is_err());
    }

    #[test]
    fn diff_ignores_order_severity_duplicates_and_resolutions() {
        let old = broken("a", "one");
        let before = [broken("removed", "one"), old.clone(), broken("b", "one")];
        let mut changed = old;
        changed.severity = "error".into();
        let new_target = broken("a", "two");
        let new_page = broken("c", "one");
        let new_rule = Finding::new(&changed.url, "other.check", "one");
        let after = [
            before[2].clone(),
            new_target.clone(),
            changed,
            new_page.clone(),
            new_target.clone(),
            new_rule.clone(),
        ];
        assert_eq!(diff(&before, &after), [new_target, new_page, new_rule]);
        assert!(diff(&after, &[]).is_empty());
    }
}
