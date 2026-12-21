use crate::{Finding, Options, Rule, Setting};
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};
use robotstxt::DefaultMatcher;
use std::collections::BTreeSet;
use url::Url;

pub const RULES: &[Rule] = &[
    Rule::new(
        "geo.bot-blocked",
        "info",
        "Robots policy blocks an AI agent at a checked URL",
    )
    .settings(&[Setting::Strings("agents")]),
    Rule::new("geo.llms-missing", "info", "llms.txt is unavailable"),
    Rule::new("geo.llms-empty", "warn", "llms.txt is empty"),
    Rule::new(
        "geo.llms-html",
        "warn",
        "llms.txt appears to be an HTML document",
    ),
    Rule::new(
        "geo.llms-large",
        "info",
        "llms.txt exceeds the configured byte budget",
    )
    .settings(&[Setting::Integer("max")]),
    Rule::new(
        "geo.llms-title",
        "warn",
        "Expected one nonempty leading H1 in llms.txt",
    ),
    Rule::new(
        "geo.llms-summary",
        "info",
        "No introductory blockquote summary",
    ),
    Rule::new(
        "geo.llms-base",
        "warn",
        "Invalid or repeated Base URL declaration",
    ),
    Rule::new("geo.llms-sections", "info", "No H2 resource sections"),
    Rule::new(
        "geo.llms-section-empty",
        "warn",
        "Resource section lacks a name or usable list links",
    ),
    Rule::new(
        "geo.llms-item",
        "warn",
        "Resource list item lacks a Markdown link",
    ),
    Rule::new(
        "geo.llms-link",
        "warn",
        "Link lacks a label or usable HTTP destination",
    ),
    Rule::new(
        "geo.llms-duplicate",
        "info",
        "Resource destination appears more than once",
    ),
];

const AGENTS: &[&str] = &[
    "GPTBot",
    "OAI-SearchBot",
    "ChatGPT-User",
    "ClaudeBot",
    "Claude-SearchBot",
    "Claude-User",
    "PerplexityBot",
    "Perplexity-User",
    "Google-Extended",
    "CCBot",
    "Applebot-Extended",
    "Amazonbot",
];

pub fn analyze(root: &Url, robots: &str, llms: Option<&str>, options: &Options) -> Vec<Finding> {
    let mut findings = Vec::new();
    let Ok(file) = root.join("/llms.txt") else {
        return findings;
    };
    let agents = options
        .get("geo.bot-blocked")
        .and_then(|t| t.get("agents"))
        .and_then(toml::Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(toml::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        });
    let mut seen = BTreeSet::new();
    for &agent in agents.as_deref().unwrap_or(AGENTS) {
        if !seen.insert(agent.to_ascii_lowercase()) {
            continue;
        }
        for target in std::iter::once(root).chain(llms.map(|_| &file).filter(|u| *u != root)) {
            if !DefaultMatcher::default().one_agent_allowed_by_robots(
                robots,
                agent,
                target.as_str(),
            ) {
                findings.push(Finding::new(target, "geo.bot-blocked", agent));
            }
        }
    }
    let Some(text) = llms else {
        findings.push(Finding::new(file, "geo.llms-missing", "/llms.txt"));
        return findings;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let max = options
        .get("geo.llms-large")
        .and_then(|t| t.get("max"))
        .and_then(toml::Value::as_integer)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(100_000);
    if text.len() > max {
        findings.push(Finding::new(&file, "geo.llms-large", text.len()));
    }
    let start = text.trim_start();
    if start.is_empty() {
        findings.push(Finding::new(file, "geo.llms-empty", "/llms.txt"));
    } else if ["<!doctype html", "<html", "<head>", "<body"]
        .iter()
        .any(|prefix| {
            start
                .get(..prefix.len())
                .is_some_and(|v| v.eq_ignore_ascii_case(prefix))
        })
    {
        findings.push(Finding::new(file, "geo.llms-html", "HTML response"));
    } else {
        markdown(&file, text, &mut findings);
    }
    findings
}

#[derive(Default)]
struct Section {
    name: String,
    linked: bool,
    item_linked: Option<bool>,
}

fn markdown(file: &Url, text: &str, findings: &mut Vec<Finding>) {
    let mut report = |id: &str, evidence: &str| findings.push(Finding::new(file, id, evidence));
    let mut sections = Vec::<Section>::new();
    let mut seen = BTreeSet::new();
    let mut base = None;
    for declaration in super::markdown::base_urls(&super::markdown::render(text)) {
        match declaration {
            Some(url) if base.is_none() => base = Some(url),
            _ => report("geo.llms-base", "Base URL"),
        }
    }
    let mut depth = 0;
    let mut titles = 0;
    let mut leading = false;
    let mut title = String::new();
    let mut summary = false;
    let mut quote = false;
    let mut heading = None;
    let mut link = None;
    let mut label = String::new();
    for (i, event) in Parser::new(text).enumerate() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    match tag {
                        Tag::Heading { level, .. } => {
                            heading = Some(level);
                            if level == HeadingLevel::H1 {
                                titles += 1;
                                leading = i == 0;
                            }
                            if level == HeadingLevel::H2 {
                                sections.push(Section::default());
                            }
                        }
                        Tag::BlockQuote(_) if titles == 1 && sections.is_empty() => quote = true,
                        _ => {}
                    }
                }
                match tag {
                    Tag::Item if depth == 1 => {
                        if let Some(section) = sections.last_mut() {
                            section.item_linked = Some(false);
                        }
                    }
                    Tag::Link { dest_url, .. } => {
                        label.clear();
                        link = Some(dest_url);
                    }
                    _ => {}
                }
                depth += 1;
            }
            Event::Text(s) | Event::Code(s) => {
                if quote && !s.trim().is_empty() {
                    summary = true;
                }
                if link.is_some() {
                    label.push_str(&s);
                }
                match heading {
                    Some(HeadingLevel::H1) => title.push_str(&s),
                    Some(HeadingLevel::H2) => {
                        if let Some(section) = sections.last_mut() {
                            section.name.push_str(&s);
                        }
                    }
                    _ => {}
                }
            }
            Event::End(tag) => {
                depth -= 1;
                if depth == 0 {
                    heading = None;
                    quote = false;
                }
                match tag {
                    TagEnd::Link => {
                        let Some(dest) = link.take() else {
                            continue;
                        };
                        let dest = dest.trim();
                        let target = base
                            .as_ref()
                            .unwrap_or(file)
                            .join(dest)
                            .ok()
                            .filter(http)
                            .filter(|_| {
                                !label.trim().is_empty()
                                    && !dest.is_empty()
                                    && !dest.starts_with('#')
                            });
                        if target.is_none() {
                            report(
                                "geo.llms-link",
                                if dest.is_empty() { "Empty URL" } else { dest },
                            );
                        }
                        if let Some(section) = sections.last_mut()
                            && let Some(linked) = &mut section.item_linked
                        {
                            *linked = true;
                            if let Some(url) = target {
                                section.linked = true;
                                if !seen.insert(url.clone()) {
                                    report("geo.llms-duplicate", url.as_str());
                                }
                            }
                        }
                    }
                    TagEnd::Item if depth == 1 => {
                        if let Some(section) = sections.last_mut()
                            && section.item_linked.take() == Some(false)
                        {
                            report("geo.llms-item", &section.name);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if !leading || titles != 1 || title.trim().is_empty() {
        report("geo.llms-title", &format!("{titles} top-level H1 headings"));
    }
    if !summary {
        report("geo.llms-summary", "Expected a blockquote");
    }
    if sections.is_empty() {
        report("geo.llms-sections", "Expected H2 sections");
    }
    for section in sections {
        if section.name.trim().is_empty() || !section.linked {
            report("geo.llms-section-empty", &section.name);
        }
    }
}

fn http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.has_host()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(robots: &str, llms: Option<&str>, settings: &str) -> Vec<Finding> {
        let options = toml::from_str(settings).unwrap();
        let results = analyze(
            &Url::parse("https://example.org/").unwrap(),
            robots,
            llms,
            &options,
        );
        assert!(
            results
                .iter()
                .all(|f| f.severity.is_empty() && RULES.iter().any(|r| r.id == f.rule))
        );
        results
    }
    const DOC: &str = "\u{feff}# **Docs**\n\n> Introduction\n\n## Guide\n\n- [Start](start.md)";
    #[test]
    fn agent_groups_and_path_exceptions() {
        let results = run(
            "User-agent: *\nDisallow: /\nAllow: /llms.txt\nUser-agent: GPTBot\nAllow: /\nDisallow: /llms.txt",
            Some(DOC),
            r#"["geo.bot-blocked"]
 agents=["GPTBot","gptbot","OtherBot"]"#,
        );
        assert_eq!(
            results,
            vec![
                Finding::new("https://example.org/llms.txt", "geo.bot-blocked", "GPTBot"),
                Finding::new("https://example.org/", "geo.bot-blocked", "OtherBot")
            ]
        );
    }
    #[test]
    fn unavailable_empty_and_html_are_distinct() {
        for (input, id) in [
            (None, "geo.llms-missing"),
            (Some("  "), "geo.llms-empty"),
            (Some("<!DOCTYPE html>"), "geo.llms-html"),
        ] {
            assert_eq!(
                run("", input, "")
                    .iter()
                    .map(|f| f.rule.as_str())
                    .collect::<Vec<_>>(),
                [id]
            );
        }
    }
    #[test]
    fn validates_lists_with_base_and_markdown_labels() {
        let results = run(
            "",
            Some(
                "# Site\n\n> About\n\nBase URL: https://example.org/docs\n\n## Links\n\n- [**Guide**](guide)\n- [Again](/docs/guide)\n- [Empty]()\n- No link\n\n## Unused",
            ),
            r#"["geo.llms-large"]
 max=10"#,
        );
        assert_eq!(
            results.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>(),
            [
                "geo.llms-large",
                "geo.llms-duplicate",
                "geo.llms-link",
                "geo.llms-item",
                "geo.llms-section-empty"
            ]
        );
    }
    #[test]
    fn ignores_markdown_examples_in_fences() {
        let results = run(
            "",
            Some("```md\n# Site\n> Summary\n## Files\n- [Link](url)\n```"),
            "",
        );
        assert_eq!(
            results.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>(),
            ["geo.llms-title", "geo.llms-summary", "geo.llms-sections"]
        );
    }

    #[test]
    fn ignores_base_examples_in_code_and_templates() {
        let body = "# Docs\n\n> Summary\n\n`Base URL: https://example.org/code`\n\n<template>\n\nBase URL: https://example.org/hidden\n\n</template>\n\n## Files\n\n- [Guide](guide.md)\n- [Again](/guide.md)";
        let results = run("", Some(body), "");
        assert_eq!(
            results.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>(),
            ["geo.llms-duplicate"]
        );
        let links =
            crate::aeo::markdown::links(&Url::parse("https://example.org/llms.txt").unwrap(), body);
        assert_eq!(links[0].url, links[1].url);
    }

    #[test]
    fn invalid_and_repeated_bases_keep_the_first_valid_directory() {
        let body = "# Docs\n\n> Summary\n\nBase URL: https://example.org/bad path\n\nBase URL: https://example.org/docs\nIntro\n\nBase URL: https://example.org/other\n\n## Files\n\n- [Guide](guide.md)\n- [Again](/docs/guide.md)";
        let results = run("", Some(body), "");
        assert_eq!(
            results.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>(),
            ["geo.llms-base", "geo.llms-base", "geo.llms-duplicate"]
        );
    }

    #[test]
    fn quoted_lists_do_not_populate_sections_and_base_is_one_line() {
        let results = run(
            "",
            Some(
                "# Site

> About

Base URL: https://example.org/docs
More information

## Examples

> - [Example](demo)

## Links

- [Guide](guide)
- [Duplicate](/docs/guide)",
            ),
            "",
        );
        assert_eq!(
            results.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>(),
            ["geo.llms-duplicate", "geo.llms-section-empty"]
        );
    }
}
