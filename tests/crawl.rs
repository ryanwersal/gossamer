use gossamer::{
    config::Config,
    engine::{self, Audit},
};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use url::Url;

async fn crawl(replies: &[&str]) -> anyhow::Result<Audit> {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let root = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let (mut options, auth, _, policy) = Config::default().compile(&engine::rules()).unwrap();
    options.probe_llms = false;
    options.requests_per_second = 1000;
    options.max_bytes = 32;
    options.retries = 1;
    let mut expected = replies.iter();
    let server = async {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
            }
            let path = request.split_whitespace().nth(1).unwrap();
            let reply: &str = match path {
                "/robots.txt" | "/sitemap.xml" => "404 Not Found\r\nContent-Length: 0\r\n\r\n",
                "/" => expected.next().expect("unexpected root request"),
                _ => panic!("unexpected request {path}"),
            };
            let reply = reply.replacen("\r\n", "\r\nConnection: close\r\n", 1);
            stream
                .write_all(format!("HTTP/1.1 {reply}").as_bytes())
                .await
                .unwrap();
        }
    };
    let result = tokio::select! {
        result = engine::crawl(root, &options, &auth, policy.into(), None) => result,
        _ = server => unreachable!(),
        _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("crawl timed out"),
    };
    assert_eq!(expected.len(), 0, "missing requests");
    result
}

#[tokio::test]
async fn root_access_denial_stops_without_retrying() {
    for status in [401, 403] {
        let reply = format!("{status} Denied\r\nContent-Length: 0\r\n\r\n");
        let error = crawl(&[&reply]).await.err().expect("crawl must fail");
        let expected = format!("access denied at crawl root (HTTP {status})");
        assert!(error.to_string().contains(&expected), "{error}");
    }
}

#[tokio::test]
async fn retries_busy_root_and_limits_the_cumulative_streamed_body() {
    let busy = "503 Busy\r\nRetry-After: 0\r\nContent-Length: 0\r\n\r\n";
    let chunks = concat!(
        "200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\n\r\n",
        "10\r\n0123456789abcdef\r\n10\r\n0123456789abcdef\r\n"
    );
    let exact = format!("{chunks}0\r\n\r\n");
    let audit = crawl(&[busy, &exact]).await.unwrap();
    let response = &audit.site.responses[&audit.root];
    assert_eq!(response.bytes, 32);
    assert!(response.page.is_some());
    assert!(!audit.findings.iter().any(|f| f.rule == "http.incomplete"));

    let oversized = format!("{chunks}1\r\nx\r\n0\r\n\r\n");
    let audit = crawl(&[&oversized]).await.unwrap();
    let response = &audit.site.responses[&audit.root];
    assert_eq!(response.status, 200);
    assert_eq!(response.error.as_deref(), Some("response exceeds 32 bytes"));
    assert!(response.page.is_none());
    assert!(audit.findings.iter().any(|f| f.rule == "http.incomplete"));
}

#[tokio::test]
async fn image_sizes_use_known_lengths_or_bounded_chunk_counts() {
    let known = "200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: 100001\r\n\r\n";
    let audit = crawl(&[known]).await.unwrap();
    assert!(audit.findings.iter().any(|f| f.rule == "image.large"));
    let chunks = concat!(
        "200 OK\r\nContent-Type: Image/Svg+Xml; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\n",
        "10\r\n0123456789abcdef\r\n10\r\n0123456789abcdef\r\n"
    );
    let exact = format!("{chunks}0\r\n\r\n");
    let audit = crawl(&[&exact]).await.unwrap();
    let response = &audit.site.responses[&audit.root];
    assert_eq!(response.bytes, 32);
    assert!(response.error.is_none());
    let oversized = format!("{chunks}1\r\nx\r\n0\r\n\r\n");
    let audit = crawl(&[&oversized]).await.unwrap();
    assert!(audit.findings.iter().any(|f| f.rule == "http.incomplete"));
    let config: Config = toml::from_str("[rules.'image.large']\nmax=32").unwrap();
    let (_, _, _, policy) = config.compile(&engine::rules()).unwrap();
    let mut findings = vec![];
    gossamer::checks::analyze(
        &audit.root,
        &audit.site.responses[&audit.root],
        &policy,
        &mut findings,
    );
    assert!(
        findings
            .iter()
            .any(|f| f.rule == "image.large" && f.evidence == "at least 33 bytes")
    );
}

#[tokio::test]
async fn heavy_assets_use_mime_and_a_strict_configurable_byte_budget() {
    for (mime, size, heavy) in [
        ("image/gif", 1_000_000, false),
        ("Image/Gif; version=89a", 1_000_001, true),
        ("video/mp4", 9_000_000, true),
        ("application/javascript", 2_000_000, true),
        ("font/woff2", 2_000_000, true),
        ("application/pdf", 2_000_000, true),
        ("application/json", 2_000_000, false),
    ] {
        let reply = format!("200 OK\r\nContent-Type: {mime}\r\nContent-Length: {size}\r\n\r\n");
        let audit = crawl(&[&reply]).await.unwrap();
        assert_eq!(
            audit.findings.iter().any(|f| f.rule == "asset.heavy"),
            heavy,
            "{mime} {size}"
        );
    }

    let chunked = concat!(
        "200 OK\r\nContent-Type: audio/mpeg\r\nTransfer-Encoding: chunked\r\n\r\n",
        "10\r\n0123456789abcdef\r\n10\r\n0123456789abcdef\r\n1\r\nx\r\n0\r\n\r\n"
    );
    let audit = crawl(&[chunked]).await.unwrap();
    let config: Config = toml::from_str("[rules.'asset.heavy']\nmax=32\nseverity='error'").unwrap();
    let (_, _, _, policy) = config.compile(&engine::rules()).unwrap();
    let mut findings = vec![];
    gossamer::checks::analyze(
        &audit.root,
        &audit.site.responses[&audit.root],
        &policy,
        &mut findings,
    );
    policy.apply(&mut findings).unwrap();
    assert!(findings.iter().any(|f| f.rule == "asset.heavy"
        && f.severity == "error"
        && f.evidence == "audio/mpeg: at least 33 bytes (max 32)"));
}

#[tokio::test]
async fn cache_validation_is_not_a_redirect_even_with_a_location_header() {
    let audit = crawl(&["304 Not Modified\r\nLocation: /elsewhere\r\n\r\n"])
        .await
        .unwrap();
    assert!(audit.site.responses[&audit.root].location.is_none());
    assert!(!audit.findings.iter().any(|f| f.rule == "http.redirect"));
}

#[tokio::test]
async fn blank_locations_do_not_resolve_to_self() -> anyhow::Result<()> {
    let mut audit = crawl(&["302 Found\r\nLocation:  \r\nContent-Length: 0\r\n\r\n"]).await?;
    assert!(audit.site.responses[&audit.root].location.is_none());
    let (_, _, links, policy) = Config::default().compile(&engine::rules())?;
    audit.finish(&policy, &links).await?;
    assert!(
        audit
            .findings
            .iter()
            .any(|f| f.rule == "redirect.invalid-target")
    );
    assert!(!audit.findings.iter().any(|f| f.rule == "redirect.loop"));
    Ok(())
}

#[tokio::test]
async fn redirect_to_another_port_stays_outside_the_crawl() {
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let location = format!("http://{}/other?token=private", other.local_addr().unwrap());
    let reply = format!("302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n");
    let replies = [reply.as_str()];
    let audit = tokio::select! {
        result = crawl(&replies) => result.unwrap(),
        _ = other.accept() => panic!("followed redirect across origins"),
    };
    assert_eq!(audit.site.responses.len(), 1);
    let response = &audit.site.responses[&audit.root];
    assert_eq!(response.status, 302);
    assert_eq!(response.location, Some(Url::parse(&location).unwrap()));
    assert!(
        !audit
            .findings
            .iter()
            .any(|f| f.evidence.contains("private"))
    );
}

#[tokio::test]
async fn robots_scope_resets_on_the_next_header_line() {
    for (directives, expected) in [
        ("bingbot: noindex", false),
        ("bingbot: nofollow, noindex", false),
        ("bingbot: nofollow\r\nX-Robots-Tag: noindex", true),
        ("googlebot: noindex", true),
    ] {
        let reply = format!(
            "200 OK\r\nContent-Type: text/html\r\nX-Robots-Tag: {directives}\r\nContent-Length: 0\r\n\r\n"
        );
        let audit = crawl(&[&reply]).await.unwrap();
        let page = audit.site.responses[&audit.root].page.as_ref().unwrap();
        assert_eq!(page.noindex, expected, "{directives}");
    }
}
