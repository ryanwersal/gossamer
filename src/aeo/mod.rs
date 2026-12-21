use crate::{Finding, Options, Rule, Site};
use std::collections::BTreeMap;
use url::Url;

mod access;
pub(crate) mod answers;
pub mod citations;
mod geo;
pub(crate) mod markdown;

pub const NAME: &str = "aeo";

pub fn rules() -> impl Iterator<Item = Rule> {
    [
        access::RULES,
        answers::RULES,
        citations::RULES,
        geo::RULES,
        markdown::RULES,
    ]
    .into_iter()
    .flatten()
    .map(|rule| rule.plugin(NAME))
}

pub(crate) fn markdown_path(url: &Url) -> bool {
    ["/llms.txt", "/llms-full.txt", ".md", ".markdown"]
        .iter()
        .any(|suffix| url.path().ends_with(suffix))
}

pub(crate) fn analyze(
    root: &Url,
    robots: &str,
    documents: &BTreeMap<Url, String>,
    site: &Site,
    options: &Options,
    production: Option<&Url>,
) -> anyhow::Result<Vec<Finding>> {
    let mut findings = access::analyze(root, robots, site, options);
    let index = root.join("/llms.txt")?;
    let checked = site.responses.contains_key(&index);
    let body = documents.get(&index).map(String::as_str);
    findings.extend(
        geo::analyze(root, robots, body, options)
            .into_iter()
            .filter(|f| checked || f.rule != "geo.llms-missing"),
    );
    for (url, body) in documents {
        findings.extend(markdown::analyze(url, body, site, options, production));
    }
    Ok(findings)
}
