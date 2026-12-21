use gossamer::{
    config::Config,
    engine::{self, Audit},
    http::Crawl,
};
use std::sync::Arc;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use url::Url;

#[tokio::test]
async fn offline_replay_preserves_partial_coverage_and_production_mapping() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = Url::parse(&format!("http://{}/", server.local_addr().unwrap())).unwrap();
    let requests = tokio::spawn(async move {
        let mut paths = vec![];
        for _ in 0..4 {
            let (mut stream, _) = server.accept().await.unwrap();
            let mut bytes = [0; 4096];
            let n = stream.read(&mut bytes).await.unwrap();
            let request = String::from_utf8_lossy(&bytes[..n]);
            let path = request.split_whitespace().nth(1).unwrap();
            let (kind, body) = match path {
                "/robots.txt" => ("text/plain", "User-agent: *\nDisallow: /private\n"),
                "/sitemap.xml" => (
                    "application/xml",
                    "<urlset><url><loc>https://example.org/</loc></url><url><loc>https://example.org/two</loc></url></urlset>",
                ),
                "/" => (
                    "text/html",
                    r#"<title>Example</title><link rel="canonical" href="https://example.org/"><a href="/private">blocked</a><a href="https://example.org/two#missing">About</a><a href="/two#missing">Again</a><a href="/third">More</a>"#,
                ),
                "/two" => (
                    "text/html",
                    r#"<link rel="canonical" href="https://example.org/private"><h1>About</h1>"#,
                ),
                _ => panic!("unexpected request {path}"),
            };
            paths.push(path.to_string());
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
        paths
    });
    let config: Config = toml::from_str(
        r#"
[crawl]
max_urls=2
requests_per_second=1000
production_origin="https://example.org"
[rules]
"title.missing"="off"
[[overrides]]
paths=["/two"]
rules={"title.missing"="warn"}
[[custom_rules]]
id="site.missing-main"
selector="main"
severity="error"
"#,
    )
    .unwrap();
    let (c, auth, links, policy) = config.compile(&engine::rules()).unwrap();
    let policy = Arc::new(policy);
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("test.db");
    let mut audit = engine::crawl(root.clone(), &c, &auth, policy.clone(), Some(&path))
        .await
        .unwrap();
    assert_eq!(requests.await.unwrap().len(), 4);
    audit.finish(&policy, &links).await.unwrap();
    let mut offline = Audit::replay(&path, &Crawl::default(), &policy).unwrap();
    offline.finish(&policy, &links).await.unwrap();
    assert_eq!(audit.findings, offline.findings);
    assert_eq!(
        offline.site.responses[&root]
            .page
            .as_ref()
            .unwrap()
            .canonical
            .as_ref(),
        Some(&root)
    );
    for rule in [
        "robots.blocked",
        "crawl.limit",
        "links.missing-fragment",
        "title.missing",
    ] {
        assert_eq!(
            audit.findings.iter().filter(|f| f.rule == rule).count(),
            1,
            "{rule}"
        );
    }
    assert_eq!(
        audit
            .findings
            .iter()
            .filter(|f| f.rule == "site.missing-main")
            .count(),
        2
    );
    for rule in ["canonical.blocked", "sitemap.non-canonical"] {
        let sources: Vec<_> = audit
            .findings
            .iter()
            .filter(|f| f.rule == rule)
            .map(|f| f.url.as_str())
            .collect();
        assert_eq!(sources, [root.join("/two").unwrap().as_str()], "{rule}");
    }
}

#[test]
fn rule_registry_and_example_are_consistent() {
    let rules = engine::rules();
    let config: Config = toml::from_str(include_str!("../gossamer.example.toml")).unwrap();
    let (_, _, _, policy) = config.compile(&rules).unwrap();
    let mut unknown = vec![gossamer::Finding::new(
        "https://example.org/",
        "unknown.rule",
        "",
    )];
    assert!(policy.apply(&mut unknown).is_err());
    let bad: Config = toml::from_str("[rules]\n\"title.mising\"='warn'").unwrap();
    assert!(bad.compile(&rules).is_err());
}

#[test]
fn hidden_links_are_crawled_with_optional_empty_anchor_reporting() {
    let url = Url::parse("https://example.org/").unwrap();
    let html = scraper::Html::parse_document(
        r#"<aside hidden><a href="/status"></a><a href="/more">More</a></aside>
           <a href="/unnamed"></a>"#,
    );
    for include_hidden in [false, true] {
        let config: Config = if include_hidden {
            toml::from_str("[rules.'link.empty-anchor']\ninclude_hidden=true").unwrap()
        } else {
            Config::default()
        };
        let (_, _, _, policy) = config.compile(&engine::rules()).unwrap();
        let (page, findings) = gossamer::page::analyze(&url, &html, &policy.options);
        assert_eq!(page.links[0].url.path(), "/status");
        assert!(!findings.iter().any(|f| f.rule == "link.generic-anchor"));
        let empty: Vec<_> = findings
            .iter()
            .filter(|f| f.rule == "link.empty-anchor")
            .map(|f| f.evidence.as_str())
            .collect();
        if include_hidden {
            assert_eq!(empty, ["/status", "/unnamed"]);
        } else {
            assert_eq!(empty, ["/unnamed"]);
        }
    }
}

#[test]
fn optional_image_and_anchor_advice_respects_presets_and_overrides() {
    let url = Url::parse("https://example.org/").unwrap();
    let html = scraper::Html::parse_document(
        r#"<a href="/home" aria-label="Home"><img src="logo.png" alt=""></a>"#,
    );
    let advice = |settings: &str| {
        let config: Config = toml::from_str(settings).unwrap();
        let (_, _, _, policy) = config.compile(&engine::rules()).unwrap();
        let (_, mut findings) = gossamer::page::analyze(&url, &html, &policy.options);
        policy.apply(&mut findings).unwrap();
        findings
            .into_iter()
            .filter(|f| {
                matches!(
                    f.rule.as_str(),
                    "image.missing-title" | "link.no-anchor-text"
                )
            })
            .map(|f| f.rule)
            .collect::<Vec<_>>()
    };
    assert!(advice("").is_empty());
    assert_eq!(
        advice("[rules]\npreset='all'"),
        ["image.missing-title", "link.no-anchor-text"]
    );
    assert_eq!(
        advice("[rules]\n'image.missing-title'='info'"),
        ["image.missing-title"]
    );
}

#[test]
fn page_rules_separate_image_headings_and_navigation_from_main_copy() {
    let url = Url::parse("https://example.org/docs/topic/docs/").unwrap();
    let html = scraper::Html::parse_document(
        r#"<nav>many links and more links</nav><main><h1><img alt="Heading"></h1><a href="/about">Find out more</a></main>"#,
    );
    let options = toml::from_str("[\"content.thin\"]\nmin=5").unwrap();
    let (page, findings) = gossamer::page::analyze(&url, &html, &options);
    assert_eq!(page.h1, "Heading");
    for id in ["h1.image-only", "content.thin", "link.generic-anchor"] {
        assert!(findings.iter().any(|f| f.rule == id), "{id}");
    }
    assert!(
        gossamer::meta::analyze(&url, &Default::default(), Some(&html), &options)
            .iter()
            .any(|f| f.rule == "url.repeated-path")
    );
}

#[test]
fn inherited_config_merges_rule_tables_and_rejects_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.toml");
    let local = dir.path().join("site.toml");
    std::fs::write(&base, "[rules.'title.too-long']\nmax=54").unwrap();
    std::fs::write(
        &local,
        "extends='base.toml'\n[rules.'title.too-long']\nseverity='error'",
    )
    .unwrap();
    let (_, _, _, policy) = Config::read(&local)
        .unwrap()
        .compile(&engine::rules())
        .unwrap();
    assert_eq!(
        policy.options["title.too-long"]["max"].as_integer(),
        Some(54)
    );
    std::fs::write(base, "extends='site.toml'").unwrap();
    assert!(Config::read(&local).is_err());
}

#[test]
fn aeo_cli_combines_access_markdown_and_observed_citations() {
    use gossamer::{Response, http::Download, snapshot::Snapshot};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("site.db");
    let root = Url::parse("https://example.org/").unwrap();
    let snapshot = Snapshot::create(&db, &root, &Default::default(), &[]).unwrap();
    for (path, mime, body) in [
        (
            "/",
            "text/html",
            "<meta name=robots content=nosnippet><title>Page</title>",
        ),
        (
            "/llms.txt",
            "text/plain",
            "# Example\n\n## Docs\n\n- [Broken](/old)",
        ),
        ("/old", "text/html", "Missing"),
    ] {
        snapshot
            .save(
                &root.join(path).unwrap(),
                &Download {
                    response: Response {
                        status: if path == "/old" { 404 } else { 200 },
                        headers: [("content-type".into(), mime.into())].into(),
                        ..Default::default()
                    },
                    body: body.into(),
                },
                None,
            )
            .unwrap();
    }
    snapshot
        .finish(None, "User-agent: OAI-SearchBot\nDisallow: /", &[])
        .unwrap();
    std::fs::write(
        dir.path().join("answers.json"),
        r#"[{"provider":"demo","query":"how","urls":["https://example.org/old"]}]"#,
    )
    .unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_gossamer"))
        .current_dir(dir.path())
        .args([
            "lint",
            "site.db",
            "--aeo",
            "--citations",
            "answers.json",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let issues: Vec<gossamer::Finding> = serde_json::from_slice(&result.stdout).unwrap();
    for id in [
        "aeo.access",
        "answers.snippet-blocked",
        "citation.broken",
        "markdown.llms-broken",
    ] {
        assert!(issues.iter().any(|f| f.rule == id), "{id} {issues:?}");
    }
    assert!(!issues.iter().any(|f| f.rule == "h1.missing"));

    std::fs::write(
        dir.path().join("gossamer.toml"),
        r#"[plugins]
aeo = false
[rules]
"aeo.access" = "error"
"#,
    )
    .unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_gossamer"))
        .current_dir(dir.path())
        .args(["lint", "site.db", "--format", "json"])
        .output()
        .unwrap();
    let issues: Vec<gossamer::Finding> = serde_json::from_slice(&result.stdout).unwrap();
    assert!(!gossamer::aeo::rules().any(|rule| issues.iter().any(|f| f.rule == rule.id)));
    assert!(issues.iter().any(|f| f.rule == "h1.missing"));
    assert!(issues.iter().any(|f| f.rule == "http.error"));
}

#[tokio::test]
async fn successful_oversized_document_is_unverified_instead_of_broken() {
    use gossamer::{Response, http::Download, snapshot::Snapshot};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("site.db");
    let root = Url::parse("https://example.org/").unwrap();
    let snapshot = Snapshot::create(&db, &root, &Default::default(), &[]).unwrap();
    for (path, body, error) in [
        ("/llms.txt", "# Site\n\n## Pages\n\n- [Big](/big.md)", None),
        (
            "/big.md",
            "",
            Some("response exceeds 1024 bytes".to_owned()),
        ),
    ] {
        snapshot
            .save(
                &root.join(path).unwrap(),
                &Download {
                    response: Response {
                        status: 200,
                        error,
                        ..Default::default()
                    },
                    body: body.into(),
                },
                None,
            )
            .unwrap();
    }
    snapshot.finish(None, "", &[]).unwrap();
    let (crawl, _, links, policy) = Config::default().compile(&engine::rules()).unwrap();
    let mut audit = Audit::replay(&db, &crawl, &policy).unwrap();
    audit.finish(&policy, &links).await.unwrap();
    assert!(audit.findings.iter().any(|f| f.rule == "http.incomplete"));
    assert!(!audit.findings.iter().any(|f| matches!(
        f.rule.as_str(),
        "links.broken" | "markdown.llms-broken" | "markdown.empty"
    )));
}
