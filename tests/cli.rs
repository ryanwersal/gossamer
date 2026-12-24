use gossamer::Finding;
use std::{fs, process::Command};
use tempfile::{TempDir, tempdir};

fn run(dir: &TempDir, args: &[&str], code: i32) -> Vec<u8> {
    let output = Command::new(env!("CARGO_BIN_EXE_gossamer"))
        .current_dir(dir.path())
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{args:?}: {stderr}");
    if code == 2 {
        assert!(!stderr.trim().is_empty(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    output.stdout
}

#[test]
fn init_creates_a_starter_and_preserves_user_edits() {
    let dir = tempdir().unwrap();
    let config = dir.path().join("gossamer.toml");
    run(&dir, &["init"], 0);
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        include_str!("../gossamer.example.toml")
    );
    fs::write(&config, "[rules]\n").unwrap();
    run(&dir, &["init"], 2);
    assert_eq!(fs::read_to_string(config).unwrap(), "[rules]\n");
}

#[test]
fn malformed_config_and_reports_are_execution_errors() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("empty.json"), "[]").unwrap();
    fs::write(dir.path().join("bad.json"), "{}").unwrap();
    fs::write(dir.path().join("bad.toml"), "[rules").unwrap();
    let diff = ["diff", "empty.json", "empty.json"];
    run(&dir, &[&diff[..], &["--config", "bad.toml"]].concat(), 2);
    run(&dir, &[&diff[..], &["--baseline", "bad.json"]].concat(), 2);
    run(&dir, &["diff", "empty.json", "bad.json"], 2);
}

#[test]
fn visibility_prioritizes_existing_findings_and_preserves_the_gate() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let write = |name: &str, content: &str| fs::write(dir.path().join(name), content);
    write("before.json", "[]")?;
    write(
        "after.json",
        r#"[
        {"url":"https://example.org/a","rule":"http.error","severity":"error","evidence":"404"},
        {"url":"https://example.org/b","rule":"title.too-wide","severity":"warn","evidence":"562"}
    ]"#,
    )?;
    write(
        "metrics.json",
        r#"[{"source":"bing","period":{"start":"2026-01-01","end":"2026-01-31"},
        "rows":[{"url":"https://example.org/b","citations":2}]}]"#,
    )?;
    let diff = ["diff", "before.json", "after.json"];
    let format = ["--format", "visibility"];
    let metrics = ["--visibility", "metrics.json"];
    run(&dir, &[&diff[..], &format].concat(), 2);
    run(&dir, &[&diff[..], &metrics].concat(), 2);
    let args = [&diff[..], &format, &metrics].concat();
    let report: serde_json::Value = serde_json::from_slice(&run(&dir, &args, 1))?;
    assert_eq!(report[0]["url"], "https://example.org/b");
    assert_eq!(report[0]["observations"][0]["citations"], 2);
    assert_eq!(report[0]["findings"][0]["severity"], "warn");
    assert_eq!(report[1]["findings"][0]["severity"], "error");
    assert_eq!(
        run(
            &dir,
            &[&args[..], &["--baseline", "after.json"]].concat(),
            0
        )
        .trim_ascii(),
        b"[]"
    );
    write("metrics.json", "{}")?;
    run(&dir, &args, 2);
    Ok(())
}

#[test]
fn baseline_and_diff_gate_only_new_local_errors() {
    let dir = tempdir().unwrap();
    let page = dir.path().join("page.md");
    fs::write(&page, "[old](old.md)").unwrap();
    let check = ["check", "--offline", "page.md", "--format", "json"];
    let save = |name| run(&dir, &[&check[..], &["-o", name]].concat(), 1);
    assert!(save("before.json").is_empty());
    let baseline = [&check[..], &["--baseline", "before.json"]].concat();
    let clean: Vec<Finding> = serde_json::from_slice(&run(&dir, &baseline, 0)).unwrap();
    assert!(clean.is_empty());

    fs::write(page, "[old](old.md) [new](new.md)").unwrap();
    assert!(save("after.json").is_empty());
    let diff = ["diff", "before.json", "after.json", "--format", "json"];
    let never = [&diff[..], &["--fail-on", "never"]].concat();
    for (args, code) in [(&baseline[..], 1), (&diff, 1), (&never, 0)] {
        let issues: Vec<Finding> = serde_json::from_slice(&run(&dir, args, code)).unwrap();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].rule, "local.missing-file");
        assert_eq!(issues[0].severity, "error");
        assert_eq!(issues[0].evidence, "new.md");
    }
    run(&dir, &["diff", "after.json", "before.json"], 0);

    let html = run(
        &dir,
        &[
            "check",
            "--offline",
            "page.md",
            "--baseline",
            "before.json",
            "--format",
            "html",
        ],
        1,
    );
    let html = String::from_utf8(html).unwrap();
    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains("new.md"));
    assert!(!html.contains("old.md"));
}

#[test]
fn diff_reports_warnings_even_when_the_gate_passes() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("gossamer.toml"),
        "[rules]\n\"title.too-wide\"='error'",
    )
    .unwrap();
    fs::write(dir.path().join("before.json"), "[]").unwrap();
    let mut warning = Finding::new("https://example.org/", "title.too-wide", "wide");
    warning.severity = "warn".into();
    let expected = [warning];
    fs::write(
        dir.path().join("after.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
    let diff = ["diff", "before.json", "after.json", "--format", "json"];
    for (extra, code) in [(&[][..], 0), (&["--fail-on", "warn"], 1)] {
        let output = run(&dir, &[&diff[..], extra].concat(), code);
        assert_eq!(
            serde_json::from_slice::<Vec<Finding>>(&output).unwrap(),
            expected
        );
    }
}

#[test]
fn internal_redirects_gate_the_linking_page_on_preview_replay() -> anyhow::Result<()> {
    use gossamer::{Response, http::Download, snapshot::Snapshot};
    use url::Url;

    let dir = tempdir()?;
    let root = Url::parse("https://preview.example.org/")?;
    let production = Url::parse("https://example.org/")?;
    let db = Snapshot::create(&dir.path().join("site.db"), &root, &Default::default(), &[])?;
    for (path, status, body) in [
        (
            "/",
            200,
            r#"<a href="https://example.org/old#abc">Guide</a>
                     <area href="/old#abc" alt="Map">
                     <img src="/asset"><a href="/new#abc">Direct</a>"#,
        ),
        ("/old", 308, ""),
        ("/asset", 302, ""),
        ("/new", 200, r#"<h1 id="abc">Guide</h1>"#),
    ] {
        db.save(
            &root.join(path)?,
            &Download {
                response: Response {
                    status,
                    headers: [("content-type".into(), "text/html".into())].into(),
                    location: (status >= 300).then_some(production.join("/new")?),
                    ..Default::default()
                },
                body: body.into(),
            },
            None,
        )?;
    }
    db.finish(Some(&production), "", &[])?;
    let args = ["lint", "site.db", "--format", "json"];
    let config = dir.path().join("gossamer.toml");
    fs::write(
        &config,
        "[rules]\npreset='none'\n'redirect.internal-link'='error'",
    )?;
    let issues: Vec<Finding> = serde_json::from_slice(&run(&dir, &args, 1))?;
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].url, root.as_str());
    assert_eq!(issues[0].rule, "redirect.internal-link");
    assert_eq!(issues[0].severity, "error");
    assert_eq!(
        issues[0].evidence,
        "https://preview.example.org/old#abc (HTTP 308 -> https://preview.example.org/new#abc)"
    );
    fs::write(
        &config,
        "[rules]\npreset='none'\n'redirect.internal-link'='off'",
    )?;
    assert_eq!(run(&dir, &args, 0).trim_ascii(), b"[]");
    Ok(())
}

#[test]
fn inherited_limits_and_path_severities_drive_replay_and_inspection() {
    use gossamer::{Response, http::Download, snapshot::Snapshot};
    use url::Url;

    let dir = tempdir().unwrap();
    let root = Url::parse("https://example.org/").unwrap();
    let db =
        Snapshot::create(&dir.path().join("site.db"), &root, &Default::default(), &[]).unwrap();
    for path in ["/", "/docs/guide?q=1", "/docs/archive/"] {
        db.save(
            &root.join(path).unwrap(),
            &Download {
                response: Response {
                    status: 200,
                    elapsed_ms: 150,
                    ..Default::default()
                },
                body: String::new(),
            },
            None,
        )
        .unwrap();
    }
    db.finish(None, "", &[]).unwrap();
    fs::write(
        dir.path().join("base.toml"),
        r#"
        [rules]
        preset = "none"
        "http.slow" = { max = 100, severity = "info" }
    "#,
    )
    .unwrap();
    fs::write(
        dir.path().join("gossamer.toml"),
        r#"
        extends = "base.toml"
        [rules]
        "http.slow" = "error"
        [[overrides]]
        paths = ["/docs/**"]
        rules = { "http.slow" = "warn" }
        [[overrides]]
        paths = ["/docs/archive/**"]
        rules = { "http.slow" = "off" }
    "#,
    )
    .unwrap();
    let lint = ["lint", "site.db", "--format", "json"];
    let issues: Vec<Finding> = serde_json::from_slice(&run(&dir, &lint, 1)).unwrap();
    assert_eq!(issues.len(), 2);
    assert_eq!(issues[0].severity, "error");
    assert_eq!(issues[1].severity, "warn");
    let explain = run(&dir, &["explain", "http.slow", "--path", &issues[1].url], 0);
    let text = String::from_utf8(explain).unwrap();
    assert!(text.contains("warn") && text.contains("max = 100"));
    let listed = String::from_utf8(run(&dir, &["rules", "--path", "/docs/archive/"], 0)).unwrap();
    assert_eq!(
        listed
            .lines()
            .find(|l| l.starts_with("http.slow"))
            .unwrap()
            .split_whitespace()
            .nth(1),
        Some("off")
    );
    let sarif: serde_json::Value =
        serde_json::from_slice(&run(&dir, &["lint", "site.db", "--format", "sarif"], 1)).unwrap();
    assert_eq!(sarif["runs"][0]["results"][0]["level"], "error");
}

#[test]
fn configured_gate_is_independent_of_report_severity_and_cli_takes_precedence() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("page.md"), "[x](gone.md)").unwrap();
    fs::write(
        dir.path().join("base.toml"),
        "[rules]\n'local.missing-file'='info'",
    )
    .unwrap();
    fs::write(
        dir.path().join("gossamer.toml"),
        r#"
        extends = "base.toml"
        fail_on = "info"
        [rules."local.missing-file"]
    "#,
    )
    .unwrap();
    let check = ["check", "--offline", "page.md", "--format", "json"];
    let bytes = run(&dir, &check, 1);
    let issues: Vec<Finding> = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(issues[0].severity, "info");
    assert_eq!(
        run(&dir, &[&check[..], &["--fail-on", "warn"]].concat(), 0),
        bytes
    );
}

#[test]
fn invalid_setting_for_a_rule_is_an_error_even_during_inspection() {
    let dir = tempdir().unwrap();
    for config in [
        "fail_on = 'off'",
        "[rules]\n'http.slow' = 'fatal'",
        "[rules.'title.too-long']\nmax_pixels = 100",
        "[rules.'title.missing']\nmax = 1",
        "[rules.'content.thin']\nmin = -1",
        "[rules.'link.high-external']\ninclude_hidden = true",
        "[rules.'robots.blocked']\nagents = ['*']",
        "[[overrides]]\npaths=[]\nrules={}",
        "[[overrides]]\npaths=[' ']\nrules={}",
    ] {
        fs::write(dir.path().join("gossamer.toml"), config).unwrap();
        run(&dir, &["rules"], 2);
    }
}

#[test]
fn inspection_respects_disabled_plugins_and_custom_selector_bounds() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("gossamer.toml"),
        r#"
        [plugins]
        aeo = false
        [[custom_rules]]
        id = "site.banner"
        severity = "info"
        selector = ".banner"
        max_count = 0
        [[overrides]]
        paths = ["/docs/**"]
        rules = { "aeo.access" = "error", "site.banner" = "error" }
    "#,
    )
    .unwrap();
    let rules = run(
        &dir,
        &["rules", "--plugin", "aeo", "--path", "/docs/guide"],
        0,
    );
    assert!(
        String::from_utf8(rules)
            .unwrap()
            .lines()
            .all(|line| line.split_whitespace().nth(1) == Some("off"))
    );
    let explain = String::from_utf8(run(&dir, &["explain", "aeo.access"], 0)).unwrap();
    assert!(explain.contains("plugin = aeo") && explain.contains("allow, block, ignore"));
    run(&dir, &["rules", "--plugin", "unknown"], 2);
    let custom = run(
        &dir,
        &["explain", "site.banner", "--path", "/docs/guide"],
        0,
    );
    let custom = String::from_utf8(custom).unwrap();
    assert!(custom.contains("error") && custom.contains(".banner min_count=0 max_count=0"));
}

#[test]
fn invalid_saved_severity_is_a_report_error_even_with_the_gate_disabled() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("a.json"), "[]").unwrap();
    let bad = [Finding::new("page.md", "test", "bad")];
    fs::write(dir.path().join("b.json"), serde_json::to_vec(&bad).unwrap()).unwrap();
    run(&dir, &["diff", "a.json", "b.json", "--fail-on", "never"], 2);
}

#[test]
fn catalog_and_explain_share_guidance_and_use_the_active_policy() -> anyhow::Result<()> {
    let dir = tempdir()?;
    fs::write(
        dir.path().join("gossamer.toml"),
        r#"
[[overrides]]
paths = ["/docs/**"]
rules = { "title.too-short" = "error" }
[[custom_rules]]
id = "site.header"
selector = "header"
min_count = 1
severity = "warn"
"#,
    )?;
    let args = ["rules", "--path", "/docs/page", "--format", "json"];
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&run(&dir, &args, 0))?;
    let title = rows.iter().find(|r| r["id"] == "title.too-short").unwrap();
    assert_eq!(title["severity"], "error");
    let text = String::from_utf8(run(&dir, &["explain", "title.too-short"], 0))?;
    for field in ["why", "fix", "source", "url"] {
        assert!(text.contains(title["guidance"][field].as_str().unwrap()));
    }
    assert!(
        rows.iter()
            .any(|r| r["id"] == "site.header" && r["guidance"].is_null())
    );
    let args = [&args[..], &["--plugin", "aeo", "-o", "aeo.json"]].concat();
    assert!(run(&dir, &args, 0).is_empty());
    let aeo: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(dir.path().join("aeo.json"))?)?;
    assert!(!aeo.is_empty() && aeo.iter().all(|r| r["plugin"] == "aeo"));
    Ok(())
}

#[tokio::test]
async fn progress_precedes_completion_and_respects_the_report_policy() -> anyhow::Result<()> {
    use std::{process::Stdio, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
        process::Command,
    };

    let dir = tempdir()?;
    run(&dir, &["crawl", "--progress"], 2);
    let server = TcpListener::bind("127.0.0.1:0").await?;
    let root = format!("http://{}/", server.local_addr()?);
    fs::write(
        dir.path().join("gossamer.toml"),
        r#"
        [rules]
        preset = "none"
        "title.missing" = "info"
        "links.missing-fragment" = "warn"
        [[overrides]]
        paths = ["/"]
        rules = { "title.missing" = "error" }
    "#,
    )?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_gossamer"))
        .current_dir(dir.path())
        .args([
            "crawl",
            &root,
            "--progress",
            "--format",
            "json",
            "-o",
            "report.json",
        ])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut stream = BufReader::new(child.stdout.take().unwrap()).lines();
    let (release, gate) = tokio::sync::oneshot::channel();
    let serve = async {
        let mut gate = Some(gate);
        loop {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
            }
            let body = match request.split_whitespace().nth(1).unwrap() {
                "/robots.txt" => "",
                "/sitemap.xml" => "<urlset></urlset>",
                "/" => r##"<a href="/next#absent">Check next</a>"##,
                "/next" => {
                    gate.take().unwrap().await.unwrap();
                    "<title>Next</title>"
                }
                path => panic!("unexpected request {path}"),
            };
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n{body}").as_bytes()).await.unwrap();
        }
    };
    let observe = async {
        let mut release = Some(release);
        let mut live = vec![];
        while let Some(line) = stream.next_line().await.unwrap() {
            let event: serde_json::Value = serde_json::from_str(&line).unwrap();
            let delta: Vec<Finding> = serde_json::from_value(event["findings"].clone()).unwrap();
            if event["phase"] == "crawl" && event["completed"] == 1 {
                assert_eq!(event["pending"], 1);
                assert_eq!(delta.len(), 1);
                assert_eq!(delta[0].rule, "title.missing");
                assert_eq!(delta[0].severity, "error");
                release.take().unwrap().send(()).unwrap();
            }
            live.extend(delta);
        }
        assert!(release.is_none());
        live.sort();
        live
    };
    let live = tokio::select! {
        rows = observe => rows,
        _ = serve => unreachable!(),
        _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("progress did not unblock crawl"),
    };
    assert_eq!(child.wait().await?.code(), Some(1));
    let saved: Vec<Finding> = serde_json::from_slice(&fs::read(dir.path().join("report.json"))?)?;
    assert_eq!(live, saved);
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].rule, "links.missing-fragment");
    Ok(())
}
