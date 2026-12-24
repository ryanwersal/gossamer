use gossamer::{
    config::Config,
    engine::{self, Audit},
    http::Crawl,
};
use std::{path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::sleep,
};
use url::Url;

async fn respond(mut socket: TcpStream, status: u16, body: &str) {
    let response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await.unwrap();
}

async fn crawl(
    mut options: Crawl,
    snapshot: Option<&Path>,
    slow: &str,
    routes: &[(&str, &str)],
) -> anyhow::Result<Audit> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let root = Url::parse(&format!("http://{}/", listener.local_addr()?))?;
    let (_, auth, _, policy) = Config::default().compile(&engine::rules())?;
    options.requests_per_second = 1000;
    options.retries = 0;
    options.probe_llms = false;
    let sitemap = format!("<urlset><url><loc>{root}</loc></url></urlset>");
    let server = async {
        let mut held = None;
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
            }
            let path = request.split_whitespace().nth(1).unwrap();
            let (status, body) = match routes.iter().find(|(p, _)| *p == path) {
                Some((_, body)) => (200, *body),
                None if path == "/robots.txt" => (200, "User-agent: *\nAllow: /"),
                None if path == "/sitemap.xml" => (200, sitemap.as_str()),
                None if path == "/failed.xml" => (503, ""),
                None => panic!("unexpected request {path}"),
            };
            if matches!(path, "/gate-a" | "/gate-b") {
                // Neither browser can finish until both have started their subrequests.
                let Some((other, other_body)) = held.take() else {
                    held = Some((socket, body));
                    continue;
                };
                respond(socket, status, body).await;
                respond(other, status, other_body).await;
            } else if !slow.is_empty() && matches!(path, "/a" | "/b") {
                // Wait for both parents before releasing the designated fast response.
                let Some((other, other_body)) = held.take() else {
                    held = Some((socket, body));
                    continue;
                };
                let (fast, slow) = if path == slow {
                    ((other, other_body), (socket, body))
                } else {
                    ((socket, body), (other, other_body))
                };
                respond(fast.0, 200, fast.1).await;
                sleep(Duration::from_millis(100)).await;
                respond(slow.0, 200, slow.1).await;
            } else {
                respond(socket, status, &body.replace("$ROOT", root.as_str())).await;
            }
        }
    };
    tokio::select! {
        result = engine::crawl(root.clone(), &options, &auth, policy.into(), snapshot) => result,
        _ = server => unreachable!(),
        _ = sleep(Duration::from_secs(10)) => panic!("crawl timed out"),
    }
}

#[tokio::test]
async fn lastmod_and_publication_evidence_survive_replay_and_retuning() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("audit.db");
    let routes = [
        (
            "/sitemap.xml",
            "<urlset><url><loc>$ROOT</loc><lastmod>2026-01-30</lastmod></url></urlset>",
        ),
        (
            "/",
            r#"<link rel="canonical" href="$ROOT">
           <meta property="article:published_time" content="2026-02-02">
           <script type="application/ld+json">{"@graph":[{"@type":"Article",
             "mainEntityOfPage":{"@id":"$ROOT"},"datePublished":"2026-02-02",
             "dateModified":"2026-02-02"}]}</script>
           <time datetime="2026-02-02">February 2</time>"#,
        ),
    ];
    let mut live = crawl(Crawl::default(), Some(&path), "", &routes).await?;
    let (options, _, links, policy) = Config::default().compile(&engine::rules())?;
    let mut replay = Audit::replay(&path, &options, &policy)?;
    live.finish(&policy, &links).await?;
    replay.finish(&policy, &links).await?;
    let id = "sitemap.lastmod-before-publication";
    let issue = live.findings.iter().find(|f| f.rule == id).unwrap();
    assert_eq!(issue.severity, "warn");
    assert!(issue.evidence.contains("3 days"));
    assert!(replay.findings.contains(issue));

    let config: Config = toml::from_str(&format!("[rules.'{id}']\ngrace_days=3"))?;
    let (_, _, _, policy) = config.compile(&engine::rules())?;
    let mut relaxed = Audit::replay(&path, &options, &policy)?;
    relaxed.finish(&policy, &links).await?;
    assert!(!relaxed.findings.iter().any(|f| f.rule == id));
    Ok(())
}

#[tokio::test]
async fn policy_review_respects_capture_scope_without_fetching_disallowed_urls()
-> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("site.db");
    let options = Crawl {
        production_origin: Some(Url::parse("https://example.org/")?),
        exclude: vec!["/private/excluded".into()],
        ..Default::default()
    };
    let routes = [
        ("/", "Home"),
        ("/robots.txt", "User-agent: *\nDisallow: /private/"),
        (
            "/sitemap.xml",
            "<urlset>
            <url><loc>https://example.org/private/listed</loc></url>
            <url><loc>https://example.org/private/excluded</loc></url>
        </urlset>",
        ),
    ];
    let live = crawl(options, Some(&path), "", &routes).await?;
    let (defaults, _, links, policy) = Config::default().compile(&engine::rules())?;
    let replay = Audit::replay(&path, &defaults, &policy)?;
    for mut audit in [live, replay] {
        let blocked = audit.root.join("/private/listed")?;
        assert!(audit.site.robots_blocked.contains(&blocked));
        assert_eq!(audit.site.responses.len(), 1);
        audit.finish(&policy, &links).await?;
        let mut issues = audit.findings.iter().filter(|f| f.rule == "aeo.access");
        assert!(issues.any(|f| f.url == blocked.as_str() && f.evidence.contains("policy-only")));
        assert!(
            !audit
                .findings
                .iter()
                .any(|f| f.rule == "aeo.access" && f.url.ends_with("excluded"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn capped_traversal_is_independent_of_parent_completion_order() {
    let options = Crawl {
        concurrency: 2,
        max_urls: 4,
        ..Crawl::default()
    };
    let routes = [
        ("/", "<a href='/a'>A</a><a href='/b'>B</a>"),
        ("/a", "<a href='/x'>X</a>"),
        ("/b", "<a href='/y'>Y</a>"),
        ("/x", "X"),
        ("/y", "Y"),
    ];
    for slow in ["/a", "/b"] {
        let audit = crawl(options.clone(), None, slow, &routes).await.unwrap();
        let paths: Vec<_> = audit.site.responses.keys().map(Url::path).collect();
        assert_eq!(paths, ["/", "/a", "/b", "/x"]);
        assert!(audit.findings.iter().any(|f| f.rule == "crawl.limit"));
    }
}

#[tokio::test]
async fn first_candidate_keeps_the_render_slot_when_it_arrives_last() {
    let options = Crawl {
        concurrency: 2,
        render: "auto".into(),
        render_paths: vec!["/a".into(), "/b".into()],
        render_limit: 1,
        // Reject the admitted render before launching an external process.
        render_timeout_secs: 0,
        ..Crawl::default()
    };
    let routes = [
        ("/", "<a href='/a'>A</a><a href='/b'>B</a>"),
        ("/a", "A"),
        ("/b", "B"),
    ];
    let audit = crawl(options, None, "/a", &routes).await.unwrap();
    for (path, rule) in [("/a", "render.failed"), ("/b", "render.limit")] {
        let url = audit.root.join(path).unwrap();
        assert!(
            audit
                .findings
                .iter()
                .any(|f| f.rule == rule && f.url == url.as_str())
        );
    }
}

#[tokio::test]
async fn invalid_render_capacity_fails_before_discovery() {
    let options = Crawl {
        render_concurrency: usize::MAX,
        ..Crawl::default()
    };
    let error = crawl(options, None, "", &[]).await.err().unwrap();
    assert!(error.to_string().contains("concurrency"));
}

#[tokio::test]
#[ignore = "requires Node.js, Playwright and Chromium"]
async fn local_browser_overlaps_renders_and_orders_discovery() {
    let options = Crawl {
        concurrency: 3,
        max_urls: 5,
        assets: false,
        render: "auto".into(),
        render_ready: Some("[data-ready]".into()),
        render_concurrency: 2,
        render_limit: 2,
        render_timeout_secs: 8,
        ..Crawl::default()
    };
    let shell = |name: &str| {
        format!(
            r#"<body><script>
        fetch('/gate-{name}').then(r => r.text()).then(html => document.body.innerHTML = html);
    </script>"#
        )
    };
    let routes = [
        (
            "/",
            "<a href='/a'>A</a><a href='/b'>B</a><a href='/c'>C</a>",
        ),
        ("/a", &shell("a")),
        ("/b", &shell("b")),
        ("/c", "<a href='/z'>Z</a>"),
        ("/gate-a", "<a href='/x' data-ready>X</a>"),
        ("/gate-b", "<a href='/y' data-ready>Y</a>"),
        ("/x", "X"),
        ("/y", "Y"),
        ("/z", "Z"),
    ];
    let audit = crawl(options, None, "", &routes).await.unwrap();
    assert_eq!(audit.rendered, 2);
    let paths: Vec<_> = audit.site.responses.keys().map(Url::path).collect();
    assert_eq!(paths, ["/", "/a", "/b", "/c", "/x"]);
}

#[tokio::test]
async fn partial_sitemap_suppresses_missing_entries_live_and_on_replay() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("site.db");
    let (mut options, _, links, policy) = Config::default().compile(&engine::rules()).unwrap();
    let routes = [
        ("/", "<a href='/product'>Product</a>"),
        ("/product", "Product"),
    ];
    let mut complete = crawl(options.clone(), None, "", &routes).await.unwrap();
    complete.finish(&policy, &links).await.unwrap();
    let product = complete.root.join("/product").unwrap();
    assert!(
        complete
            .findings
            .iter()
            .any(|f| f.rule == "sitemap.missing" && f.url == product.as_str())
    );

    options.sitemaps = vec!["/sitemap.xml".into(), "/failed.xml".into()];
    let live = crawl(options.clone(), Some(&path), "", &routes)
        .await
        .unwrap();
    let replay = Audit::replay(&path, &options, &policy).unwrap();
    for mut audit in [live, replay] {
        audit.finish(&policy, &links).await.unwrap();
        assert!(audit.site.sitemap.contains(&audit.root));
        let product = audit.root.join("/product").unwrap();
        assert!(audit.site.responses[&product].page.is_some());
        assert!(
            audit
                .findings
                .iter()
                .any(|f| f.rule == "sitemap.unavailable")
        );
        assert!(!audit.findings.iter().any(|f| f.rule == "sitemap.missing"));
    }
}

#[tokio::test]
async fn fully_excluded_crawl_preserves_existing_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("site.db");
    let prior = crawl(
        Crawl::default(),
        Some(&path),
        "",
        &[("/", "<title>Saved</title>")],
    )
    .await
    .unwrap();
    let options = Crawl {
        exclude: vec!["/**".into()],
        ..Crawl::default()
    };
    assert!(crawl(options, Some(&path), "", &[]).await.is_err());
    let (options, _, _, policy) = Config::default().compile(&engine::rules()).unwrap();
    let saved = Audit::replay(&path, &options, &policy).unwrap();
    assert_eq!(saved.root, prior.root);
    assert_eq!(
        saved.site.responses[&prior.root]
            .page
            .as_ref()
            .unwrap()
            .title,
        "Saved"
    );
}
