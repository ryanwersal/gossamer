import unittest

from perf import PAGES, compare, validate


class PerformanceGate(unittest.TestCase):
    def test_requires_consistent_and_material_slowdown(self):
        base = [100] * 10
        self.assertTrue(compare(base, [120] * 9 + [90])["regression"])
        self.assertFalse(compare(base, [120] * 8 + [90] * 2)["regression"])
        self.assertFalse(compare(base, [115] * 10)["regression"])
        self.assertFalse(compare(base, [100] * 9 + [500])["regression"])
        with self.assertRaises(ValueError):
            compare(base, [125])

    def test_ratios_pair_samples_before_taking_the_median(self):
        base = [100] * 4 + [200] * 6
        head = [125] * 4 + [205, 205] + [250] * 4
        self.assertEqual(compare(base, head)["median_ratio"], 1.25)

    def test_rejects_skipped_work_and_false_fragment_errors(self):
        findings = [
            {
                "url": f"site/{i}.html",
                "rule": "local.missing-fragment",
                "evidence": f"{(i + 1) % PAGES}.html#missing",
            }
            for i in range(PAGES)
        ]
        validate(findings, local=True)
        with self.assertRaises(RuntimeError):
            validate(findings[:-1], local=True)
        findings[0]["evidence"] = "1.html#section"
        with self.assertRaises(RuntimeError):
            validate(findings, local=True)
