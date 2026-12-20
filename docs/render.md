# Optional JavaScript rendering

Ordinary scans need no browser or Node.js. To enable the renderer, put Node.js
22 or newer on PATH and install Playwright with its matching Chromium into a
trusted directory outside the scanned project. For example, on macOS or Linux
with npm installed, run

```sh
prefix="$HOME/.local/share/gossamer-render"
npm install --prefix "$prefix" playwright@1.65.0
export NODE_PATH="$prefix/node_modules"
"$NODE_PATH/.bin/playwright" install chromium
```

Keep NODE_PATH absolute and exported when running the scanner. Chromium must
support sandboxed execution under your account. To test the setup locally, run
`cargo test --offline -j 3 render::tests::local_browser -- --ignored`.
The test serves synthetic pages on loopback.

Use `render::candidate` to identify sparse pages containing script tags.
Call `render::render` only within the scan's page and concurrency budgets.
Keep the raw response on error and compare parsed content before adopting
the rendered DOM. Each call launches a fresh sandboxed Chromium, waits
500 ms after DOMContentLoaded and returns serialized HTML. Startup and
shutdown count toward the timeout, capped at 60 seconds.

The helper accepts HTTP(S) URLs without embedded credentials. It fetches
only GET requests for documents, scripts, stylesheets and fetch/XHR on the
exact input origin (scheme, host and port). Optional Basic credentials go
over stdin and are attached by the helper only to those requests. Use HTTPS
for real credentials. Only render trusted target origins since page scripts
can trigger authenticated GETs there. Browser networking uses a disabled
proxy destination, and service workers and WebSockets are blocked.

Redirects, cookies, third-party scripts, images, fonts and media are skipped.
Pages relying on those resources or slow hydration may be incomplete.
The helper allows up to 100 requests, 8 MiB per decoded response, 32 MiB
total decoded data and 8 MiB of output HTML. These limits do not cap
Chromium's memory usage.
