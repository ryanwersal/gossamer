"""Build the same native macOS application locally and on the release runner."""

import platform
import plistlib
import subprocess
import sys
import tempfile
import time
import tomllib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

TARGET = Path("target")
CLI = TARGET / "release/gossamer"
SOURCES = Path("desktop/Sources")
APP = TARGET / "Gossamer.app"
ZIP = TARGET / "Gossamer.app.zip"


def run(*args):
    subprocess.run(args, check=True)


def compile_swift(arch, output, sources, optimize=True):
    run("xcrun", "--sdk", "macosx", "swiftc", "-parse-as-library", "-swift-version", "6",
        "-target", f"{arch}-apple-macosx14.0", "-warnings-as-errors",
        "-O" if optimize else "-Onone", "-o", output, *sources)


def test():
    binary = TARGET / "desktop-tests"
    compile_swift(platform.machine(), binary, [
        SOURCES / "Driver.swift", SOURCES / "Report.swift", SOURCES / "FindingsTable.swift",
        "desktop/Tests/Tests.swift",
    ], optimize=False)

    class Fixture(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.headers.get("Authorization") != "Basic YWJjOmRlZg==":
                self.send_error(401)
            elif self.path == "/":
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.end_headers()
                self.wfile.write(b'<a href="/next">Next</a>')
            elif self.path == "/next":
                # The first finding must reach the app before the crawl can finish.
                for _ in range(200):
                    if gate.exists():
                        break
                    time.sleep(0.05)
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.end_headers()
                try:
                    self.wfile.write(b"<title>Next</title>" if gate.exists() else b"<p>Timed out</p>")
                except (BrokenPipeError, ConnectionResetError):
                    pass  # The cancellation test closes a pending request.
            else:
                self.send_error(404)

    with tempfile.TemporaryDirectory() as temp, ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as server:
        gate = Path(temp) / "observed"
        Thread(target=server.serve_forever, daemon=True).start()
        try:
            run(binary, CLI.resolve(), f"http://127.0.0.1:{server.server_port}/", gate)
        finally:
            server.shutdown()


def package():
    version = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
    contents = APP / "Contents"
    macos = contents / "MacOS"
    resources = contents / "Resources"
    binary = macos / "Gossamer"
    macos.mkdir(exist_ok=True, parents=True)
    resources.mkdir(exist_ok=True, parents=True)
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": "io.github.ryanwersal.gossamer",
        "CFBundlePackageType": "APPL",
        "CFBundleName": "Gossamer",
        "CFBundleExecutable": binary.name,
        "CFBundleIconFile": "Gossamer.icns",
        "CFBundleVersion": version,
        "CFBundleShortVersionString": version,
        "CFBundleDevelopmentRegion": "en",
        "LSMinimumSystemVersion": "14.0",
        "NSPrincipalClass": "NSApplication",
        "NSHighResolutionCapable": True,
        "CFBundleDocumentTypes": [{
            "CFBundleTypeName": "Gossamer report",
            "CFBundleTypeRole": "Viewer",
            "LSHandlerRank": "Alternate",
            "LSItemContentTypes": ["public.json"],
        }],
    }))
    with tempfile.TemporaryDirectory(dir=TARGET) as temp:
        icons = Path(temp) / "Gossamer.iconset"
        run("xcrun", "--sdk", "macosx", "swift", "desktop/Icon.swift", icons)
        run("iconutil", "-c", "icns", icons, "-o", resources / "Gossamer.icns")
        arches = ["arm64", "x86_64"]
        slices = [Path(temp) / arch for arch in arches]
        for arch, output in zip(arches, slices):
            compile_swift(arch, output, sorted(SOURCES.glob("*.swift")))
        run("lipo", "-create", *slices, "-output", binary)
        for arch in arches:
            run("lipo", binary, "-verify_arch", arch)
    run("codesign", "--force", "--sign", "-", APP)
    run("codesign", "--verify", "--strict", "--all-architectures", APP)
    run("ditto", "-c", "-k", "--keepParent", APP, ZIP)


if __name__ == "__main__":
    {"test": test, "package": package}[sys.argv[1]]()
