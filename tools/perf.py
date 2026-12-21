"""Benchmark release CLIs on identical, disposable inputs."""

import argparse
import json
import os
import platform
import subprocess
import tempfile
import threading
import time
from collections import Counter
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from statistics import median

PAGES = 256
PAIRS = 10
LIMIT = 1.15


def page(i):
    links = "".join(
        f'<a href="{(i + j) % PAGES}.html#section">Guide {j}</a>' for j in range(1, 65)
    )
    text = (
        "<p>Configure the application and check the response before continuing.</p>"
        * 100
    )
    return (
        f'<!doctype html><html lang="en"><head><title>Documentation for guide {i}</title>'
        '<meta name="robots" content="nosnippet">'
        f'<link rel="canonical" href="{i}.html"></head><body><nav>{links}</nav>'
        f'<main><h1 id="section">Guide {i}</h1>{text}'
        f'<a href="{(i + 1) % PAGES}.html#missing">Next</a></main></body></html>'
    ).encode()


class FixtureServer(HTTPServer):
    # Python's default backlog of five cannot admit all eight concurrent requests.
    request_queue_size = 64


class Fixture(BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.requests[self.path] += 1
        body = self.server.pages.get(self.path)
        if body is None:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header(
            "Content-Type", "text/html" if self.path.endswith(".html") else "text/plain"
        )
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def setup(root, server):
    origin = f"http://127.0.0.1:{server.server_port}"
    pages = {f"/{i}.html": page(i) for i in range(PAGES)}
    (root / "site").mkdir()
    for path, body in pages.items():
        (root / "site" / path[1:]).write_bytes(body)
    urls = "".join(f"<url><loc>{origin}{path}</loc></url>" for path in pages)
    pages["/sitemap.xml"] = f"<urlset>{urls}</urlset>".encode()
    pages["/robots.txt"] = b"User-agent: *\nAllow: /\n"
    server.pages = pages
    server.requests = Counter()
    (root / "gossamer.toml").write_text(
        f'[crawl]\nurl = "{origin}/0.html"\nconcurrency = 8\n'
        'requests_per_second = 100000\nretries = 0\nrender = "off"\n'
        "[links]\nexternal = false\n"
    )


def measure(binary, args, root, server):
    server.requests.clear()
    command = [binary, *args, "--format", "json", "--fail-on", "never"]
    env = {**os.environ, "NO_PROXY": "*", "no_proxy": "*"}
    start = time.perf_counter_ns()
    result = subprocess.run(command, cwd=root, capture_output=True, timeout=60, env=env)
    ms = (time.perf_counter_ns() - start) / 1e6
    if result.returncode:
        raise RuntimeError(f"{command} failed: {result.stderr.decode()}")
    expected = Counter(server.pages.keys()) if args[0] == "crawl" else Counter()
    if server.requests != expected:
        raise RuntimeError(
            f"{command} missing {expected - server.requests}, extra {server.requests - expected}"
        )
    findings = json.loads(result.stdout)
    validate(findings, local=args[0] == "check")
    return ms


def validate(findings, local):
    rule = "local.missing-fragment" if local else "links.missing-fragment"
    broken = {
        "http.failure",
        "http.incomplete",
        "http.error",
        "crawl.limit",
        "links.broken",
        "local.missing-file",
        "sitemap.invalid",
        "sitemap.unavailable",
    }
    for f in findings:
        if f["rule"] in broken:
            raise RuntimeError(f"Fixture error: {f}")
    if not local:
        for required in ("title.too-short", "answers.snippet-blocked"):
            sources = {Path(f["url"]).name for f in findings if f["rule"] == required}
            if sources != {f"{i}.html" for i in range(PAGES)}:
                raise RuntimeError(f"Missing expected findings for {required}")
    expected = [(f"{i}.html", f"{(i + 1) % PAGES}.html#missing") for i in range(PAGES)]
    observed = [
        (Path(f["url"]).name, Path(f["evidence"].split(" (")[0]).name)
        for f in findings
        if f["rule"] == rule
    ]
    if sorted(observed) != sorted(expected):
        raise RuntimeError(
            f"Expected exactly one known broken fragment per page ({rule})"
        )


def compare(base, head):
    if len(base) != PAIRS or len(head) != PAIRS:
        raise ValueError("Incomplete benchmark run")
    ratios = [new / old for old, new in zip(base, head, strict=True)]
    ratio = median(ratios)
    slower = sum(value > 1 for value in ratios)
    return {
        "median_ratio": ratio,
        "slower_pairs": slower,
        "regression": ratio > LIMIT and slower >= 9,
    }


def benchmark(root, server, binaries):
    setup(root, server)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    workloads = {
        "crawl": ["crawl"],
        "lint": ["lint", "capture.db"],
        "links": ["check", "--offline", "site"],
    }
    results = {}
    try:
        # Lint both versions against one untimed capture, independent of run order.
        writer = binaries.get("base", binaries["head"])
        measure(writer, ["crawl", "--snapshot", "capture.db"], root, server)
        for name, args in workloads.items():
            samples = {label: [] for label in binaries}
            for binary in binaries.values():
                measure(binary, args, root, server)
            for i in range(PAIRS):
                order = reversed(binaries) if i % 2 else binaries
                for label in order:
                    samples[label].append(measure(binaries[label], args, root, server))
            medians = {key: median(values) for key, values in samples.items()}
            result = {"samples_ms": samples, "median_ms": medians}
            summary = f"{name}: {medians['head']:.1f} ms, {1000 * PAGES / medians['head']:.0f} pages/s"
            if "base" in binaries:
                result.update(compare(samples["base"], samples["head"]))
                summary += (
                    f", base {medians['base']:.1f} ms, paired "
                    f"{result['median_ratio'] - 1:+.1%}, slower in {result['slower_pairs']}/{PAIRS}"
                )
            print(summary, flush=True)
            results[name] = result
    finally:
        server.shutdown()
        thread.join()
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--baseline", type=Path, help="Release binary to compare against"
    )
    args = parser.parse_args()
    binaries = {"head": Path("target/release/gossamer").resolve(strict=True)}
    if args.baseline:
        binaries["base"] = args.baseline.resolve(strict=True)
        if binaries["head"].samefile(binaries["base"]):
            parser.error("save the baseline outside target/release before rebuilding")
    with (
        tempfile.TemporaryDirectory() as temp,
        FixtureServer(("127.0.0.1", 0), Fixture) as server,
    ):
        results = benchmark(Path(temp), server, binaries)
    report = {
        "platform": platform.platform(),
        "pages": PAGES,
        "base": os.getenv("PERF_BASE", str(args.baseline) if args.baseline else None),
        "head": os.getenv("GITHUB_SHA"),
        "results": results,
    }
    Path("target/perf.json").write_text(json.dumps(report, indent=2) + "\n")
    failures = [name for name in ("lint", "links") if results[name].get("regression")]
    if failures:
        raise SystemExit(
            f"{', '.join(failures)} exceeded the {LIMIT - 1:.0%} regression budget"
        )


if __name__ == "__main__":
    main()
