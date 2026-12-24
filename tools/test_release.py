import hashlib
import json
import os
import tempfile
import unittest
from contextlib import chdir
from pathlib import Path
from unittest.mock import call, patch

import release

UNASSIGNED = {
    "databaseId": 42, "name": "package (macos-15-intel, darwin_amd64)", "conclusion": "cancelled", "steps": [],
}
NO_RUNNER = json.dumps([{
    "annotation_level": "failure",
    "message": "The job was not acquired by Runner of type hosted even after multiple attempts",
}])


def failed(attempt, *jobs):
    return json.dumps({"attempt": attempt, "conclusion": "failure", "jobs": jobs})


class Workflow(unittest.TestCase):
    @patch("release.time.sleep")
    @patch("release.output")
    @patch("release.run")
    def test_retries_only_unassigned_job_and_waits_for_success(self, run, output, sleep):
        output.side_effect = [
            failed(1, {"conclusion": "success"}, UNASSIGNED), NO_RUNNER, "1", "2",
            failed(2, {"conclusion": "success"}, dict(UNASSIGNED, databaseId=43)), NO_RUNNER, "3",
            json.dumps({"attempt": 3, "conclusion": "success"}),
        ]
        with patch("builtins.print"):
            release.watch("123")
        retries = [c for c in run.call_args_list if c.args[2] == "rerun"]
        self.assertEqual(retries, [
            call("gh", "run", "rerun", "-R", release.REPO, "--job", job) for job in ("42", "43")
        ])

    @patch("release.time.sleep")
    @patch("release.output")
    @patch("release.run")
    def test_stale_attempt_cannot_trigger_duplicate_retries(self, run, output, sleep):
        output.side_effect = [failed(1, UNASSIGNED), NO_RUNNER] + ["1"] * 12
        with patch("builtins.print"), self.assertRaisesRegex(SystemExit, "Retry did not start"):
            release.watch("123")
        self.assertEqual(sum(c.args[2] == "rerun" for c in run.call_args_list), 1)

    @patch("release.output")
    @patch("release.run")
    def test_stops_on_failures_manual_cancellation_or_retry_limit(self, run, output):
        for result in [
            failed(1, {"conclusion": "failure"}),
            failed(1, UNASSIGNED, {"conclusion": "failure"}),
            failed(1, dict(UNASSIGNED, steps=[{"name": "Install"}])),
            failed(1, UNASSIGNED),
            json.dumps({"attempt": 1, "conclusion": "cancelled", "jobs": [UNASSIGNED]}),
            failed(3, UNASSIGNED),
        ]:
            with self.subTest(result=result), self.assertRaisesRegex(SystemExit, "actions/runs/123"):
                output.side_effect = [result, "[]"]
                release.watch("123")
        self.assertTrue(all(c.args[2] == "watch" for c in run.call_args_list))


class Release(unittest.TestCase):
    @patch("release.revisions")
    def test_patch_preserves_unpublished_tags_on_main_and_can_resume(self, revisions):
        revisions.side_effect = lambda rev: "commit" if 'tags("v0.1.5")' in rev else ""
        for current in ("0.1.5", "0.1.6"):
            self.assertEqual(release.next_version("v0.1.4", current, "patch"), "0.1.6")
        with self.assertRaises(SystemExit):
            release.next_version("v0.1.4", "0.1.7", "patch")

    @patch("release.revisions")
    def test_patch_rejects_a_tag_outside_main(self, revisions):
        revisions.side_effect = lambda rev: "other" if rev == 'tags("v0.1.5")' else ""
        with self.assertRaises(SystemExit):
            release.next_version("v0.1.4", "0.1.4", "patch")

    def test_bumps_only_requested_component_and_resets_lower_components(self):
        self.assertEqual(release.bump("2.3.9", "patch"), "2.3.10")
        self.assertEqual(release.bump("2.3.9", "minor"), "2.4.0")
        self.assertEqual(release.bump("2.3.9", "major"), "3.0.0")

    def test_version_updates_do_not_touch_dependencies_or_benchmark_base(self):
        with tempfile.TemporaryDirectory() as temp, chdir(temp):
            package = 'name = "gossamer"\nversion = "0.1.0"'
            Path("Cargo.toml").write_text(package)
            dependency = 'name = "other"\nversion = "0.1.0"'
            Path("Cargo.lock").write_text(f"{package}\n{dependency}")
            Path("docs").mkdir()
            Path("docs/links.md").write_text("gossamer/0.1.0")
            Path("README.md").write_text(
                '"github:ryanwersal/gossamer" = "0.1.0"\n'
                "github:ryanwersal/gossamer@0.1.0\nCompare with v0.1.0"
            )
            for file in release.set_version("0.1.0", "0.1.1"):
                self.assertIn("0.1.1", Path(file).read_text())
            self.assertIn(dependency, Path("Cargo.lock").read_text())
            self.assertIn("Compare with v0.1.0", Path("README.md").read_text())

    @patch.dict(os.environ, TARGET="darwin_amd64")
    @patch("release.output")
    def test_native_package_requires_matching_architecture_and_version(self, output):
        intel = "Mach-O 64-bit executable x86_64"
        output.side_effect = [intel, "gossamer 1.2.3"]
        release.verify_package("1.2.3")
        output.side_effect = ["Mach-O 64-bit executable arm64"]
        with self.assertRaisesRegex(SystemExit, "darwin_amd64"):
            release.verify_package("1.2.3")
        output.side_effect = [intel, "gossamer 1.2.2"]
        with self.assertRaisesRegex(SystemExit, "Version mismatch"):
            release.verify_package("1.2.3")

    @patch("release.run")
    @patch("release.output")
    def test_install_checks_the_published_version_before_running_rules(self, output, run):
        cli = ("mise", "exec", "github:ryanwersal/gossamer@1.2.3", "--", "gossamer")
        output.return_value = "gossamer 1.2.2"
        with self.assertRaisesRegex(SystemExit, "1.2.3"):
            release.verify_install("1.2.3")
        output.assert_called_once_with(*cli, "--version")
        run.assert_not_called()
        output.return_value = "gossamer 1.2.3"
        release.verify_install("1.2.3")
        run.assert_called_once_with(*cli, "rules", "--plugin", "aeo")

    @patch.dict(os.environ, GITHUB_REF="refs/tags/v1.2.3")
    @patch("release.run")
    def test_publication_requires_matching_tag_and_checksums_all_five_archives(self, run):
        with tempfile.TemporaryDirectory() as temp, chdir(temp):
            root = Path("target/packages")
            with self.assertRaises(SystemExit):
                release.publish("1.2.4")
            with self.assertRaises(FileNotFoundError):
                release.publish("1.2.3")
            run.assert_not_called()
            targets = ["darwin_amd64", "darwin_arm64", "linux_amd64", "linux_arm64"]
            for target in targets:
                (root / target).mkdir(parents=True)
                (root / target / "gossamer.tar.gz").write_text(target)
            with self.assertRaisesRegex(FileNotFoundError, "Gossamer.app.zip"):
                release.publish("1.2.3")
            run.assert_not_called()
            (root / "desktop").mkdir()
            (root / "desktop/Gossamer.app.zip").write_bytes(b"universal")
            release.publish("1.2.3")
            sums = (root / "SHA256SUMS").read_text().splitlines()
            names = [f"gossamer_1.2.3_{target}.tar.gz" for target in targets] + ["Gossamer.app.zip"]
            self.assertCountEqual([line.split()[1] for line in sums], names)
            self.assertIn(root / "SHA256SUMS", run.call_args.args)
            for line in sums:
                digest, name = line.split()
                self.assertEqual(hashlib.sha256((root / name).read_bytes()).hexdigest(), digest)
                self.assertIn(root / name, run.call_args.args)

    def test_cask_matches_each_architecture_and_rejects_bad_checksums(self):
        old = "0" * 64
        text = f'  version "0.1.0"\n  sha256 arm: "{old}", intel: "{old}"'
        assets = [
            {"name": f"gossamer_0.1.1_darwin_{arch}.tar.gz", "digest": "sha256:" + char * 64}
            for arch, char in [("amd64", "a"), ("arm64", "b")]
        ]
        cli_step = 'run "/usr/bin/xattr", args: ["-d", "com.apple.quarantine", "{{staged_path}}/gossamer"]'
        text += f"\n  postflight_steps do\n    {cli_step}\n  end\n"
        updated = release.cask_contents(text, "0.1.1", assets)
        self.assertEqual(updated.count(cli_step), 1)
        self.assertIn('version "0.1.1"', updated)
        self.assertIn('arm: "' + "b" * 64, updated)
        self.assertIn('intel: "' + "a" * 64, updated)
        assets[0]["digest"] = None
        with self.assertRaises(SystemExit):
            release.cask_contents(text, "0.1.1", assets)

    @patch("release.clean_main")
    @patch("release.output")
    @patch("release.push")
    def test_tap_validates_both_casks_before_syncing_them_together(self, push, output, clean_main):
        with tempfile.TemporaryDirectory() as temp, patch("release.TAP", Path(temp)):
            cli = release.TAP / "Casks/gossamer.rb"
            desktop = release.TAP / "Casks/gossamer-desktop.rb"
            cli.parent.mkdir()
            old = "0" * 64
            original = f'  version "1.2.2"\n  sha256 arm: "{old}", intel: "{old}"'
            cli.write_text(original)
            assets = [
                {"name": f"gossamer_1.2.3_darwin_{arch}.tar.gz", "digest": "sha256:" + char * 64}
                for arch, char in [("amd64", "a"), ("arm64", "b")]
            ]
            latest = {"tagName": "v1.2.3", "assets": assets}
            output.return_value = json.dumps(latest)
            with self.assertRaisesRegex(SystemExit, "Gossamer.app.zip"):
                release.update_tap("1.2.3")
            assets.append({"name": "Gossamer.app.zip", "digest": "sha256:bad"})
            output.return_value = json.dumps(latest)
            with self.assertRaisesRegex(SystemExit, "Gossamer.app.zip"):
                release.update_tap("1.2.3")
            self.assertEqual(cli.read_text(), original)
            self.assertFalse(desktop.exists())
            push.assert_not_called()

            assets[-1]["digest"] = "sha256:" + "c" * 64
            output.return_value = json.dumps(latest)
            release.update_tap("1.2.3")
            self.assertIn('version "1.2.3"', cli.read_text())
            app = desktop.read_text()
            for line in [
                'cask "gossamer-desktop" do', 'version "1.2.3"', 'sha256 "' + "c" * 64 + '"',
                'url "https://github.com/ryanwersal/gossamer/releases/download/v#{version}/Gossamer.app.zip"',
                'name "Gossamer Desktop"', 'homepage "https://github.com/ryanwersal/gossamer"',
                'depends_on cask: "ryanwersal/tools/gossamer"', 'depends_on macos: :sonoma',
                'app "Gossamer.app"', 'uninstall quit: "io.github.ryanwersal.gossamer"',
            ]:
                self.assertIn(line, app)
            self.assertEqual(app.count("postflight_steps do"), 1)
            self.assertIn('run "/usr/bin/xattr", args: ["-dr", "com.apple.quarantine", "{{appdir}}/Gossamer.app"]', app)
            self.assertNotRegex(app, "sudo|zap")
            release.update_tap("1.2.3")
            push.assert_called_once_with(
                release.TAP, "Update Gossamer to 1.2.3", "Casks/gossamer.rb", "Casks/gossamer-desktop.rb",
            )
