use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Guidance {
    pub why: String,
    pub fix: String,
    pub source: String,
    pub url: String,
}

pub fn catalog() -> Result<BTreeMap<String, Guidance>> {
    Ok(toml::from_str(concat!(
        include_str!("../docs/rules/content.toml"),
        "\n",
        include_str!("../docs/rules/indexing.toml"),
        "\n",
        include_str!("../docs/rules/graph.toml"),
        "\n",
        include_str!("../docs/rules/crawl.toml"),
        "\n",
        include_str!("../docs/rules/markup.toml"),
        "\n",
        include_str!("../docs/rules/links.toml"),
        "\n",
        include_str!("../docs/rules/metadata.toml"),
        "\n",
        include_str!("../docs/rules/aeo.toml"),
    ))?)
}

#[test]
fn guidance_matches_the_registry_exactly() -> Result<()> {
    let mut entries = catalog()?;
    for rule in crate::engine::rules() {
        let item = entries
            .remove(rule.id)
            .unwrap_or_else(|| panic!("missing guidance for {}", rule.id));
        for text in [&item.why, &item.fix, &item.source] {
            assert!(!text.trim().is_empty(), "empty guidance for {}", rule.id);
        }
        let url = url::Url::parse(&item.url)?;
        assert!(
            url.scheme() == "https" && crate::http::safe(&url),
            "invalid source for {}",
            rule.id
        );
    }
    assert!(entries.is_empty(), "unknown rule IDs: {:?}", entries.keys());
    Ok(())
}
