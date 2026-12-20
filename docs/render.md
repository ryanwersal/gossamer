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
`mise run test:browser`. The task selects a concrete Node executable so the
helper can run with its restricted environment.
The test supplies synthetic responses in memory and checks a loopback listener for unexpected traffic.

Use `render::candidate` to identify sparse pages containing script tags.
Call `render::render` only within the scan's page and concurrency budgets.
Keep the raw response on error and compare parsed content before adopting
the rendered DOM. Each call launches a fresh sandboxed Chromium, waits
500 ms after DOMContentLoaded and returns serialized HTML. Startup and
shutdown count toward the timeout, capped at 60 seconds.

Call `render::render(&url, timeout_secs, fetch)` with an async GET callback
taking an owned URL and returning a status code, response headers and
decoded body bytes. Reuse the original HTML for the initial request.
Apply the crawl's path and robots rules, rate limit, scoped authentication
and streaming byte limit in Rust. Disable redirects in the HTTP client.
A callback error or non-2xx status aborts that request.

Only HTTP(S) documents, scripts, stylesheets and fetch/XHR requests on the
exact input origin (scheme, host and port) reach the callback. The helper
receives no auth parameters. It starts with an allowlist of runtime paths
and temporary directories. Chromium uses a disabled proxy destination,
and service workers and WebSockets are blocked.

Redirects, cookies, third-party scripts, images, fonts and media are skipped.
Pages relying on those resources or slow hydration may be incomplete.
Each render allows up to 100 requests with six concurrent callback futures.
The broker forwards up to 8 MiB per response and 32 MiB total, and accepts
up to 8 MiB of output HTML. These limits do not cap Chromium's memory usage
or bytes already fetched by the callback.
