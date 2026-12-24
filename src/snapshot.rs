use crate::{
    Finding,
    http::{Crawl, Download},
};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use url::Url;

pub struct Snapshot(Connection);

impl Snapshot {
    pub fn create(
        path: &Path,
        root: &Url,
        sitemap: &BTreeSet<Url>,
        issues: &[Finding],
    ) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("BEGIN IMMEDIATE;
          CREATE TABLE IF NOT EXISTS metadata(root TEXT, sitemap TEXT, issues TEXT);
          CREATE TABLE IF NOT EXISTS documents(url TEXT PRIMARY KEY, response TEXT, body TEXT, rendered TEXT);
          CREATE TABLE IF NOT EXISTS discovery(id INTEGER PRIMARY KEY, lastmod TEXT, includes TEXT, excludes TEXT);
          DELETE FROM discovery; DELETE FROM metadata; DELETE FROM documents;")?;
        db.execute(
            "INSERT INTO metadata VALUES(?,?,?)",
            params![
                root.as_str(),
                serde_json::to_string(sitemap)?,
                serde_json::to_string(issues)?
            ],
        )?;
        Ok(Self(db))
    }
    pub fn save_discovery(&self, dates: &BTreeMap<Url, String>, crawl: &Crawl) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO discovery VALUES(1,?,?,?)",
            params![
                serde_json::to_string(dates)?,
                serde_json::to_string(&crawl.include)?,
                serde_json::to_string(&crawl.exclude)?
            ],
        )?;
        Ok(())
    }

    pub fn discovery(&self, crawl: &mut Crawl) -> Result<BTreeMap<Url, String>> {
        if !self.0.table_exists(None, "discovery")? {
            return Ok(BTreeMap::new());
        }
        let row: Option<(String, String, String)> = self
            .0
            .query_row(
                "SELECT lastmod,includes,excludes FROM discovery WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((dates, include, exclude)) = row else {
            return Ok(BTreeMap::new());
        };
        let dates = serde_json::from_str(&dates)?;
        (crawl.include, crawl.exclude) = (
            serde_json::from_str(&include)?,
            serde_json::from_str(&exclude)?,
        );
        Ok(dates)
    }

    pub fn save(&self, url: &Url, file: &Download, rendered: Option<&str>) -> Result<()> {
        self.0
            .prepare_cached("INSERT INTO documents VALUES(?,?,?,?)")?
            .execute(params![
                url.as_str(),
                serde_json::to_string(&file.response)?,
                file.body,
                rendered
            ])?;
        Ok(())
    }
    pub fn finish(self, production: Option<&Url>, robots: &str, issues: &[Finding]) -> Result<()> {
        let runtime: Vec<_> = issues
            .iter()
            .filter(|f| {
                matches!(
                    f.rule.as_str(),
                    "robots.blocked"
                        | "crawl.limit"
                        | "render.failed"
                        | "render.limit"
                        | "render.inconclusive"
                )
            })
            .collect();
        self.0.execute_batch(
            "CREATE TABLE IF NOT EXISTS capture(origin TEXT, runtime TEXT, robots TEXT); DELETE FROM capture;",
        )?;
        self.0.execute(
            "INSERT INTO capture VALUES(?,?,?)",
            params![
                production.map(Url::as_str),
                serde_json::to_string(&runtime)?,
                robots
            ],
        )?;
        self.0.execute_batch("COMMIT")?;
        Ok(())
    }
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self(Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?))
    }
    pub fn capture(&self) -> Result<(Option<Url>, Vec<Finding>, String)> {
        let (origin, runtime, robots): (Option<String>, String, String) =
            self.0
                .query_row("SELECT origin,runtime,robots FROM capture", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
        Ok((
            origin.map(|s| Url::parse(&s)).transpose()?,
            serde_json::from_str(&runtime)?,
            robots,
        ))
    }
    pub fn metadata(&self) -> Result<(Url, BTreeSet<Url>, Vec<Finding>)> {
        let (root, urls, issues): (String, String, String) =
            self.0
                .query_row("SELECT root,sitemap,issues FROM metadata", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
        Ok((
            Url::parse(&root)?,
            serde_json::from_str(&urls)?,
            serde_json::from_str(&issues)?,
        ))
    }
    pub fn visit(&self, mut visit: impl FnMut(Url, Download, Option<String>)) -> Result<()> {
        let mut stmt = self
            .0
            .prepare("SELECT url,response,body,rendered FROM documents")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            visit(
                Url::parse(row.get_ref(0)?.as_str()?)?,
                Download {
                    response: serde_json::from_str(row.get_ref(1)?.as_str()?)?,
                    body: row.get(2)?,
                },
                row.get(3)?,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_dates_and_only_the_captured_filters() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("site.db");
        let root = Url::parse("https://example.org/")?;
        let dates = BTreeMap::from([(root.join("guide")?, "2025-01-02T12:30:00+04:00".to_owned())]);
        let crawl = Crawl {
            include: vec!["/guide*".into()],
            exclude: vec!["/guide/private".into()],
            ..Default::default()
        };
        let db = Snapshot::create(&path, &root, &BTreeSet::new(), &[])?;
        db.save_discovery(&BTreeMap::new(), &Crawl::default())?;
        db.save_discovery(&dates, &crawl)?;
        db.finish(None, "", &[])?;

        let mut replay = Crawl {
            max_urls: 7,
            ..Default::default()
        };
        assert_eq!(Snapshot::open(&path)?.discovery(&mut replay)?, dates);
        assert_eq!(replay.include, crawl.include);
        assert_eq!(replay.exclude, crawl.exclude);
        assert_eq!(replay.max_urls, 7);

        let db = Snapshot::create(&path, &root, &BTreeSet::new(), &[])?;
        db.save_discovery(&BTreeMap::new(), &Crawl::default())?;
        db.finish(None, "", &[])?;
        assert!(Snapshot::open(&path)?.discovery(&mut replay)?.is_empty());
        assert!(replay.include.is_empty() && replay.exclude.is_empty());
        Ok(())
    }

    #[test]
    fn old_snapshot_preserves_caller_filters() -> Result<()> {
        let db = Snapshot(Connection::open_in_memory()?);
        let mut crawl = Crawl {
            include: vec!["/docs/*".into()],
            exclude: vec!["/draft/*".into()],
            ..Default::default()
        };
        assert!(db.discovery(&mut crawl)?.is_empty());
        assert_eq!(crawl.include, ["/docs/*"]);
        assert_eq!(crawl.exclude, ["/draft/*"]);
        Ok(())
    }
}
