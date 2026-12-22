# Link checks

Use `links::check_crawl` for site crawls and `links::check` for standalone checks.
Each finding belongs to the source and includes the target in the evidence.
Repeated copies of the same source and target produce one finding. The checker
does not discover links.

At each hop the checker removes the fragment and looks in `Site.responses`.
A recorded failure is final. A recorded success can validate a fragment against
`Page.ids`. With no recorded response, the default is to stop silently. Enabling
`external` probes uncrawled HTTP and HTTPS URLs. During a site crawl, an
uncrawled hop on the start origin stays excluded, even after an external redirect. Remote settings never override a recorded response.

## Configuration

The following TOML shows the defaults under `[links]` and two example host
overrides. Set `external = true` to check all remote hosts. The default User-Agent
uses the installed package version.

```toml
[links]
external = false
first_party_domains = []
fragments = true
external_fragments = false
allow_private = false
user_agent = "gossamer/0.1.5"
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

## First-party domains

Use exact hostnames to check selected sites during a crawl without enabling
general external probes. This example checks the signup site and the app.

```toml
[links]
first_party_domains = ["trial.example.org", "app.example.org"]
external = false
```

The list accepts ASCII hostnames (punycode for international names), ignoring
case and a final dot. Entries cover both HTTP and HTTPS on any port. List each
subdomain explicitly. Schemes, paths, ports and wildcards are rejected.

- Links to listed hosts count as internal in page-level link rules. A first-hop
  redirect from a listed navigation link triggers `redirect.internal-link`
  on its source. The existing `permanent_only` option and source overrides apply.
- Probes use the link checker's host policies and shared request cache. They
  never carry crawl credentials. With `external = false`, probes stop before
  requesting an unlisted host, including on a redirect. Unvisited URLs on the
  crawl origin stay excluded. A failed first-party HTTP status uses
  `links.broken` unless classified as an access block.
- The crawl queue, browser, sitemap, canonical and depth checks stay on the
  original origin. A listed host receives link probes only. Snapshot replay
  still classifies links using the configured domains but makes no requests
  and cannot reproduce remote probe results. Standalone `check` keeps its
  normal online or `--offline` behavior.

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
| `links.external-4xx` | error | A remote probe during a site crawl ended in a 4xx response other than an access block |
| `links.external-5xx` | error | A remote probe during a site crawl ended in a 5xx response |
| `links.broken` | error | Transport failure, recorded or standalone HTTP failure, invalid redirect, loop or exceeded hop limit |
| `links.blocked` | warn | Access denied by policy or HTTP 401, 403, 407, 429 or 451 |
| `links.missing-fragment` | error | The destination document lacks the requested anchor |

## Updating rules and baselines

Site crawls now classify external HTTP failures by the final response after
redirects, HEAD fallback and retries. For example, a 503 followed by a 404
produces one `links.external-4xx` finding per source and original target.
Access blocks still use `links.blocked`. Accepted statuses and skipped hosts
produce no finding. This change adds no requests.

Existing `links.broken` overrides no longer cover these two cases. Set each
severity independently under `[rules]` or in the relevant path overrides.

```toml
[rules]
"links.external-4xx" = "error"
"links.external-5xx" = "warn"
```

Baseline comparisons use the source URL, rule ID and evidence. The new IDs
can make previously known failures appear new. Review those findings and
refresh the baseline from a crawl with the same probe settings. Update any
report filters that previously matched only `links.broken`.
