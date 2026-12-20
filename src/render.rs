//! Optional last-resort rendering for sparse JavaScript shells.

use crate::Page;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use std::{process::Stdio, sync::LazyLock, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
use url::Url;

/// Cheap prefilter. The caller decides whether rendering improved the page.
pub fn candidate(page: &Page, html: &str) -> bool {
    static SCRIPT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)<script[\s>]").unwrap());
    page.words < 50 && (page.h1.trim().is_empty() || page.words < 10) && SCRIPT.is_match(html)
}

/// Render a single HTTP(S) page in a fresh sandboxed Chromium process.
/// Credentials are Basic auth for the exact input origin only.
pub async fn render(url: &Url, auth: Option<(&str, &str)>, timeout_secs: u64) -> Result<String> {
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none(),
        "render requires an HTTP(S) URL without embedded credentials"
    );
    ensure!(timeout_secs > 0, "render timed out");
    let budget = Duration::from_secs(timeout_secs.min(60));
    timeout(budget, async {
        let scratch = tempfile::tempdir()?;
        let mut child = Command::new("node")
            .args(["-e", include_str!("render.cjs")])
            // Avoid resolving Playwright from the scanned project's node_modules.
            .current_dir(std::path::MAIN_SEPARATOR_STR)
            .env("TMPDIR", scratch.path())
            .env("TEMP", scratch.path())
            .env_remove("NODE_TLS_REJECT_UNAUTHORIZED")
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_USE_ENV_PROXY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("cannot start Node.js (see docs/render.md)")?;
        let input = serde_json::to_vec(&(url, auth, budget.as_millis()))?;
        child.stdin.take().unwrap().write_all(&input).await?;
        let output = child.wait_with_output().await?;
        ensure!(output.status.code() != Some(3), "render timed out");
        ensure!(
            output.status.code() != Some(2),
            "cannot load Playwright or launch sandboxed Chromium (see docs/render.md)"
        );
        ensure!(
            output.status.success() && !output.stdout.is_empty(),
            "browser rendering failed"
        );
        String::from_utf8(output.stdout).context("invalid browser output")
    })
    .await
    .context("render timed out")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::TcpListener,
    };

    #[test]
    fn sparse_script_shells() {
        let mut page = Page::default();
        assert!(!candidate(&page, "<p>Empty</p>"));
        assert!(candidate(
            &page,
            "<div id=root></div><SCRIPT src='/app.js'></SCRIPT>"
        ));
        page.words = 300;
        assert!(!candidate(&page, "<script>analytics()</script>"));
    }

    #[tokio::test]
    async fn rejects_unsafe_urls_before_launch() {
        for raw in ["file:///tmp/test", "https://user:secret@example.test/"] {
            let error = render(&Url::parse(raw).unwrap(), None, 5)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("HTTP(S)"));
            assert!(!error.to_string().contains("secret"));
        }
    }

    #[tokio::test]
    #[ignore = "requires Node.js, Playwright and Chromium"]
    async fn local_browser() {
        let site = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let forbidden = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = Url::parse(&format!("http://{}/", site.local_addr().unwrap())).unwrap();
        let other = forbidden.local_addr().unwrap();
        let (seen, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            let mut pending = None;
            loop {
                let (stream, _) = site.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut headers).await.unwrap() == 0 {
                        break;
                    }
                }
                // Aborting a fetch can open and close an unused pool connection.
                if headers.is_empty() {
                    continue;
                }
                assert!(headers.lines().any(|line| {
                    line.split_once(": ").is_some_and(|(name, value)| {
                        name.eq_ignore_ascii_case("authorization") && value == "Basic dTpp"
                    })
                }));
                let path = headers.split_whitespace().nth(1).unwrap();
                seen.send(path.to_owned()).unwrap();
                let response = match path {
                    "/" => format!(r#"200 OK
Content-Type: text/html

<body><img src="/image"><script src="/app.js"></script>
<script>
fetch('http://{other}/direct');
fetch('/redirect');
fetch('/pending');
new WebSocket('ws://{other}/socket');
</script></body>"#),
                    "/app.js" => "200 OK\nContent-Type: text/javascript\n\nsetTimeout(() => document.body.append('hydrated'), 50)".into(),
                    "/pending" => {
                        assert!(pending.replace(reader).is_none());
                        continue;
                    }
                    "/redirect" => format!("302 Found\nLocation: http://{other}/redirected\n\n"),
                    path => panic!("unexpected request to {path}"),
                };
                let data = format!("HTTP/1.1 {}", response.replace('\n', "\r\n"));
                reader.get_mut().write_all(data.as_bytes()).await.unwrap();
                reader.get_mut().shutdown().await.unwrap();
            }
        });
        let dom = render(&url, Some(("u", "i")), 15).await.unwrap();
        assert!(dom.contains("hydrated"));
        let mut paths = Vec::new();
        while let Ok(path) = requests.try_recv() {
            paths.push(path);
        }
        paths.sort();
        assert_eq!(paths, ["/", "/app.js", "/pending", "/redirect"]);
        assert!(!server.is_finished());
        assert!(
            timeout(Duration::from_millis(100), forbidden.accept())
                .await
                .is_err()
        );
        server.abort();
        let stalled = Url::parse(&format!("http://{other}/")).unwrap();
        assert!(
            render(&stalled, None, 1)
                .await
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }
}
