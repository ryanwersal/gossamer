use gossamer::{Finding, config::Config, engine};
use std::{collections::BTreeMap, fs, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    process::Command,
};

#[test]
fn domains_require_exact_hostnames() {
    for invalid in [
        "",
        "*.example.org",
        "https://example.org",
        "a/b",
        "test:123",
        "a..b",
    ] {
        let config: Config =
            toml::from_str(&format!("[links]\nfirst_party_domains=['{invalid}']")).unwrap();
        assert!(config.compile(&engine::rules()).is_err(), "{invalid}");
    }
    let config: Config =
        toml::from_str("[links]\nfirst_party_domains=['Trial.EXAMPLE.org.']").unwrap();
    let (_, _, links, _) = config.compile(&engine::rules()).unwrap();
    assert_eq!(links.first_party_domains, ["trial.example.org"]);
}

#[tokio::test]
async fn first_party_redirects_use_scoped_probes_and_keep_crawl_credentials_private() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let outside = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unlisted = format!("http://localhost:{}/", outside.local_addr().unwrap().port());
    let peer = format!("http://{}", server.local_addr().unwrap());
    let root = format!("http://localhost:{}/", server.local_addr().unwrap().port());
    let dir = tempfile::tempdir().unwrap();
    let config = format!(
        r#"
        [crawl]
        url = "{root}"
        requests_per_second = 1000
        [auth.basic]
        username_env = "TEST_USER"
        password_env = "TEST_PASS"
        [links]
        first_party_domains = ["127.0.0.1"]
        allow_private = true
        retries = 0
        [rules."redirect.internal-link"]
        permanent_only = true
        severity = "error"
        [rules."link.high-external"]
        max = 0
    "#
    );
    fs::write(dir.path().join("gossamer.toml"), config).unwrap();
    let html = format!(
        r#"
        <a href="{peer}/signup#start">Try</a><a href="{peer}/signup#start">Again</a>
        <a href="{peer}/temporary">Temporary</a>
        <img src="{peer}/icon" alt="Logo"><img src="/heavy.gif#frame" alt="Demo">
        <a href="{peer}/gone">Broken</a><img src="{unlisted}pixel" alt="">
    "#
    );
    let mut paths = BTreeMap::new();
    let serve = async {
        loop {
            let (mut stream, _) = server.accept().await.unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
            }
            let path = request.split_whitespace().nth(1).unwrap();
            *paths.entry(path.to_owned()).or_insert(0) += 1;
            let authenticated = request.to_lowercase().contains("authorization:");
            let reply = match path {
                "/" => {
                    assert!(authenticated);
                    format!("200 OK\r\nContent-Type: text/html\r\n\r\n{html}")
                }
                "/robots.txt" | "/sitemap.xml" => "404 Not Found\r\n\r\n".into(),
                "/heavy.gif" => {
                    "200 OK\r\nContent-Type: image/gif\r\nContent-Length: 4573754\r\n\r\n".into()
                }
                _ => {
                    assert!(!authenticated);
                    assert!(request.starts_with("HEAD "));
                    match path {
                        "/signup" => "301 Moved\r\nLocation: /signup/?token=secret\r\n\r\n".into(),
                        "/signup/?token=secret" => "200 OK\r\n\r\n".into(),
                        "/temporary" => format!("302 Found\r\nLocation: {root}excluded\r\n\r\n"),
                        "/icon" => format!("308 Moved\r\nLocation: {unlisted}icon\r\n\r\n"),
                        "/gone" => "410 Gone\r\n\r\n".into(),
                        _ => panic!("unexpected request {path}"),
                    }
                }
            };
            let reply = reply.replacen("\r\n", "\r\nConnection: close\r\n", 1);
            stream
                .write_all(format!("HTTP/1.1 {reply}").as_bytes())
                .await
                .unwrap();
        }
    };
    let run = async |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_gossamer"))
            .current_dir(dir.path())
            .env("TEST_USER", "user")
            .env("TEST_PASS", "pass")
            .args(["--format", "json", "--fail-on", "never"])
            .args(args)
            .kill_on_drop(true)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Vec<Finding>>(&output.stdout).unwrap()
    };
    let (live, replay) = tokio::select! {
        _ = serve => unreachable!(),
        _ = outside.accept() => panic!("unlisted host received a request"),
        result = async {
            let live = run(&["crawl", "--snapshot", "site.db"]).await;
            (live, run(&["lint", "site.db"]).await)
        } => result,
        _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("timeout"),
    };
    assert_eq!(paths["/signup"], 1);
    assert_eq!(paths["/signup/?token=secret"], 1);
    assert_eq!(paths["/temporary"], 1);
    assert_eq!(paths["/icon"], 1);
    assert_eq!(paths["/gone"], 1);
    assert!(
        live.iter()
            .any(|f| f.rule == "links.broken" && f.evidence.ends_with("/gone (HTTP 410)"))
    );
    let redirects: Vec<_> = live
        .iter()
        .filter(|f| f.rule == "redirect.internal-link")
        .collect();
    assert_eq!(redirects.len(), 1);
    assert_eq!(redirects[0].url, root);
    assert_eq!(redirects[0].severity, "error");
    assert!(redirects[0].evidence.contains("HTTP 301"));
    assert!(redirects[0].evidence.ends_with("#start)"));
    assert!(!redirects[0].evidence.contains("secret"));
    for findings in [&live, &replay] {
        assert!(
            !findings
                .iter()
                .any(|f| matches!(f.rule.as_str(), "link.high-external" | "link.no-internal"))
        );
        assert!(findings.iter().any(|f| f.rule == "asset.heavy"
            && f.severity == "warn"
            && f.url.ends_with("/heavy.gif")
            && f.evidence.ends_with(&format!("linked from {root}"))));
    }
}
