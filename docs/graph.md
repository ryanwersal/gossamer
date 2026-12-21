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

## Redirects and canonicals

`redirect.internal-link` reports each distinct linked redirect per source page.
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
