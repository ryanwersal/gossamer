# Link checks

Pass all source strings and resolved target URLs to `links::check`. Findings belong
to the source and include the target in the evidence. Repeated copies of the
same source and target produce one finding. The checker does not discover links.

At each hop the checker removes the fragment and looks in `Site.responses`.
A recorded failure is final. A recorded success can validate a fragment against
`Page.ids`. With no recorded response, the default is to stop silently. Enabling
`external` probes uncrawled HTTP and HTTPS URLs. During a site crawl, an
uncrawled hop on the start origin stays excluded, even after an external redirect. Remote settings never override a recorded response.

## Configuration

The following TOML shows the defaults under `[links]` and two example host
overrides. Set `external = true` to enable requests. The default User-Agent
uses the installed package version.

```toml
[links]
external = false
fragments = true
external_fragments = false
allow_private = false
user_agent = "gossamer/0.1.0"
method = "head"
concurrency = 32
per_host = 4
timeout_secs = 15
retries = 2
backoff_ms = 500
max_retry_after_secs = 30
max_redirects = 10
max_bytes = 2097152

[links.hosts."example.org"]
accept = [403, 429]
method = "get"
timeout_secs = 10
concurrency = 2
retries = 1

[links.hosts."skip.example.org"]
skip = true
```

Host keys match exactly across schemes and ports. Use lowercase ASCII hostnames
(punycode for international names) without a trailing dot, or bracketed IPv6
addresses. Each redirect uses its destination's settings. Skipping suppresses
remote checks for that host. An accepted status ends a remote check successfully,
even for a redirect or a rate limit. Otherwise 2xx succeeds and 301, 302, 303,
307 and 308 follow the Location header. Redirects inherit the original fragment
unless they specify their own. The hop limit also applies to recorded redirects.

Requests share a client and cache for one call. Different sources, fragments
and redirects to the same URL share probe results. Queries remain distinct.
Concurrency and timeout values must be positive. Each request has its own
timeout. HEAD falls back to GET for 400, 403, 404, 405 and 501. Use `"get"`
for hosts where HEAD is unreliable. Transport errors and 408, 425, 429, 500,
502, 503 and 504 trigger up to `retries` additional attempts. The delay starts
at `backoff_ms` and doubles up to `max_retry_after_secs`. Retry-After seconds
or an IMF-fixdate can extend the delay. A longer delay than the cap ends the
probe without retrying early. Waiting releases both concurrency slots.

## Fragments

`fragments` checks recorded pages. `external_fragments` independently enables
remote HTML checks. Targets with fragments use GET directly. A redirect can
require an additional GET if the destination was already checked with HEAD.
The checker reads at most `max_bytes` of decoded HTML into the document buffer
and checks IDs and named anchors. It skips fragment validation for partial
responses, oversized bodies, non-UTF-8 data and other media types. It does
not run JavaScript. Fragment IDs are percent-decoded and case-sensitive.
Empty fragments, `#top`, hashbang routes and text directives are ignored.

## Access and findings

Requests carry no credentials, cookies or referrer and ignore proxy settings.
Credential-bearing URLs, redirects to other protocols and HTTPS downgrades
are blocked. By default the checker rejects local names, single-label names,
non-public IP literals and DNS answers containing non-public addresses. The
HTTP connector uses the checked addresses directly. Keep `allow_private`
disabled for untrusted links. Enabling it allows requests into local networks,
including via redirects. Use network egress controls for additional isolation.

| Rule | Default | Meaning |
| --- | --- | --- |
| `links.broken` | error | Failed request, unaccepted failure status, malformed redirect, loop or exceeded hop limit |
| `links.blocked` | warn | Access denied by policy or HTTP 401, 403, 407, 429 or 451 |
| `links.missing-fragment` | error | The destination document lacks the requested anchor |

Severity is assigned by the caller through the rule registry.
