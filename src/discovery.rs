use crate::{
    Finding, Rule,
    http::{Crawl, Http, safe},
};
use anyhow::{Context, Result, ensure};
use globset::{Glob, GlobSet, GlobSetBuilder};
use quick_xml::{Reader, events::Event};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use url::Url;

pub const RULES: &[Rule] = &[
    Rule::new(
        "robots.unavailable",
        "warn",
        "Publish a readable robots.txt",
    ),
    Rule::new(
        "robots.blocked",
        "info",
        "Check whether this path should be blocked by robots.txt",
    ),
    Rule::new(
        "sitemap.unavailable",
        "warn",
        "Publish an accessible XML sitemap",
    ),
    Rule::new(
        "sitemap.invalid",
        "error",
        "Provide valid sitemap XML with absolute locations",
    ),
    Rule::new(
        "sitemap.external",
        "warn",
        "Check sitemap origins or configure production_origin for a preview site",
    ),
];

pub fn patterns(values: &[String]) -> Result<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for value in values {
        builder.add(Glob::new(value)?);
    }
    Ok(builder.build()?)
}

pub struct Scope {
    root: Url,
    pub(crate) production: Option<Url>,
    include: GlobSet,
    exclude: GlobSet,
    pub robots: String,
    pub lastmod: BTreeMap<Url, String>,
    respect_robots: bool,
    agent: String,
}

impl Scope {
    pub fn new(root: &Url, c: &Crawl) -> Result<Self> {
        Ok(Self {
            root: root.clone(),
            production: c.production_origin.clone(),
            include: patterns(&c.include)?,
            exclude: patterns(&c.exclude)?,
            robots: String::new(),
            lastmod: BTreeMap::new(),
            respect_robots: c.robots,
            agent: c
                .user_agent
                .split('/')
                .next()
                .unwrap_or_default()
                .to_owned(),
        })
    }
    pub fn map(&self, url: &Url) -> Url {
        let mut result = url.clone();
        if self
            .production
            .as_ref()
            .is_some_and(|p| url.origin() == p.origin())
            && safe(url)
        {
            result = self.root.clone();
            result.set_path(url.path());
            result.set_query(url.query());
            result.set_fragment(url.fragment());
        }
        result
    }
    pub fn matches(&self, url: &Url) -> bool {
        safe(url)
            && url.origin() == self.root.origin()
            && (self.include.is_empty() || self.include.is_match(url.path()))
            && !self.exclude.is_match(url.path())
    }
    pub fn allowed(&self, url: &Url) -> bool {
        !self.respect_robots
            || self.robots.is_empty()
            || robotstxt::DefaultMatcher::default().one_agent_allowed_by_robots(
                &self.robots,
                &self.agent,
                url.as_str(),
            )
    }
    pub async fn discover(
        &mut self,
        http: &Http,
        c: &Crawl,
        issues: &mut Vec<Finding>,
    ) -> Result<BTreeSet<Url>> {
        let mut dates = Lastmod::default();
        let robots = self.root.join("/robots.txt")?;
        let file = http.fetch(&robots, true).await;
        let status = file.response.status;
        if status != 200 || file.response.error.is_some() {
            issues.push(Finding::new(
                &robots,
                "robots.unavailable",
                format!("HTTP {status}"),
            ));
            ensure!(
                !c.robots || (400..500).contains(&status) && status != 429,
                "robots.txt unavailable (HTTP {status})"
            );
        } else {
            self.robots = file.body.clone()
        }
        let mut maps = VecDeque::new();
        for s in &c.sitemaps {
            maps.push_back(self.root.join(s)?);
        }
        if maps.is_empty() {
            for line in file.body.lines() {
                if let Some((k, v)) = line.split('#').next().unwrap_or_default().split_once(':')
                    && k.trim().eq_ignore_ascii_case("sitemap")
                {
                    maps.push_back(self.root.join(v.trim())?);
                }
            }
            if maps.is_empty() {
                maps.push_back(self.root.join("/sitemap.xml")?)
            }
        }
        let mut seen = BTreeSet::new();
        let mut pages = BTreeSet::new();
        while let Some(map) = maps.pop_front() {
            if !safe(&map) {
                issues.push(Finding::new(
                    &self.root,
                    "sitemap.invalid",
                    "unsupported sitemap URL or embedded credentials",
                ));
                continue;
            }
            let map = self.map(&map);
            if !safe(&map) || map.origin() != self.root.origin() {
                issues.push(Finding::new(
                    &map,
                    "sitemap.external",
                    "skipped off-site sitemap",
                ));
                continue;
            }
            if !seen.insert(map.clone()) {
                continue;
            }
            ensure!(seen.len() <= 1000, "sitemap index limit reached");
            if !self.allowed(&map) {
                issues.push(Finding::new(&map, "robots.blocked", "sitemap"));
                continue;
            }
            let file = http.fetch(&map, true).await;
            if let Some(location) = file.response.location {
                maps.push_back(location);
                continue;
            }
            if file.response.status != 200 || file.response.error.is_some() {
                issues.push(Finding::new(
                    &map,
                    "sitemap.unavailable",
                    format!("HTTP {}", file.response.status),
                ));
                continue;
            }
            match locations(&file.body) {
                Ok((index, urls)) => {
                    for Location { url, dates: values } in urls {
                        if !safe(&url) {
                            issues.push(Finding::new(
                                &map,
                                "sitemap.invalid",
                                "unsupported URL or embedded credentials",
                            ));
                            continue;
                        }
                        let u = self.map(&url);
                        if !safe(&u) || u.origin() != self.root.origin() {
                            issues.push(Finding::new(&map, "sitemap.external", url));
                            continue;
                        }
                        if index {
                            maps.push_back(u)
                        } else {
                            dates.record(&u, values);
                            pages.insert(u);
                        }
                    }
                }
                Err(e) => issues.push(Finding::new(&map, "sitemap.invalid", e)),
            }
        }
        self.lastmod = dates.finish();
        Ok(pages)
    }
}

// Discovery findings are stored unfiltered in snapshots, including for disabled rules.
pub(crate) fn sitemaps_complete(findings: &[Finding]) -> bool {
    !findings.iter().any(|f| match f.rule.as_str() {
        "sitemap.unavailable" | "sitemap.invalid" | "sitemap.external" => true,
        "robots.blocked" => f.evidence == "sitemap",
        _ => false,
    })
}

#[derive(Default)]
struct Lastmod(BTreeMap<Url, Option<String>>);

impl Lastmod {
    fn record(&mut self, url: &Url, values: Vec<String>) {
        let mut values = values.into_iter();
        let Some(first) = values.next() else { return };
        let mut url = url.clone();
        url.set_fragment(None);
        // A conflict stays ambiguous even if another map repeats an earlier date.
        let date = values.all(|value| value == first).then_some(first);
        self.0
            .entry(url)
            .and_modify(|prev| {
                if *prev != date {
                    *prev = None;
                }
            })
            .or_insert(date);
    }

    fn finish(self) -> BTreeMap<Url, String> {
        self.0
            .into_iter()
            .filter_map(|(url, date)| Some((url, date?)))
            .collect()
    }
}

struct Location {
    url: Url,
    dates: Vec<String>,
}

fn read_value(reader: &mut Reader<&[u8]>) -> Result<String> {
    let mut value = String::new();
    let mut nested = false;
    loop {
        match reader.read_event()? {
            Event::Text(text) => value.push_str(text.as_ref()),
            Event::CData(data) => value.push_str(data.as_ref()),
            Event::GeneralRef(reference) => {
                if let Some(ch) = reference.resolve_char_ref()? {
                    value.push(ch);
                } else {
                    value.push_str(
                        quick_xml::escape::resolve_xml_entity(reference.as_ref())
                            .context("unknown XML entity in sitemap location")?,
                    );
                }
            }
            Event::Comment(_) | Event::PI(_) => {}
            Event::Start(e) => {
                nested = true;
                reader.read_to_end(e.name())?;
            }
            Event::End(_) => return Ok(if nested { String::new() } else { value }),
            _ => anyhow::bail!("invalid or incomplete sitemap location"),
        }
    }
}

fn locations(xml: &str) -> Result<(bool, Vec<Location>)> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut entry_name = None;
    let mut depth = 0usize;
    let mut urls = vec![];
    let mut start = None;
    let mut dates = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(e) if depth == 2 && start.is_some() && e.name().as_ref() == "loc" => {
                let url = Url::parse(read_value(&mut reader)?.trim())?;
                urls.push(Location {
                    url,
                    dates: Vec::new(),
                });
            }
            Event::Start(e)
                if depth == 2
                    && start.is_some()
                    && entry_name == Some("url")
                    && e.name().as_ref() == "lastmod" =>
            {
                let value = read_value(&mut reader)?;
                if !value.trim().is_empty() {
                    dates.push(value.trim().to_owned());
                }
            }
            Event::Start(e) => {
                if depth == 0 {
                    ensure!(entry_name.is_none(), "multiple sitemap roots");
                    entry_name = Some(match e.local_name().as_ref() {
                        "sitemapindex" => "sitemap",
                        "urlset" => "url",
                        _ => anyhow::bail!("unexpected sitemap root"),
                    });
                } else if depth == 1 && Some(e.name().as_ref()) == entry_name {
                    start = Some(urls.len());
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 1
                    && let Some(first) = start.take()
                {
                    if let [entry] = &mut urls[first..] {
                        entry.dates = std::mem::take(&mut dates);
                    } else {
                        dates.clear();
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(
        depth == 0 && !urls.is_empty(),
        "empty or incomplete sitemap"
    );
    Ok((entry_name == Some("sitemap"), urls))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skips_image_locations_and_decodes_entities() {
        let (index,urls)=locations("<urlset><url><loc>https://a.test/?x=1&amp;y=2</loc><image:image><image:loc>https://b.test/</image:loc></image:image></url></urlset>").unwrap();
        assert!(!index);
        assert_eq!(urls.len(), 1);
        assert_eq!(urls[0].url.query(), Some("x=1&y=2"));
    }
    #[test]
    fn sitemap_locations_decode_entities_only_outside_cdata() {
        let (_, urls) = locations(
            r#"<urlset>
            <url><loc> <![CDATA[https://a.test/a?x=1&y=2]]> </loc></url>
            <url><loc>https://a.test/b?x=1&amp;y=2</loc></url>
            <url><loc>https://a.test/c?x=1&#38;y=2<![CDATA[&amp;z=3]]>&#x26;w=4</loc></url>
        </urlset>"#,
        )
        .unwrap();
        assert_eq!(
            urls.iter()
                .map(|entry| entry.url.as_str())
                .collect::<Vec<_>>(),
            [
                "https://a.test/a?x=1&y=2",
                "https://a.test/b?x=1&y=2",
                "https://a.test/c?x=1&y=2&amp;z=3&w=4",
            ]
        );
    }

    #[test]
    fn only_direct_dates_belong_to_a_single_page() -> Result<()> {
        let (_, urls) = locations(
            r#"<urlset xmlns:image="urn:images">
            <url><lastmod> <![CDATA[2025-02-03T15:04:00-08:00]]> </lastmod>
                <loc>https://example.org/a</loc><image:lastmod>2021-01-01</image:lastmod>
                <image:image><lastmod>2022-02-02</lastmod></image:image></url>
            <url><lastmod>2023-03-03</lastmod></url>
            <url><loc>https://example.org/b</loc><lastmod> </lastmod>
                <lastmod><other>2024-04-04</other></lastmod></url>
            <url><loc>https://example.org/c</loc><lastmod>2025-05-0&#53;</lastmod></url>
            <url><loc>https://example.org/d</loc><loc>https://example.org/e</loc>
                <lastmod>2026-06-06</lastmod></url>
        </urlset>"#,
        )?;
        assert_eq!(urls.len(), 5);
        assert_eq!(urls[0].dates, ["2025-02-03T15:04:00-08:00"]);
        assert!(urls[1].dates.is_empty());
        assert_eq!(urls[2].dates, ["2025-05-05"]);
        assert!(urls[3].dates.is_empty() && urls[4].dates.is_empty());
        let (index, maps) = locations(
            "<sitemapindex><sitemap><loc>https://example.org/map.xml</loc><lastmod>2025-01-01</lastmod></sitemap></sitemapindex>",
        )?;
        assert!(index && maps[0].dates.is_empty());
        Ok(())
    }

    #[test]
    fn mapped_date_conflicts_are_order_independent() -> Result<()> {
        let root = Url::parse("https://preview.test/")?;
        let scope = Scope::new(
            &root,
            &Crawl {
                production_origin: Some(Url::parse("https://example.org/")?),
                ..Default::default()
            },
        )?;
        let a = "<urlset><url><loc>https://example.org/a</loc><lastmod>2025-01-01</lastmod></url>
            <url><loc>https://example.org/b?q=1</loc><lastmod>2025-03-03</lastmod></url></urlset>";
        let b = "<urlset><url><loc>https://preview.test/a#section</loc><lastmod>2025-02-02</lastmod></url>
            <url><loc>https://preview.test/b?q=1</loc><lastmod>2025-03-03</lastmod></url></urlset>";
        for maps in [[a, b, a], [b, a, b]] {
            let mut dates = Lastmod::default();
            for map in maps {
                for entry in locations(map)?.1 {
                    dates.record(&scope.map(&entry.url), entry.dates);
                }
            }
            assert_eq!(
                dates.finish(),
                BTreeMap::from([(root.join("b?q=1")?, "2025-03-03".to_owned())])
            );
        }
        Ok(())
    }

    #[test]
    fn malformed_sitemap_locations_fail_discovery() {
        assert!(
            locations("<urlset><url><loc>https://example.org/</loc></url></urlset><sitemapindex/>")
                .is_err()
        );
        assert!(
            locations("<urlset><url><loc>https://a.test/</loc></url><url><loc/></url></urlset>")
                .is_err()
        );
        assert!(
            locations("<urlset><url><loc>https://a.test/&bogus;</loc></url></urlset>").is_err()
        );
        assert!(locations("<urlset><url><loc><![CDATA[https://a.test/]]>").is_err());
    }

    #[test]
    fn origin_mapping_preserves_paths_without_reinterpreting_them() {
        let root = Url::parse("https://preview.test/").unwrap();
        let scope = Scope::new(
            &root,
            &Crawl {
                production_origin: Some(Url::parse("https://a.test").unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let u = scope.map(&Url::parse("https://a.test//other.test/x?a#id").unwrap());
        assert_eq!(u.as_str(), "https://preview.test//other.test/x?a#id");
        assert!(!scope.matches(&Url::parse("https://preview.test:8000").unwrap()));
    }
}
