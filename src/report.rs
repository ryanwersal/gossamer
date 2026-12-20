//! In-memory report rendering and baseline comparison.

use crate::{Finding, Rule};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

/// Render findings without changing their assigned severities or input order
/// (except for grouping in text reports).
pub fn format(findings: &[Finding], rules: &[Rule], format: &str) -> Result<String> {
    match format {
        "text" => Ok(text(findings, rules)),
        "json" => Ok(serde_json::to_string_pretty(findings)?),
        "sarif" => Ok(serde_json::to_string_pretty(&sarif(findings, rules))?),
        "csv" => Ok(csv(findings)),
        _ => bail!("unknown report format {format:?} (expected text, json, sarif or csv)"),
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
        .unwrap();
        for finding in group {
            writeln!(
                out,
                "  {}  {}",
                finding.url.escape_debug(),
                finding.evidence.escape_debug()
            )
            .unwrap();
        }
    }
    out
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
                "locations": [{"physicalLocation": {"artifactLocation": {"uri": finding.url}}}]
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
    fn text_keeps_untrusted_evidence_on_one_line() {
        let f = broken("a", "Δ\r\n[error] fake\x1b[2J");
        let report = format(&[f], RULES, "text").unwrap();
        assert_eq!(report.lines().count(), 2);
        assert!(report.contains(r"https://example.org/a  Δ\r\n[error] fake\u{1b}[2J"));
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
