use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

#[derive(Clone, Copy, Debug)]
pub struct Rule {
    pub id: &'static str,
    pub severity: &'static str,
    pub description: &'static str,
}

impl Rule {
    pub const fn new(id: &'static str, severity: &'static str, description: &'static str) -> Self {
        Self {
            id,
            severity,
            description,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub url: String,
    pub rule: String,
    pub evidence: String,
    pub severity: String,
}

impl Finding {
    pub fn new(url: impl ToString, rule: &str, evidence: impl ToString) -> Self {
        Self {
            url: url.to_string(),
            rule: rule.into(),
            evidence: evidence.to_string(),
            severity: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Link {
    pub url: Url,
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Page {
    pub title: String,
    pub description: String,
    pub canonical: Option<Url>,
    pub h1: String,
    pub noindex: bool,
    pub words: usize,
    pub content_hash: u64,
    pub links: Vec<Link>,
    pub ids: BTreeSet<String>,
    pub hreflang: BTreeMap<String, Url>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Response {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub markdown_requested: bool,
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub location: Option<Url>,
    pub bytes: usize,
    pub elapsed_ms: u64,
    pub error: Option<String>,
    pub page: Option<Page>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Site {
    pub responses: BTreeMap<Url, Response>,
    pub sitemap: BTreeSet<Url>,
    #[serde(default)]
    pub robots_blocked: BTreeSet<Url>,
}

pub type Options = BTreeMap<String, toml::Table>;
pub mod aeo;
pub mod checks;
pub mod config;
pub mod css;
pub mod discovery;
pub mod engine;
pub mod graph;
pub mod http;
pub mod links;
pub mod local;
pub mod meta;
pub mod page;
pub mod quality;
pub mod render;
pub mod report;
pub mod snapshot;
pub mod snippet;
