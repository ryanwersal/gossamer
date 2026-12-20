use gossamer::{
    Response,
    config::Config,
    engine::{self, Audit},
    http::Download,
    snapshot::Snapshot,
};
use url::Url;

async fn replay(raw: &str, dom: &str) -> anyhow::Result<Audit> {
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
    let (crawl, _, links, policy) = Config::default().compile(&engine::rules())?;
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
    let page = audit.site.responses[&audit.root].page.as_ref().unwrap();
    assert_eq!(page.title, "Handbook");
    let change = audit
        .findings
        .iter()
        .find(|f| f.rule == "render.changed")
        .unwrap();
    for field in ["title", "links"] {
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
async fn replay_keeps_readable_html_when_hydration_leaves_an_empty_body() -> anyhow::Result<()> {
    let audit = replay(
        "<title>Help</title><main><h1>Getting started</h1><p>Open the guide.</p></main>",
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
    assert_eq!(page.title, "Help");
    assert_eq!(page.h1, "Getting started");
    Ok(())
}
