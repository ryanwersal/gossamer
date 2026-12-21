use crate::{
    Finding, Options, Rule,
    discovery::patterns,
    http::{Auth, Crawl},
    links,
};
use anyhow::{Context, Result, ensure};
use scraper::{Html, Selector};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use url::Url;

#[derive(Clone, Copy, Default, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum FailOn {
    #[default]
    Error,
    Warn,
    Info,
    Never,
}

impl FailOn {
    pub fn matches(self, severity: &str) -> bool {
        match self {
            Self::Error => severity == "error",
            Self::Warn => matches!(severity, "warn" | "error"),
            Self::Info => matches!(severity, "info" | "warn" | "error"),
            Self::Never => false,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub fail_on: FailOn,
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
impl Custom {
    fn minimum(&self) -> usize {
        self.min_count
            .unwrap_or(usize::from(self.max_count.is_none()))
    }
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
        let valid = match (id, key.as_str()) {
            ("title.too-short" | "description.too-short" | "content.thin", "min")
            | ("title.too-wide" | "description.too-wide", "max_pixels")
            | (
                "title.too-long"
                | "description.too-long"
                | "h1.too-long"
                | "h2.too-long"
                | "image.long-alt"
                | "link.long-anchor"
                | "link.high-internal"
                | "link.high-external"
                | "page.large"
                | "image.large"
                | "http.slow"
                | "url.long"
                | "url.deep"
                | "url.parameters"
                | "graph.depth"
                | "geo.llms-large",
                "max",
            ) => value.as_integer().is_some_and(|n| n >= 0),
            ("link.localhost", "include_same_host")
            | ("link.empty-anchor", "include_hidden")
            | ("canonical.noindex", "ignore_when_all_noindex")
            | (
                "graph.depth"
                | "graph.orphan"
                | "duplicate.title"
                | "duplicate.description"
                | "duplicate.h1"
                | "duplicate.content",
                "include_nonindexable",
            ) => value.is_bool(),
            ("aeo.access", "agents") => value.as_table().is_some_and(|t| {
                t.values()
                    .all(|v| matches!(v.as_str(), Some("allow" | "block" | "ignore")))
            }),
            ("geo.bot-blocked", "agents") => value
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
        Ok(Self::read_with_sources(path)?.0)
    }

    pub fn read_with_sources(path: &Path) -> Result<(Self, Vec<PathBuf>)> {
        fn load(path: &Path, sources: &mut Vec<PathBuf>) -> Result<toml::Table> {
            ensure!(
                sources.len() < 16,
                "configuration inheritance too deep or cyclic"
            );
            sources.push(path.to_owned());
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            let mut table: toml::Table = toml::from_str(&text)?;
            // A severity string overrides only that field, even across extends.
            if let Some(rules) = table.get_mut("rules").and_then(toml::Value::as_table_mut) {
                for (id, rule) in rules.iter_mut() {
                    if id != "preset" && rule.is_str() {
                        *rule = toml::Table::from_iter([("severity".into(), rule.clone())]).into();
                    }
                }
            }
            let Some(base) = table.remove("extends") else {
                return Ok(table);
            };
            let base = base
                .as_str()
                .context("extends must be a relative file path")?;
            ensure!(Path::new(base).is_relative(), "extends must be relative");
            let mut parent = load(&path.with_file_name(base), sources)?;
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
        let mut sources = Vec::new();
        Ok((load(path, &mut sources)?.try_into()?, sources))
    }
    pub fn compile(mut self, rules: &[Rule]) -> Result<(Crawl, Auth, links::Config, Policy)> {
        ensure!(
            self.crawl
                .render_ready
                .as_ref()
                .is_none_or(|s| !s.trim().is_empty()),
            "crawl.render_ready requires a nonempty CSS selector"
        );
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
            if !table.is_empty() {
                validate_options(&id, &table)?;
                options.insert(id, table);
            }
        }
        let mut overrides = vec![];
        for o in self.overrides {
            ensure!(
                !o.paths.is_empty() && o.paths.iter().all(|path| !path.trim().is_empty()),
                "override requires nonempty paths"
            );
            for (id, level) in &o.rules {
                ensure!(levels.contains_key(id), "unknown rule {id}");
                validate(level)?;
            }
            overrides.push((patterns(&o.paths)?, o.rules));
        }
        let aeo = self.plugins.aeo.unwrap_or(true);
        if !aeo {
            for rule in crate::aeo::rules() {
                if let Some(level) = levels.get_mut(rule.id) {
                    *level = "off".into();
                }
                for (_, settings) in &mut overrides {
                    settings.remove(rule.id);
                }
            }
        }
        Ok((
            self.crawl,
            self.auth,
            self.links,
            Policy {
                aeo,
                levels,
                options,
                overrides,
                custom,
            },
        ))
    }
}

impl Policy {
    pub fn severity(&self, id: &str, source: Option<&str>) -> Result<&str> {
        let level = self
            .levels
            .get(id)
            .with_context(|| format!("unregistered rule {id}"))?;
        if let Some(source) = source
            && !self.overrides.is_empty()
        {
            let url = Url::parse(source)
                .ok()
                .filter(|u| matches!(u.scheme(), "http" | "https"));
            let path = url.as_ref().map(Url::path).unwrap_or(source);
            for (glob, settings) in self.overrides.iter().rev() {
                if let Some(level) = settings.get(id)
                    && glob.is_match(path)
                {
                    return Ok(level);
                }
            }
        }
        Ok(level)
    }

    pub fn custom_rules(&self) -> impl Iterator<Item = (&str, String)> {
        self.custom.iter().map(|(rule, _)| {
            let mut description = format!("{} min_count={}", rule.selector, rule.minimum());
            if let Some(max) = rule.max_count {
                description.push_str(&format!(" max_count={max}"));
            }
            (rule.id.as_str(), description)
        })
    }

    pub fn check(&self, url: &Url, html: &Html, findings: &mut Vec<Finding>) {
        for (rule, sel) in &self.custom {
            let count = html.select(sel).count();
            if count < rule.minimum() || count > rule.max_count.unwrap_or(usize::MAX) {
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
            f.severity = self.severity(&f.rule, Some(&f.url))?.to_owned();
        }
        findings.retain(|f| f.severity != "off");
        findings.sort_unstable();
        findings.dedup();
        Ok(())
    }
}
