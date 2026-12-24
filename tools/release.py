"""Release Gossamer from a clean JJ workspace, then sync its Homebrew casks."""

import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import time
import tomllib
from pathlib import Path

REPO = "ryanwersal/gossamer"
DESKTOP = "Gossamer.app.zip"
TAP = Path(os.getenv("GOSSAMER_TAP", "../gossamer-tap")).resolve()
TARGETS = {
    "darwin_amd64": "x86_64",
    "darwin_arm64": "arm64",
    "linux_amd64": "x86-64",
    "linux_arm64": "aarch64",
}


def output(*args, cwd="."):
    return subprocess.check_output(args, cwd=cwd, text=True).strip()


def run(*args, cwd="."):
    if subprocess.run(args, cwd=cwd).returncode:
        sys.exit(f"Command failed in {Path(cwd).resolve()}: {shlex.join(args)}")


def revisions(revset, cwd="."):
    return output("jj", "log", "--no-graph", "-r", revset, "-T", 'commit_id ++ "\\n"', cwd=cwd)


def clean_main(path, repo):
    if not path or not Path(path, ".jj").is_dir():
        sys.exit(f"Expected a JJ workspace for {repo} at {path}")
    remotes = output("jj", "git", "remote", "list", cwd=path).splitlines()
    origins = {f"origin https://github.com/{repo}", f"origin git@github.com:{repo}"}
    if not any(line.removesuffix(".git") in origins for line in remotes):
        sys.exit(f"Expected {repo} as origin in {path}")
    run("jj", "git", "fetch", "--remote", "origin", cwd=path)
    sha = revisions("parents(@ & empty() ~ merges())", path)
    if not sha or revisions("main | main@origin", path) != sha:
        sys.exit(f"Expected a clean working copy directly on up-to-date main in {path}")
    return sha


def push(path, subject, *files):
    run("jj", "commit", "-m", subject, *files, cwd=path)
    run("jj", "bookmark", "set", "main", "-r", "@-", cwd=path)
    run("jj", "git", "push", "--remote", "origin", "--bookmark", "main", cwd=path)


def bump(version, kind):
    major, minor, patch = map(int, version.split("."))
    return {
        "major": f"{major + 1}.0.0",
        "minor": f"{major}.{minor + 1}.0",
        "patch": f"{major}.{minor}.{patch + 1}",
    }[kind]


def set_version(old, new):
    package = 'name = "gossamer"\nversion = "{}"'
    patterns = {
        "Cargo.toml": [package],
        "Cargo.lock": [package],
        "README.md": ['"github:ryanwersal/gossamer" = "{}"', "github:ryanwersal/gossamer@{}"],
        "docs/links.md": ["gossamer/{}"],
    }
    changes = {}
    for file, templates in patterns.items():
        text = Path(file).read_text()
        for template in templates:
            if text.count(template.format(old)) != 1:
                sys.exit(f"Expected a single {old} version reference for {template} in {file}")
            text = text.replace(template.format(old), template.format(new))
        changes[file] = text
    for file, text in changes.items():
        Path(file).write_text(text)
    return list(changes)


def unassigned_job(jobs):
    incomplete = [job for job in jobs if job["conclusion"] not in ("success", "skipped")]
    if len(incomplete) != 1:
        return None
    job = incomplete[0]
    if job["conclusion"] != "cancelled" or job["steps"] != []:
        return None
    annotations = json.loads(output(
        "gh", "api", f"repos/{REPO}/check-runs/{job['databaseId']}/annotations",
    ))
    for note in annotations:
        if note["annotation_level"] == "failure" and note["message"].startswith(
            "The job was not acquired by Runner of type hosted"
        ):
            return job
    return None


def watch(run_id):
    url = f"https://github.com/{REPO}/actions/runs/{run_id}"
    while True:
        run("gh", "run", "watch", run_id, "-R", REPO, "--compact", "--interval", "15")
        result = json.loads(output(
            "gh", "run", "view", run_id, "-R", REPO, "--json", "attempt,conclusion,jobs",
        ))
        if result["conclusion"] == "success":
            return
        attempt = result["attempt"]
        if result["conclusion"] != "failure" or attempt >= 3:
            sys.exit(f"Workflow did not pass: {url}")
        job = unassigned_job(result["jobs"])
        if not job:
            sys.exit(f"Workflow failed: {url}")
        print(f"No runner acquired for {job['name']}. Retrying ({attempt}/2).", flush=True)
        run("gh", "run", "rerun", "-R", REPO, "--job", str(job["databaseId"]))
        # GitHub can still report the completed attempt immediately after a rerun.
        for _ in range(12):
            time.sleep(5)
            current = output("gh", "run", "view", run_id, "-R", REPO, "--json", "attempt", "-q", ".attempt")
            if int(current) > attempt:
                break
        else:
            sys.exit(f"Retry did not start: {url}")


def wait_for(workflow, sha):
    for _ in range(30):
        run_id = output(
            "gh", "run", "list", "-R", REPO, "-w", workflow, "--commit", sha,
            "--event", "push", "-L", "1", "--json", "databaseId", "-q", ".[0].databaseId",
        )
        if run_id:
            return watch(run_id)
        time.sleep(3)
    sys.exit(f"No {workflow} run found for {sha}")


def next_version(latest, current, kind):
    base = latest.removeprefix("v")
    version = bump(base, kind)
    # A failed build can leave a reserved patch tag ahead of GitHub Releases.
    while kind == "patch" and revisions(f'tags("v{version}") & ancestors(main)'):
        base, version = version, bump(version, kind)
    if current not in (base, version) or revisions(f'tags("v{version}")'):
        sys.exit(f"Cannot release v{version} from {current}. Check the manifest and existing tags.")
    return version


def release(current, kind):
    sha = clean_main(".", REPO)
    clean_main(TAP, "ryanwersal/homebrew-tools")
    latest = output("gh", "release", "view", "-R", REPO, "--json", "tagName", "-q", ".tagName")
    version = next_version(latest, current, kind)
    tag = f"v{version}"
    if revisions("main & tags()"):
        sys.exit("There are no changes to release on main.")
    if current != version:
        files = set_version(current, version)
        run("mise", "run", "check")
        push(".", f"Release Gossamer {version}", *files)
        sha = clean_main(".", REPO)
    wait_for("linux.yml", sha)
    if clean_main(".", REPO) != sha:
        sys.exit("Main advanced while waiting for CI.")
    run("jj", "tag", "set", tag, "-r", sha)
    run("jj", "git", "push", "--remote", "origin", "--tag", tag)
    wait_for("release.yml", sha)
    update_tap(version)


def verify_package(version):
    binary = "target/release/gossamer"
    target = os.environ["TARGET"]
    if TARGETS[target] not in output("file", "-b", binary):
        sys.exit(f"Expected {target} binary")
    if output(binary, "--version") != f"gossamer {version}":
        sys.exit("Version mismatch between the binary and manifest")


def verify_install(version):
    cli = ("mise", "exec", f"github:{REPO}@{version}", "--", "gossamer")
    if output(*cli, "--version") != f"gossamer {version}":
        sys.exit(f"Expected mise to install Gossamer {version}")
    run(*cli, "rules", "--plugin", "aeo")


def publish(version):
    tag = f"v{version}"
    if os.getenv("GITHUB_REF") != f"refs/tags/{tag}":
        sys.exit(f"Expected a release build for {tag}")
    root = Path("target/packages")
    packages = {
        root / target / "gossamer.tar.gz": root / f"gossamer_{version}_{target}.tar.gz"
        for target in TARGETS
    }
    packages[root / "desktop" / DESKTOP] = root / DESKTOP
    for source in packages:
        if not source.is_file():
            raise FileNotFoundError(source)
    archives = [source.rename(destination) for source, destination in packages.items()]
    sums = root / "SHA256SUMS"
    with sums.open("w") as manifest:
        for archive in archives:
            with archive.open("rb") as file:
                digest = hashlib.file_digest(file, "sha256").hexdigest()
            manifest.write(f"{digest}  {archive.name}\n")
    notes = Path(f"docs/releases/{version}.md")
    flags = ["--notes-file", notes] if notes.exists() else ["--generate-notes"]
    run(
        "gh", "release", "create", tag, "-R", REPO, "--verify-tag",
        "--title", f"Gossamer {version}", *flags, *archives, sums,
    )


def release_checksum(assets, name):
    digest = next((asset.get("digest") for asset in assets if asset["name"] == name), None)
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", digest or ""):
        sys.exit(f"Invalid release digest for {name}")
    return digest.removeprefix("sha256:")


def cask_contents(text, version, assets):
    for arch, key in (("arm64", "arm"), ("amd64", "intel")):
        checksum = release_checksum(assets, f"gossamer_{version}_darwin_{arch}.tar.gz")
        text, count = re.subn(rf'({key}:\s+")[0-9a-f]{{64}}"', rf'\g<1>{checksum}"', text)
        if count != 1:
            sys.exit(f"Expected exactly one {key} checksum in the cask")
    text, count = re.subn(r'  version "[^"]+"', f'  version "{version}"', text)
    if count != 1:
        sys.exit("Expected exactly one cask version")
    return text


def desktop_cask(version, assets):
    checksum = release_checksum(assets, DESKTOP)
    return f'''cask "gossamer-desktop" do
  version "{version}"
  sha256 "{checksum}"

  url "https://github.com/{REPO}/releases/download/v#{{version}}/{DESKTOP}"
  name "Gossamer Desktop"
  desc "Desktop interface for the Gossamer SEO linter and link checker"
  homepage "https://github.com/{REPO}"

  depends_on cask: "ryanwersal/tools/gossamer"
  depends_on macos: :sonoma

  app "Gossamer.app"

  postflight_steps do
    run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{{{appdir}}}}/Gossamer.app"], must_succeed: false
  end

  uninstall quit: "io.github.ryanwersal.gossamer"
end
'''


def update_tap(version):
    clean_main(TAP, "ryanwersal/homebrew-tools")
    latest = json.loads(output("gh", "release", "view", "-R", REPO, "--json", "tagName,assets"))
    if latest["tagName"] != f"v{version}":
        sys.exit(f"Latest published release must be v{version}")
    cli = "Casks/gossamer.rb"
    desktop = "Casks/gossamer-desktop.rb"
    assets = latest["assets"]
    text = (TAP / cli).read_text()
    updated = cask_contents(text, version, assets)
    app = desktop_cask(version, assets)
    if text != updated or not (TAP / desktop).exists() or (TAP / desktop).read_text() != app:
        (TAP / cli).write_text(updated)
        (TAP / desktop).write_text(app)
        push(TAP, f"Update Gossamer to {version}", cli, desktop)


if __name__ == "__main__":
    version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
    commands = {
        "release": release,
        "verify": verify_package,
        "publish": publish,
        "test-install": verify_install,
        "update-tap": update_tap,
    }
    commands[sys.argv[1]](version, *sys.argv[2:])
