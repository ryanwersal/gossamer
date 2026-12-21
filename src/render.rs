//! Optional last-resort rendering for sparse JavaScript shells.

use crate::Page;
use anyhow::{Context, Result, ensure};
use futures::{StreamExt, stream::FuturesUnordered};
use regex::Regex;
use std::{collections::BTreeMap, process::Stdio, sync::LazyLock, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
    time::timeout,
};
use url::Url;

const LIMIT: usize = 8 * 1024 * 1024;

/// Cheap prefilter. The caller decides whether rendering improved the page.
pub fn candidate(page: &Page, html: &str) -> bool {
    static SCRIPT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i-u)<script[\s>]").expect("valid script pattern"));
    page.words < 50 && (page.h1.trim().is_empty() || page.words < 10) && SCRIPT.is_match(html)
}

// Frames contain a JSON header and an unencoded body, each prefixed by a u32.
async fn send(pipe: &mut ChildStdin, header: impl serde::Serialize, body: &[u8]) -> Result<()> {
    let json = serde_json::to_vec(&header)?;
    pipe.write_u32(json.len().try_into()?).await?;
    pipe.write_all(&json).await?;
    pipe.write_u32(body.len().try_into()?).await?;
    pipe.write_all(body).await?;
    Ok(())
}

/// Render with a policy-enforcing GET callback returning decoded response bytes.
/// Disable redirects and enforce origin-scoped auth, path policy, pacing and
/// streamed byte limits in the callback. The broker accepts only 2xx responses.
/// The callback may reuse the initial document. Errors abort individual requests.
pub async fn render<F, Fut>(url: &Url, timeout_secs: u64, fetch: F) -> Result<String>
where
    F: Fn(Url) -> Fut,
    Fut: Future<Output = Result<(u16, BTreeMap<String, String>, Vec<u8>)>>,
{
    render_when(url, timeout_secs, None, fetch)
        .await?
        .context("browser returned no DOM")
}

/// Like [render], optionally requiring a CSS selector to match the document.
/// Returns `Ok(None)` if readiness times out after a successful navigation commit,
/// including time spent loading blocking resources.
/// Invalid CSS, failed navigation and browser failures are errors.
pub async fn render_when<F, Fut>(
    url: &Url,
    timeout_secs: u64,
    ready: Option<&str>,
    fetch: F,
) -> Result<Option<String>>
where
    F: Fn(Url) -> Fut,
    Fut: Future<Output = Result<(u16, BTreeMap<String, String>, Vec<u8>)>>,
{
    let safe = |u: &Url| {
        matches!(u.scheme(), "http" | "https")
            && u.username().is_empty()
            && u.password().is_none()
            && u.origin() == url.origin()
    };
    ensure!(
        safe(url),
        "render requires an HTTP(S) URL without embedded credentials"
    );
    ensure!(timeout_secs > 0, "render timed out");
    let budget = Duration::from_secs(timeout_secs.min(60));
    timeout(budget, async {
        let scratch = tempfile::tempdir()?;
        let mut command = Command::new("node");
        command.env_clear();
        for key in [
            "PATH",
            "HOME",
            "NODE_PATH",
            "PLAYWRIGHT_BROWSERS_PATH",
            "SystemRoot",
            "USERPROFILE",
            "LOCALAPPDATA",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .args(["-e", include_str!("render.cjs")])
            .current_dir(std::path::MAIN_SEPARATOR_STR)
            .env("TMPDIR", scratch.path())
            .env("TEMP", scratch.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("cannot start Node.js (see docs/render.md)")?;
        let mut pipe = child.stdin.take().context("renderer stdin unavailable")?;
        let mut lines =
            BufReader::new(child.stdout.take().context("renderer stdout unavailable")?).lines();
        send(&mut pipe, (url, budget.as_millis(), ready), &[]).await?;
        let slots = tokio::sync::Semaphore::new(6);
        let mut pending = FuturesUnordered::new();
        let mut remaining = 4 * LIMIT;
        let mut dom = None;
        loop {
            tokio::select! {
                line = lines.next_line() => {
                    let Some(line) = line? else { break };
                    let (id, value): (u32, String) = serde_json::from_str(&line)?;
                    if id == 0 {
                        ensure!(value.len() <= LIMIT, "rendered DOM too large");
                        dom = Some(value);
                        break;
                    }
                    ensure!(id <= 100, "render request limit exceeded");
                    let mut target = Url::parse(&value)?;
                    ensure!(safe(&target), "out-of-scope render request");
                    target.set_fragment(None);
                    if remaining == 0 {
                        send(&mut pipe, (id, 0, ()), &[]).await?;
                        continue;
                    }
                    let request = fetch(target);
                    let slot = slots.acquire();
                    pending.push(async move {
                        let _permit = slot.await.expect("render semaphore is never closed");
                        (id, request.await)
                    });
                }
                Some((id, result)) = pending.next(), if !pending.is_empty() => {
                    let (mut status, mut headers, mut body) = result.unwrap_or_default();
                    if !(200..300).contains(&status) || body.len() > LIMIT.min(remaining) {
                        status = 0;
                        body.clear();
                        headers.clear();
                    }
                    remaining -= body.len();
                    headers.retain(|key, _| matches!(key.to_ascii_lowercase().as_str(),
                        "content-type" | "content-security-policy" | "x-content-type-options"));
                    send(&mut pipe, (id, status, headers), &body).await?;
                }
            }
        }
        drop(pending);
        drop(pipe);
        let status = child.wait().await?;
        if status.code() == Some(4) && ready.is_some() {
            return Ok(None);
        }
        ensure!(
            status.code() != Some(5),
            "invalid render readiness CSS selector"
        );
        ensure!(
            status.code() != Some(6),
            "browser navigated away from the requested URL"
        );
        ensure!(status.code() != Some(3), "render timed out");
        ensure!(
            status.code() != Some(2),
            "cannot load Playwright or launch sandboxed Chromium (see docs/render.md)"
        );
        ensure!(status.success(), "browser rendering failed");
        dom.map(Some).context("browser returned no DOM")
    })
    .await
    .context("render timed out")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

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
            let error = render_when(&Url::parse(raw).unwrap(), 5, Some("body"), |_| async {
                unreachable!()
            })
            .await
            .unwrap_err();
            assert!(error.to_string().contains("HTTP(S)"));
            assert!(!error.to_string().contains("secret"));
        }
    }

    #[tokio::test]
    #[ignore = "requires Node.js, Playwright and Chromium"]
    async fn local_browser_navigation() -> Result<()> {
        let url = Url::parse("https://example.test/a/?page=1#start")?;
        for (original, allowed) in [
            ("<script>location.replace('/b/?page=1')</script>", false),
            ("<script>location.replace('/no-marker/')</script>", false),
            (
                "<script>history.replaceState(null, '', '?page=2')</script><h1>Changed</h1>",
                false,
            ),
            (
                "<script>location.hash = 'end'</script><h1>Original page</h1>",
                true,
            ),
        ] {
            let result = render_when(&url, 3, Some("h1"), |target| async move {
                let html = match target.path() {
                    "/a/" => original,
                    "/b/" => "<h1>Other page</h1>",
                    "/no-marker/" => "<p>Other page</p>",
                    path => panic!("unexpected request to {path}"),
                };
                Ok((
                    200,
                    BTreeMap::from([("content-type".into(), "text/html".into())]),
                    html.as_bytes().to_vec(),
                ))
            })
            .await;
            if allowed {
                assert!(result?.unwrap().contains("<h1>Original page</h1>"));
            } else {
                assert!(result.unwrap_err().to_string().contains("navigated away"));
            }
        }
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires Node.js, Playwright and Chromium"]
    async fn local_browser_readiness() -> Result<()> {
        let url = Url::parse("https://example.test/")?;
        let fetch = |target: Url| async move {
            assert_eq!(target.as_str(), "https://example.test/");
            let html = r#"<body><script>
                document.querySelector = () => document.body;
                fetch("https://other.test/blocked");
                setTimeout(() => {
                    const marker = document.createElement("span");
                    marker.hidden = true;
                    marker.dataset.state = "ready";
                    document.body.append(marker);
                }, 850);
            </script></body>"#;
            Ok((
                200,
                BTreeMap::from([("content-type".into(), "text/html".into())]),
                html.as_bytes().to_vec(),
            ))
        };
        let marker = r#"span[data-state="ready"]"#;
        let dom = render_when(&url, 10, Some(marker), fetch).await?.unwrap();
        assert!(dom.contains(r#"data-state="ready""#));
        assert!(
            render_when(&url, 3, Some("#missing"), fetch)
                .await?
                .is_none()
        );
        let blocked = render_when(&url, 3, Some(marker), |target| async move {
            if target.path() == "/slow.js" {
                return std::future::pending().await;
            }
            Ok((
                200,
                BTreeMap::from([("content-type".into(), "text/html".into())]),
                br#"<script src="/slow.js"></script>"#.to_vec(),
            ))
        })
        .await?;
        assert!(blocked.is_none());
        let error = render_when(&url, 5, Some("["), |_| async { unreachable!() })
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("invalid render readiness CSS selector")
        );
        assert!(
            render_when(&url, 5, Some(marker), |_| async { anyhow::bail!("denied") })
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires Node.js, Playwright and Chromium"]
    async fn local_browser() {
        use tokio::net::TcpListener;
        let forbidden = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let other = forbidden.local_addr().unwrap();
        let url = Url::parse("http://127.0.0.1:8080/#fragment").unwrap();
        let seen = Mutex::new(Vec::new());
        let seen_ref = &seen;
        let root = &url;
        let dom = render(&url, 15, |target| async move {
            assert_eq!(target.origin(), root.origin());
            assert!(target.fragment().is_none());
            seen_ref.lock().unwrap().push(target.path().to_owned());
            let (mime, body) = match target.path() {
                "/" => (
                    "text/html",
                    format!(
                        r#"<body><img src="/image"><script>
fetch('http://{other}/direct');
fetch('/redirect');
fetch('/pending');
fetch('/denied');
new WebSocket('ws://{other}/socket');
</script><script src="/app.js"></script></body>"#
                    ),
                ),
                "/app.js" => (
                    "text/javascript",
                    format!(
                        "{}setTimeout(() => document.body.append('hydrated'), 50)",
                        " ".repeat(128 * 1024)
                    ),
                ),
                "/pending" => std::future::pending().await,
                "/denied" => anyhow::bail!("policy denied"),
                "/redirect" => {
                    return Ok((
                        302,
                        BTreeMap::from([("location".into(), format!("http://{other}/redirected"))]),
                        vec![],
                    ));
                }
                path => panic!("unexpected request to {path}"),
            };
            Ok((
                200,
                BTreeMap::from([("content-type".into(), mime.into())]),
                body.into_bytes(),
            ))
        })
        .await
        .unwrap();
        assert!(dom.contains("hydrated"));
        let mut paths = seen.into_inner().unwrap();
        paths.sort();
        assert_eq!(paths, ["/", "/app.js", "/denied", "/pending", "/redirect"]);
        assert!(
            timeout(Duration::from_millis(100), forbidden.accept())
                .await
                .is_err()
        );
        assert!(
            render(&url, 1, |_| std::future::pending())
                .await
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }
}
