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
the rendered DOM. Each call launches a fresh sandboxed Chromium. By default
it captures HTML 500 ms after DOMContentLoaded.

For pages that signal hydration, set a CSS selector for the completed state.

```toml
[crawl]
render = "auto"
render_ready = 'html[data-has-hydrated="true"]'
```

The selector applies to every page selected for rendering. It replaces the
500 ms delay. After DOMContentLoaded, any matching element suffices, even
when hidden. Choose a marker that remains present once the page is ready.
Startup, navigation, resource loading, waiting and shutdown share the same
timeout, capped at 60 seconds.

When the selector deadline expires, the crawler records `render.inconclusive`
and keeps the original document without saving a partial DOM. Startup failures
and invalid selectors produce `render.failed`. Both findings survive replay.
`render.changed` compares the title, description, first H1, canonical,
noindex state, body content and navigation destinations. Reordered links
and newly loaded scripts alone do not count as navigation changes.

To review individual navigation changes, enable either or both optional rules.

```toml
[rules]
"render.link-added" = "info"
"render.link-removed" = "info"
```

Each finding names the source page and one same-origin destination. An added
destination appears only in the captured DOM. A removed destination appears
only in the original HTML. Repeated links and fragment variants count once.
Queries remain distinct. Self-links, external links and resources are excluded.

The comparison uses successful captures, including saved DOMs during replay.
It skips failed or inconclusive renders and captures with neither words nor
navigation links. Configure a readiness selector for pages that hydrate slowly.
These observations describe one page at capture time. They do not establish
whether a destination is reachable elsewhere. The rules make no extra requests
and leave the combined crawl graph unchanged.

Enable `"render.no-raw-inlinks" = "info"` under `[rules]` to find destinations
reached by a rendered link where no other captured page linked to the same URL
in its original HTML. This optional check works independently of
`render.link-added`. It reports each same-origin destination once and requires
a parsed HTTP 200 page. The selected page metadata must allow indexing and
have either a self-canonical or no canonical.
Self-links do not count. Fragments are ignored and queries remain distinct.

The check skips crawls that reached `crawl.limit` and captures with
`production_origin`, where URL rewriting can merge distinct destinations.
A finding describes only the pages captured in this crawl. Excluded or
uncaptured pages may still contain incoming links.

Library callers can use `render::render_when(&url, timeout_secs, Some(selector), fetch)`.
After a successful navigation commit, a deadline reached while waiting for
blocking resources or the selector returns `Ok(None)`. Keep the raw HTML in
that case. Invalid CSS, navigation failures and browser errors return `Err`.
Passing `None` as the selector uses the default delay.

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

Render slots go to eligible pages in crawl order. Waiting for an earlier page
can delay discovery, but a faster response cannot consume that page's slot.
If the browser changes the path or query, the crawler reports `render.failed`
and retains the original HTML. A fragment-only change is allowed.

Redirects, cookies, third-party scripts, images, fonts and media are skipped.
Pages relying on those resources or slow hydration may be incomplete.
Each render allows up to 100 requests with six concurrent callback futures.
The broker forwards up to 8 MiB per response and 32 MiB total, and accepts
up to 8 MiB of output HTML. These limits do not cap Chromium's memory usage
or bytes already fetched by the callback.
