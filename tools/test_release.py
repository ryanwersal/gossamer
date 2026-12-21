import hashlib
import os
import tempfile
import unittest
from contextlib import chdir
from pathlib import Path
from unittest.mock import patch

import release


class Release(unittest.TestCase):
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

    @patch.dict(os.environ, GITHUB_REF="refs/tags/v1.2.3")
    @patch("release.run")
    def test_publication_requires_matching_tag_and_all_four_archives(self, run):
        with tempfile.TemporaryDirectory() as temp, chdir(temp):
            root = Path("target/packages")
            with self.assertRaises(SystemExit):
                release.publish("1.2.4")
            with self.assertRaises(FileNotFoundError):
                release.publish("1.2.3")
            run.assert_not_called()
            for target in release.TARGETS:
                (root / target).mkdir(parents=True)
                (root / target / "gossamer.tar.gz").write_text(target)
            release.publish("1.2.3")
            sums = (root / "SHA256SUMS").read_text().splitlines()
            self.assertEqual(len(sums), 4)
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
        updated = release.cask_contents(text, "0.1.1", assets)
        self.assertIn('version "0.1.1"', updated)
        self.assertIn('arm: "' + "b" * 64, updated)
        self.assertIn('intel: "' + "a" * 64, updated)
        assets[0]["digest"] = None
        with self.assertRaises(SystemExit):
            release.cask_contents(text, "0.1.1", assets)
