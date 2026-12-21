use crate::{
    Finding, Options, Rule,
    discovery::patterns,
    http::{Auth, Crawl},
    links,
};
use anyhow::{Context, Result, ensure};
use scraper::{Html, Selector};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};
use url::Url;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub crawl: Crawl,
    plugins: Plugins,
    pub auth: Auth,
    pub links: links::Config,
    rules: toml::Table,
    overrides: Vec<Override>,
    custom_rules: Vec<Custom>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Override {
    paths: Vec<String>,
    rules: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Custom {
    id: String,
    selector: String,
    severity: String,
    min_count: Option<usize>,
    max_count: Option<usize>,
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Plugins {
    aeo: Option<bool>,
}

pub struct Policy {
    pub aeo: bool,
    pub options: Options,
    levels: BTreeMap<String, String>,
    overrides: Vec<(globset::GlobSet, BTreeMap<String, String>)>,
    custom: Vec<(Custom, Selector)>,
}

fn validate(severity: &str) -> Result<()> {
    ensure!(
        matches!(severity, "off" | "info" | "warn" | "error"),
        "invalid severity: {severity}"
    );
    Ok(())
}

fn validate_options(id: &str, options: &toml::Table) -> Result<()> {
    for (key, value) in options {
        let valid = match key.as_str() {
            "max" | "min" | "max_pixels" => value.as_integer().is_some_and(|n| n >= 0),
            "include_same_host" | "include_nonindexable" | "ignore_when_all_noindex" => {
                value.is_bool()
            }
            "include_hidden" if id == "link.empty-anchor" => value.is_bool(),
            "agents" if id == "aeo.access" => value.as_table().is_some_and(|t| {
                t.values()
                    .all(|v| matches!(v.as_str(), Some("allow" | "block" | "ignore")))
            }),
            "agents" => value
                .as_array()
                .is_some_and(|a| a.iter().all(toml::Value::is_str)),
            _ => false,
        };
        ensure!(valid, "unknown or invalid setting {key} for {id}");
    }
    Ok(())
}

impl Config {
    pub fn read(path: &Path) -> Result<Self> {
        fn load(path: &Path, depth: usize) -> Result<toml::Table> {
            ensure!(depth < 16, "configuration inheritance too deep or cyclic");
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            let mut table: toml::Table = toml::from_str(&text)?;
            let Some(base) = table.remove("extends") else {
                return Ok(table);
            };
            let base = base
                .as_str()
                .context("extends must be a relative file path")?;
            ensure!(Path::new(base).is_relative(), "extends must be relative");
            let mut parent = load(&path.with_file_name(base), depth + 1)?;
            merge(&mut parent, table);
            Ok(parent)
        }
        fn merge(base: &mut toml::Table, overrides: toml::Table) {
            for (k, v) in overrides {
                if let (Some(toml::Value::Table(previous)), toml::Value::Table(next)) =
                    (base.get_mut(&k), &v)
                {
                    merge(previous, next.clone());
                } else {
                    base.insert(k, v);
                }
            }
        }
        Ok(load(path, 0)?.try_into()?)
    }
    pub fn compile(mut self, rules: &[Rule]) -> Result<(Crawl, Auth, links::Config, Policy)> {
        let mut levels = BTreeMap::new();
        let mut options = Options::new();
        let mut custom = Vec::new();
        let preset = self
            .rules
            .remove("preset")
            .unwrap_or_else(|| "recommended".into());
        ensure!(
            matches!(preset.as_str(), Some("recommended" | "all" | "none")),
            "unknown preset {preset}"
        );
        for rule in rules {
            let level = if preset.as_str() == Some("none")
                || (preset.as_str() == Some("recommended")
                    && matches!(
                        rule.id,
                        "heading.repeated"
                            | "h2.multiple"
                            | "image.empty-alt"
                            | "image.missing-title"
                            | "link.no-anchor-text"
                    )) {
                "off"
            } else {
                rule.severity
            };
            ensure!(
                levels.insert(rule.id.to_string(), level.into()).is_none(),
                "duplicate rule {}",
                rule.id
            );
        }
        for c in self.custom_rules {
            validate(&c.severity)?;
            ensure!(
                !c.id.is_empty() && levels.insert(c.id.clone(), c.severity.clone()).is_none(),
                "duplicate or empty rule {}",
                c.id
            );
            ensure!(
                c.min_count.unwrap_or(0) <= c.max_count.unwrap_or(usize::MAX),
                "invalid counts for {}",
                c.id
            );
            let selector = Selector::parse(&c.selector)
                .map_err(|_| anyhow::anyhow!("invalid selector for {}", c.id))?;
            custom.push((c, selector));
        }
        for (id, value) in self.rules {
            let level = levels
                .get_mut(&id)
                .with_context(|| format!("unknown rule {id}"))?;
            let mut table = match value {
                toml::Value::String(s) => {
                    validate(&s)?;
                    *level = s;
                    continue;
                }
                toml::Value::Table(t) => t,
                _ => anyhow::bail!("{id} requires a severity or table"),
            };
            if let Some(s) = table.remove("severity") {
                let s = s.as_str().context("severity must be a string")?;
                validate(s)?;
                *level = s.into();
            }
            validate_options(&id, &table)?;
            options.insert(id, table);
        }
        let mut overrides = vec![];
        for o in self.overrides {
            for (id, level) in &o.rules {
                ensure!(levels.contains_key(id), "unknown rule {id}");
                validate(level)?;
            }
            overrides.push((patterns(&o.paths)?, o.rules));
        }
        Ok((
            self.crawl,
            self.auth,
            self.links,
            Policy {
                aeo: self.plugins.aeo.unwrap_or(true),
                levels,
                options,
                overrides,
                custom,
            },
        ))
    }
}

impl Policy {
    pub fn check(&self, url: &Url, html: &Html, findings: &mut Vec<Finding>) {
        for (rule, sel) in &self.custom {
            let count = html.select(sel).count();
            if count
                < rule
                    .min_count
                    .unwrap_or(usize::from(rule.max_count.is_none()))
                || count > rule.max_count.unwrap_or(usize::MAX)
            {
                findings.push(Finding::new(
                    url,
                    &rule.id,
                    format!("{} matched {count} elements", rule.selector),
                ));
            }
        }
    }
    pub fn apply(&self, findings: &mut Vec<Finding>) -> Result<()> {
        for f in findings.iter_mut() {
            let mut level = self
                .levels
                .get(&f.rule)
                .with_context(|| format!("unregistered rule {}", f.rule))?;
            if !self.overrides.is_empty() {
                let url = Url::parse(&f.url).ok();
                let path = url.as_ref().map(Url::path).unwrap_or(&f.url);
                for (glob, overrides) in &self.overrides {
                    if let Some(s) = overrides.get(&f.rule)
                        && glob.is_match(path)
                    {
                        level = s
                    }
                }
            }
            f.severity = level.clone();
        }
        findings.retain(|f| f.severity != "off");
        findings.sort_unstable();
        findings.dedup();
        Ok(())
    }
}
