use gossamer::Finding;
use std::{collections::HashSet, fs, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
};

async fn cli(dir: &tempfile::TempDir, args: &[&str]) -> Vec<Finding> {
    let output = Command::new(env!("CARGO_BIN_EXE_gossamer"))
        .current_dir(dir.path())
        .args(["--format", "json", "--fail-on", "never"])
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}: {stderr}");
    serde_json::from_slice(&output.stdout).unwrap()
}

async fn exercise(alternates: bool, aeo: bool) {
    let site = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let production = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = |s: &TcpListener| format!("http://{}", s.local_addr().unwrap());
    let root = format!("{}/", origin(&site));
    let dir = tempfile::tempdir().unwrap();
    let config = format!(
        r#"
        [crawl]
        url = "{root}"
        markdown_alternates = {alternates}
        assets = false
        production_origin = "{}"
        exclude = ["/excluded"]
        requests_per_second = 1000
        retries = 0
        [plugins]
        aeo = {aeo}
    "#,
        origin(&production)
    );
    fs::write(dir.path().join("gossamer.toml"), config).unwrap();
    let html = format!(
        r##"<!doctype html><head>
        <link rel="alternate" type="text/markdown" href="/read?lang=en#one">
        <link rel="alternate" type="text/markdown" href="/read?lang=en#two">
        <link rel="alternate" type="text/markdown" href="/read?lang=fr">
        <link rel="alternate" type="text/markdown" href="/previous">
        <link rel="alternate" type="text/markdown" href="/ordinary">
        <link rel="alternate" type="text/markdown" href="/shared-error">
        <link rel="alternate" type="text/markdown" href="/redirect-shared">
        <link rel="alternate" type="text/markdown" href="/disguised">
        <link rel="alternate" type="text/markdown" href="{}/wrong">
        <link rel="alternate" type="text/markdown" href="{}/outside">
        <link rel="alternate" type="text/markdown" href="#self">
        <link rel="alternate" type="text/markdown" href="/private">
        <link rel="alternate" type="text/markdown" href="/excluded">
        <link rel="alternate" type="text/plain" href="/plain">
        <link rel="alternate" href="/implicit.md">
        <link rel="preload" type="text/markdown" href="/preload">
        </head><body id="self"><a href="/ordinary">Home</a><a href="/shared-error">Missing</a></body>"##,
        origin(&production),
        origin(&other)
    );
    let enabled = alternates && aeo;
    let probes = [
        "/read?lang=en",
        "/read?lang=fr",
        "/wrong",
        "/previous",
        "/gone",
        "/redirect-shared",
        "/disguised",
    ];
    let mut pending = HashSet::from(["/", "/robots.txt", "/sitemap.xml", "/ordinary"]);
    pending.insert("/shared-error");
    if enabled {
        pending.extend(probes);
    }
    let robots = "User-agent: *\nDisallow: /private\n";
    let server = async {
        loop {
            let (mut socket, _) = site.accept().await.unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
            }
            let path = request.split_whitespace().nth(1).unwrap();
            assert!(pending.remove(path), "unexpected request {path}");
            let accepts = |h: &str| h.eq_ignore_ascii_case("accept: text/markdown");
            let markdown = request.lines().any(accepts);
            assert_eq!(markdown, probes.contains(&path), "{request}");
            let (status, mime, body) = match path {
                "/robots.txt" => ("200 OK", "text/plain", robots),
                "/sitemap.xml" | "/read?lang=fr" => ("404 Not Found", "text/plain", ""),
                "/" => ("200 OK", "text/html", html.as_str()),
                "/ordinary" => (
                    "200 OK",
                    "text/html",
                    r#"<link rel="alternate" type="text/markdown" href="/previous">"#,
                ),
                "/previous" => (
                    "301 Moved Permanently\r\nLocation: /gone#example",
                    "text/plain",
                    "",
                ),
                "/redirect-shared" => ("302 Found\r\nLocation: /shared-error", "text/plain", ""),
                "/gone" | "/shared-error" => ("410 Gone", "text/plain", ""),
                "/read?lang=en" => ("200 OK", "text/markdown", "# Welcome\n"),
                "/wrong" => ("200 OK", "text/html", "<a href='/trap'>HTML</a>"),
                "/disguised" => ("200 OK", "text/markdown", "<!doctype html><html></html>"),
                _ => panic!("unexpected request {path}"),
            };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    };
    let run = async {
        let crawl = cli(&dir, &["crawl", "--snapshot", "site.db"]).await;
        if enabled {
            assert_eq!(cli(&dir, &["lint", "site.db"]).await, crawl);
        }
        crawl
    };
    let mut issues = tokio::select! {
        result = run => result,
        _ = server => unreachable!(),
        _ = production.accept() => panic!("production URL was not mapped"),
        _ = other.accept() => panic!("cross-origin request"),
        _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("CLI timed out"),
    };
    assert!(pending.is_empty(), "missing requests: {pending:?}");
    issues.retain(|f| f.rule.starts_with("markdown.alternate-"));
    assert_eq!(issues.len(), if enabled { 5 } else { 0 }, "{issues:?}");
    if enabled {
        let redirected: HashSet<_> = issues
            .iter()
            .filter(|f| {
                f.rule == "markdown.alternate-broken"
                    && f.evidence.contains("/previous")
                    && f.evidence.contains("/gone (HTTP 410)")
            })
            .map(|f| f.url.clone())
            .collect();
        assert_eq!(
            redirected,
            HashSet::from([root.clone(), format!("{root}ordinary")])
        );
        issues.retain(|f| !f.evidence.contains("/previous"));
        let issue = |rule| issues.iter().find(|f| f.rule == rule).unwrap();
        let broken = issue("markdown.alternate-broken");
        assert_eq!(broken.url, root);
        assert!(broken.evidence.contains(&format!("{root}read?lang=fr")));
        assert!(broken.evidence.contains("HTTP 404"));
        for path in ["/wrong", "/disguised"] {
            assert!(issues.iter().any(|f| f.rule == "markdown.alternate-format"
                && f.url == root
                && f.evidence.contains(path)));
        }
    }
}

#[tokio::test]
async fn probes_scoped_markdown_alternates_and_replays_the_same_findings() {
    exercise(true, true).await;
}

#[tokio::test]
async fn alternate_probes_require_both_opt_ins() {
    exercise(false, true).await;
    exercise(true, false).await;
}
