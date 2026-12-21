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
            let (status, body) = match path {
                "/robots.txt" => (200, "User-agent: *\nAllow: /"),
                "/sitemap.xml" => (200, sitemap.as_str()),
                "/failed.xml" => (503, ""),
                _ => {
                    let (_, body) = routes
                        .iter()
                        .find(|(p, _)| *p == path)
                        .unwrap_or_else(|| panic!("unexpected request {path}"));
                    (200, *body)
                }
            };
            if matches!(path, "/a" | "/b") {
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
                respond(socket, status, body).await;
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
