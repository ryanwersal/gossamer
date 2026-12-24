use gossamer::{
    Response,
    config::Config,
    engine::{self, Audit},
    http::Download,
    snapshot::Snapshot,
};
use url::Url;

#[tokio::test]
async fn an_unmet_readiness_condition_survives_offline_lint() -> anyhow::Result<()> {
    let root = Url::parse("https://example.test/")?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("site.db");
    let db = Snapshot::create(&path, &root, &Default::default(), &[])?;
    let raw = Download {
        response: Response {
            status: 200,
            headers: [("content-type".into(), "text/html".into())].into(),
            ..Default::default()
        },
        body: "<h1>Original</h1>".into(),
    };
    db.save(&root, &raw, None)?;
    db.finish(
        None,
        "",
        &[gossamer::Finding::new(
            &root,
            "render.inconclusive",
            "deadline",
        )],
    )?;
    let config: Config = toml::from_str("[rules]\n'render.inconclusive' = 'error'")?;
    let (crawl, _, links, policy) = config.compile(&engine::rules())?;
    let mut audit = Audit::replay(&path, &crawl, &policy)?;
    audit.finish(&policy, &links).await?;
    assert_eq!(audit.rendered, 0);
    assert_eq!(
        audit.site.responses[&root].page.as_ref().unwrap().h1,
        "Original"
    );
    assert!(
        audit
            .findings
            .iter()
            .any(|f| f.rule == "render.inconclusive" && f.severity == "error")
    );
    Ok(())
}

async fn replay(raw: &str, dom: &str) -> anyhow::Result<Audit> {
    replay_with(Config::default(), raw, dom).await
}

async fn replay_with(config: Config, raw: &str, dom: &str) -> anyhow::Result<Audit> {
    let root = Url::parse("https://example.test/")?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("site.db");
    let db = Snapshot::create(&path, &root, &Default::default(), &[])?;
    let html = |body: &str| Download {
        response: Response {
            status: 200,
            headers: [("content-type".into(), "text/html".into())].into(),
            bytes: body.len(),
            ..Default::default()
        },
        body: body.into(),
    };
    db.save(&root, &html(raw), Some(dom))?;
    for slug in ["help", "guide", "about", "isolated"] {
        db.save(&root.join(slug)?, &html(&format!("<h1>{slug}</h1>")), None)?;
    }
    db.finish(None, "", &[])?;
    let (crawl, _, links, policy) = config.compile(&engine::rules())?;
    let mut audit = Audit::replay(&path, &crawl, &policy)?;
    audit.finish(&policy, &links).await?;
    Ok(audit)
}

#[tokio::test]
async fn replay_detects_equal_count_link_changes_and_keeps_both_routes() -> anyhow::Result<()> {
    let audit = replay(
        r#"<title>Loading</title><nav><a href="/about">About</a></nav>
           <main id="app"><a href="/help">Start here</a></main>
           <script defer src="/app.js"></script>"#,
        r#"<title>Handbook</title><nav><a href="/about">About</a></nav>
           <main id="app"><h1>Handbook</h1><a href="/guide">Start here</a></main>
           <script defer src="/app.js"></script>"#,
    )
    .await?;
    assert_eq!(audit.rendered, 1);
    assert!(
        !audit
            .findings
            .iter()
            .any(|f| f.rule.starts_with("render.link-"))
    );
    let page = audit.site.responses[&audit.root].page.as_ref().unwrap();
    assert_eq!(page.title, "Handbook");
    let change = audit
        .findings
        .iter()
        .find(|f| f.rule == "render.changed")
        .unwrap();
    for field in ["title", "h1", "links"] {
        assert!(change.evidence.split(", ").any(|name| name == field));
    }
    let mut paths: Vec<_> = page
        .links
        .iter()
        .filter(|l| l.kind == "a")
        .map(|l| l.url.path())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, ["/about", "/guide", "/help"]);
    let orphans: Vec<_> = audit
        .findings
        .iter()
        .filter(|f| f.rule == "graph.orphan")
        .map(|f| f.url.as_str())
        .collect();
    assert_eq!(orphans, ["https://example.test/isolated"]);
    Ok(())
}

#[tokio::test]
async fn script_changes_and_reordered_destinations_are_not_navigation_changes() -> anyhow::Result<()>
{
    let audit = replay(
        r#"<a href="/guide">Guide</a><a href="/help">Help</a>"#,
        r#"<script src="/client.js"></script><a href="/help">Help</a><a href="/guide">Guide</a>"#,
    )
    .await?;
    assert!(
        !audit
            .findings
            .iter()
            .any(|f| f.rule == "render.changed" && f.evidence.contains("links"))
    );
    Ok(())
}

#[tokio::test]
async fn script_injection_alone_does_not_report_a_content_change() -> anyhow::Result<()> {
    let audit = replay(
        "<h1>Guide</h1>",
        r#"<h1>Guide</h1><script src="/app.js"></script>"#,
    )
    .await?;
    assert!(!audit.findings.iter().any(|f| f.rule == "render.changed"));
    Ok(())
}

#[tokio::test]
async fn removing_noindex_in_the_dom_preserves_the_raw_warning() -> anyhow::Result<()> {
    let audit = replay(
        r#"<meta name="robots" content="noindex"><h1>Guide</h1>"#,
        "<h1>Guide</h1>",
    )
    .await?;
    assert!(
        audit
            .findings
            .iter()
            .any(|f| f.rule == "render.changed" && f.evidence.contains("noindex"))
    );
    assert!(
        audit
            .findings
            .iter()
            .any(|f| f.rule == "robots.noindex" && f.url == audit.root.as_str())
    );
    Ok(())
}

#[tokio::test]
async fn replay_keeps_readable_html_when_hydration_leaves_an_empty_body() -> anyhow::Result<()> {
    let audit = replay_with(
        toml::from_str("[rules]\n'render.link-removed' = 'info'")?,
        "<title>Help</title><main><h1>Getting started</h1><a href='/guide'>Open the guide</a></main>",
        "<title>Loading</title><main></main>",
    )
    .await?;
    let page = audit.site.responses[&audit.root].page.as_ref().unwrap();
    assert!(
        audit
            .findings
            .iter()
            .any(|f| f.rule == "render.changed" && f.url == audit.root.as_str())
    );
    assert!(
        !audit
            .findings
            .iter()
            .any(|f| f.rule == "render.link-removed")
    );
    assert_eq!(page.title, "Help");
    assert_eq!(page.h1, "Getting started");
    Ok(())
}

#[tokio::test]
async fn optional_render_review_reports_distinct_internal_destinations() -> anyhow::Result<()> {
    let audit = replay_with(
        toml::from_str("[rules]\npreset = 'all'")?,
        r##"<a href="/help#one">Help</a><a href="/help#two">Help again</a>
            <a href="/about#top">About</a><a href="#local">Local</a>
            <a href="https://other.test/">Other</a><script src="/old.js"></script>"##,
        r#"<h1>Guide</h1><a href="/about#end">About</a>
           <a href="/guide?part=1#intro">Intro</a><a href="/guide?part=1">Intro again</a>
           <a href="/guide?part=2">Next</a><a href="https://user@example.test/private">Private</a>
           <link rel="canonical" href="/canonical"><script src="/client.js"></script>"#,
    )
    .await?;
    let changes: Vec<_> = audit
        .findings
        .iter()
        .filter(|f| f.rule.starts_with("render.link-"))
        .map(|f| {
            assert_eq!(f.url, audit.root.as_str());
            assert_eq!(f.severity, "info");
            (f.rule.as_str(), f.evidence.as_str())
        })
        .collect();
    assert_eq!(
        changes,
        [
            ("render.link-added", "https://example.test/guide?part=1"),
            ("render.link-added", "https://example.test/guide?part=2"),
            ("render.link-removed", "https://example.test/help"),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn image_only_navigation_is_still_a_rendered_destination() -> anyhow::Result<()> {
    let audit = replay_with(
        toml::from_str("[rules]\n'render.link-added' = 'info'")?,
        "<main>Loading the guide</main>",
        r#"<a href="/guide"><img src="/icon.png"></a>"#,
    )
    .await?;
    assert!(
        audit
            .findings
            .iter()
            .any(|f| f.rule == "render.link-added" && f.evidence == "https://example.test/guide")
    );
    Ok(())
}
