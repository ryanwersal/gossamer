# Site graph checks

`graph::analyze` uses the supplied crawl snapshot. It compares URLs by scheme,
host, effective port, path and query, ignoring fragments. Only the crawl root's
origin participates. Page checks use parsed 2xx responses without fetch errors.
An unfetched target has no inferred status, indexing instructions or return
links. Two observed hops can establish a chain even if the last URL was
never fetched.

For these checks, an indexable page has no `noindex` directive and either
declares itself canonical or has no canonical. Review crawl limits and
excluded paths before acting on missing links or sitemap entries.

## Navigation

Only `a` links count as clicks. The root starts at zero and redirects cost
zero clicks. Navigation can pass through non-indexable pages. By default, only
indexable destinations receive these findings.

- `graph.orphan` identifies a page outside the root traversal with no incoming
  navigation from another internal page. Self-links through redirects do not count.
- `graph.unreachable` identifies pages with incoming links but no path from
  the root. This check needs a parsed root page, possibly after redirects.
- `graph.depth` reports the shortest path when it exceeds three clicks by
  default. Set the nonnegative integer `max` in the `graph.depth` options table
  to change the limit. For example, the following table allows four clicks.

```toml
[rules."graph.depth"]
max = 4
```

## Sitemap and duplicates

`sitemap.missing` checks indexable pages only when at least one internal
sitemap URL is available. `sitemap.redirect`, `sitemap.noindex` and
`sitemap.non-canonical` identify listed URLs that redirect, request exclusion
or declare another canonical.

`duplicate.title`, `duplicate.description` and `duplicate.h1` compare nonempty
values after lowercasing and collapsing whitespace. `duplicate.content`
compares nonzero content hashes. Each included member of a duplicate group
gets the group size and one matching URL.

## Staging sites

Set `include_nonindexable = true` separately for `graph.orphan`, `duplicate.title`,
`duplicate.description`, `duplicate.h1` or `duplicate.content` to include pages
that request `noindex` or declare a different canonical URL. Each option
defaults to false. Duplicate groups include all eligible pages for that rule.
Depth, reachability and sitemap checks retain their usual scope.

For a staging site that intentionally sets `noindex` everywhere, enable
`ignore_when_all_noindex` on `canonical.noindex`. This suppresses that rule
only when every parsed internal 2xx page in the crawl has `noindex`. Even
one page without the directive keeps the rule active. The default is false
because a partial crawl may miss pages that allow indexing.

This example enables orphan and title checks for staging pages and allows
canonical targets on an intentionally excluded site.

```toml
[rules."graph.orphan"]
include_nonindexable = true

[rules."duplicate.title"]
include_nonindexable = true

[rules."canonical.noindex"]
ignore_when_all_noindex = true
```

## Internal links to redirects

`redirect.internal-link` warns on the **source page** for each distinct
`<a href>` or `<area href>` whose first response from the crawl origin
or a [configured first-party domain](links.md#first-party-domains) is
301, 302, 303, 307 or 308. These are the [Fetch redirect statuses](https://fetch.spec.whatwg.org/#redirect-status).
The rule still fires if the final page returns 200. A direct 204, a cache
validation response (304), an external link or an unvisited target does
not trigger it. A redirect from an internal URL to another site does.

For example, a finding on `/pricing/` with evidence
`https://example.org/old#plans (HTTP 308 -> https://example.org/new#plans)`
identifies the link to edit on `/pricing/`. The arrow shows the first hop.
Check for chains, loops or broken fragments before choosing a replacement.
The original fragment carries over unless the redirect supplies its own
[under RFC 9110](https://www.rfc-editor.org/rfc/rfc9110.html#section-10.2.2).
The rule masks query values in the redirect destination. It retains the
original linked URL for matching. A missing or unsafe destination is
reported as `no usable Location`.

For ordinary content, link directly to the [canonical URL](https://developers.google.com/search/docs/crawling-indexing/consolidate-duplicate-urls).
Keep permanent redirects for old bookmarks and external links.
[Screaming Frog](https://www.screamingfrog.co.uk/seo-spider/issues/response-codes/internal-redirection-3xx/)
and [Sitebulb](https://sitebulb.com/hints/redirects/internal-redirected-urls/)
recommend updating the internal links. Review temporary routing such as
sign-in and locale selection before changing those links.

To fail CI on any internal navigation redirect, use the following policy
with the default `fail_on = "error"`. Set `permanent_only = true` to
restrict this one rule to 301 and 308. Path overrides match the source.

```toml
[rules."redirect.internal-link"]
severity = "error"
permanent_only = false
```

Same-origin checks use recorded responses. First-party probes run only
during a live crawl. The
standalone `check` command has no crawl origin. `http.redirect` describes
the responding URL separately. If upgrading from URL-only evidence,
review these findings once before refreshing a [baseline](report.md#comparing-runs).

## Links to noncanonical pages

Enable `link.noncanonical` for an informational review of internal navigation.

```toml
[rules."link.noncanonical"]
severity = "info"
```

Each referring page gets one finding per distinct href that points to an
alias. The evidence names the alias and its declared canonical. All three
pages must be same-origin HTTP 200 HTML without `noindex`. The canonical
destination must explicitly declare itself canonical. Links and canonical
targets with queries or fragments are skipped. Review navigation context
before changing a link. An alias can preserve a visitor's place in a course.

## Redirect chains and canonicals

`redirect.broken-target` reports an error on each redirect that ends at a
captured HTTP 404 or 410, even if the redirect has no incoming links.
For example, when `/old` redirects to `/intermediate`, which redirects to
`/gone` (410), both redirects receive a finding. Evidence shows the starting
and final URL paths and statuses. Queries participate in lookup but are
omitted from this evidence. Fragments do not change the HTTP response.

`redirect.invalid-target` warns on the redirect itself when its Location is
missing, blank, malformed or unsafe. A valid external redirect stops the
check. Loops, robots exclusions, failed fetches and uncaptured hops leave
the final status unknown. A 5xx response does not establish that a page
is gone. These checks use recorded responses and make no requests.


`canonical.redirect` and `canonical.noindex` identify unsuitable canonical targets.

The page declaring a canonical receives `canonical.unavailable` (error) when
the direct target returned HTTP 4xx or 5xx or its fetch failed. An explicit
robots.txt exclusion produces `canonical.blocked` (warning). A missing response
alone triggers neither rule. Both checks match the full target including its
query, ignoring fragments. Their evidence shows the target origin and path
and the HTTP status or failure category. It omits credentials, queries,
fragments and raw error messages.

`redirect.chain` and `canonical.chain` show the next two same-origin hops.
`redirect.loop` and `canonical.loop` identify each cycle member once in place
of a chain finding. A self-canonical ends a path. A self-redirect forms a loop.

## Language alternatives

`hreflang.missing-self` checks for a self-reference when alternatives exist.
`hreflang.missing-return` checks whether a parsed alternative links back.
`hreflang.conflicting-language` compares the declared language with the
target's self-references case-insensitively, ignoring `x-default` for language
comparison. `hreflang.redirect`, `hreflang.noindex` and
`hreflang.non-canonical` flag unsuitable alternative URLs.
