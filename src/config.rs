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
    plugins: BTreeMap<String, bool>,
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

pub struct Policy {
    plugins: BTreeMap<&'static str, bool>,
    pub(crate) first_party_domains: Vec<String>,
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

impl Config {
    pub fn read(path: &Path) -> Result<Self> {
        Ok(Self::read_with_sources(path, &crate::engine::rules())?.0)
    }

    pub fn read_with_sources(path: &Path, registry: &[Rule]) -> Result<(Self, Vec<PathBuf>)> {
        fn load(path: &Path, sources: &mut Vec<PathBuf>, registry: &[Rule]) -> Result<toml::Table> {
            ensure!(
                sources.len() < 16,
                "configuration inheritance too deep or cyclic"
            );
            sources.push(path.to_owned());
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?;
            let mut table: toml::Table =
                toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
            // A severity string overrides only that field, even across extends.
            if let Some(rules) = table.get_mut("rules").and_then(toml::Value::as_table_mut) {
                // Token keys must agree before merging parent and child tables.
                for rule in registry {
                    if let Some(table) = rules.get_mut(rule.id).and_then(toml::Value::as_table_mut)
                    {
                        for setting in rule.settings {
                            setting.normalize(table)?;
                        }
                    }
                }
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
            let mut parent = load(&path.with_file_name(base), sources, registry)?;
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
        Ok((load(path, &mut sources, registry)?.try_into()?, sources))
    }
    pub fn compile(mut self, rules: &[Rule]) -> Result<(Crawl, Auth, links::Config, Policy)> {
        for domain in &mut self.links.first_party_domains {
            if domain.ends_with('.') {
                domain.pop();
            }
            ensure!(
                domain.len() <= 253
                    && domain.split('.').all(|label| {
                        (1..=63).contains(&label.len())
                            && !label.starts_with('-')
                            && !label.ends_with('-')
                            && label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    }),
                "links.first_party_domains requires exact hostnames, got {domain:?}"
            );
            domain.make_ascii_lowercase();
        }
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
        let mut plugins = BTreeMap::new();
        let mut definitions = BTreeMap::new();
        for rule in rules {
            rule.validate()?;
            if let Some(name) = rule.plugin {
                plugins.entry(name).or_insert(true);
            }
            definitions.insert(rule.id, rule);
            let level = if preset.as_str() == Some("none")
                || (preset.as_str() == Some("recommended") && !rule.recommended)
            {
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
        for (name, enabled) in self.plugins {
            *plugins
                .get_mut(name.as_str())
                .with_context(|| format!("unknown plugin {name}"))? = enabled;
        }
        for c in self.custom_rules {
            validate(&c.severity)?;
            ensure!(
                !c.id.trim().is_empty()
                    && c.id != "preset"
                    && levels.insert(c.id.clone(), c.severity.clone()).is_none(),
                "invalid or duplicate rule {}",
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
                let settings = definitions.get(id.as_str()).map_or(&[][..], |r| r.settings);
                for setting in settings {
                    setting.normalize(&mut table)?;
                }
                for (key, value) in &table {
                    let setting = settings
                        .iter()
                        .find(|s| s.name() == key)
                        .with_context(|| format!("unknown setting {key} for {id}"))?;
                    ensure!(
                        setting.accepts(value),
                        "invalid {key} for {id}, expected {}",
                        setting.kind()
                    );
                }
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
        for rule in rules {
            if rule.plugin.is_some_and(|p| plugins.get(p) == Some(&false)) {
                levels.insert(rule.id.into(), "off".into());
                for (_, settings) in &mut overrides {
                    settings.remove(rule.id);
                }
            }
        }
        let first_party_domains = self.links.first_party_domains.clone();
        Ok((
            self.crawl,
            self.auth,
            self.links,
            Policy {
                first_party_domains,
                plugins,
                levels,
                options,
                overrides,
                custom,
            },
        ))
    }
}

impl Policy {
    pub fn plugin_enabled(&self, name: &str) -> bool {
        self.plugins.get(name) == Some(&true)
    }

    pub(crate) fn disabled(&self, id: &str, url: &Url) -> bool {
        matches!(self.level_at(id, url.path()), None | Some("off"))
    }

    fn level_at(&self, id: &str, path: &str) -> Option<&str> {
        for (glob, settings) in self.overrides.iter().rev() {
            if let Some(level) = settings.get(id)
                && glob.is_match(path)
            {
                return Some(level);
            }
        }
        self.levels.get(id).map(String::as_str)
    }

    pub fn severity(&self, id: &str, source: Option<&str>) -> Result<&str> {
        let level = if let Some(source) = source
            && !self.overrides.is_empty()
        {
            let url = Url::parse(source)
                .ok()
                .filter(|u| matches!(u.scheme(), "http" | "https"));
            self.level_at(id, url.as_ref().map(Url::path).unwrap_or(source))
        } else {
            self.levels.get(id).map(String::as_str)
        };
        level.with_context(|| format!("unregistered rule {id}"))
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
            if self.disabled(&rule.id, url) {
                continue;
            }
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
