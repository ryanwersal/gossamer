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
}

#[test]
fn diff_reports_warnings_even_when_the_gate_passes() {
    let dir = tempdir().unwrap();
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
