use gossamer::snapshot::Snapshot;
use std::{fs, process::Command};
use tempfile::{TempDir, tempdir};
use url::Url;

fn run(dir: &TempDir, args: &[&str], output: &str, code: i32) {
    let result = Command::new(env!("CARGO_BIN_EXE_gossamer"))
        .current_dir(dir.path())
        .args(args)
        .args(["--output", output])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(
        result.status.code(),
        Some(code),
        "{args:?} -> {output}: {stderr}"
    );
    if code == 2 {
        assert!(
            stderr.contains("output") || stderr.contains(output.trim_start_matches("./")),
            "expected a diagnostic about {output}, got {stderr}"
        );
    }
}

fn protect(dir: &TempDir, args: &[&str], output: &str) {
    let path = dir.path().join(output);
    let before = fs::read(&path).unwrap();
    run(dir, args, output, 2);
    assert_eq!(fs::read(path).unwrap(), before, "{args:?} -> {output}");
}

#[test]
fn protects_both_diff_inputs_and_baseline() {
    let dir = tempdir().unwrap();
    for file in ["before.json", "after.json", "baseline.json"] {
        fs::write(dir.path().join(file), "[]\n").unwrap();
    }
    let diff = ["diff", "before.json", "after.json"];
    protect(&dir, &diff, "./before.json");
    protect(&dir, &diff, "after.json");
    let args = [&diff[..], &["--baseline", "baseline.json"]].concat();
    protect(&dir, &args, "baseline.json");
    let args = [
        &diff[..],
        &["--format", "visibility", "--visibility", "baseline.json"],
    ]
    .concat();
    protect(&dir, &args, "baseline.json");
}

#[test]
fn protects_local_inputs_and_inherited_configuration() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("page.md"), "# Home").unwrap();
    fs::write(dir.path().join("base.toml"), "fail_on = 'never'").unwrap();
    fs::write(dir.path().join("gossamer.toml"), "extends = 'base.toml'").unwrap();
    let check = ["check", "--offline", "page.md"];
    for file in ["page.md", "gossamer.toml", "base.toml"] {
        protect(&dir, &check, file);
    }
    protect(&dir, &["check", "--offline", "*.md"], "page.md");
    protect(&dir, &["check", "--offline", "."], "page.md");

    let report = dir.path().join("report.json");
    fs::write(&report, "old").unwrap();
    run(
        &dir,
        &["check", "--offline", "page.md", "--format", "json"],
        "report.json",
        0,
    );
    assert_eq!(fs::read_to_string(report).unwrap().trim(), "[]");
}

#[test]
fn protects_lint_snapshot_and_citations() {
    let dir = tempdir().unwrap();
    let root = Url::parse("https://example.org/").unwrap();
    Snapshot::create(&dir.path().join("site.db"), &root, &Default::default(), &[])
        .unwrap()
        .finish(None, "", &[])
        .unwrap();
    protect(&dir, &["lint", "site.db"], "site.db");
    fs::write(dir.path().join("answers.json"), "[]").unwrap();
    protect(
        &dir,
        &["lint", "site.db", "--citations", "answers.json"],
        "answers.json",
    );
}

#[test]
fn rejects_shared_new_snapshot_and_report_destination() {
    let dir = tempdir().unwrap();
    run(
        &dir,
        &["crawl", "http://127.0.0.1:1/", "--snapshot", "new.db"],
        "./new.db",
        2,
    );
    assert!(!dir.path().join("new.db").try_exists().unwrap());
}

#[cfg(unix)]
#[test]
fn protects_inputs_through_symlinks_and_hardlinks() {
    let dir = tempdir().unwrap();
    let page = dir.path().join("page.md");
    fs::write(&page, "# Original").unwrap();
    std::os::unix::fs::symlink("page.md", dir.path().join("symlink")).unwrap();
    fs::hard_link(&page, dir.path().join("hardlink")).unwrap();
    for alias in ["symlink", "hardlink"] {
        protect(&dir, &["check", "--offline", "page.md"], alias);
        assert_eq!(fs::read(&page).unwrap(), b"# Original");
    }
}

#[cfg(unix)]
#[test]
fn local_paths_with_colons_match_path_overrides_verbatim() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("draft:one.md"), "[x](gone.md)").unwrap();
    fs::write(
        dir.path().join("gossamer.toml"),
        "[[overrides]]\npaths=['draft:one.md']\nrules={'local.missing-file'='off'}",
    )
    .unwrap();
    run(
        &dir,
        &["check", "--offline", "draft:one.md"],
        "report.json",
        0,
    );
}
