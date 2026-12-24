# Markdown for agents

[Cloudflare Agent Readiness](https://developers.cloudflare.com/agent-readiness/features/diagnostics/)
and [Markdown for Agents](https://developers.cloudflare.com/fundamentals/reference/markdown-for-agents/)
describe serving readable Markdown to agents. These checks assess published files
and explicitly advertised exports. They do not measure search ranking.

## Advertised exports

To verify HTML declarations such as
`<link rel="alternate" type="text/markdown" href="/guide.md">`, enable
the optional pass with the AEO plugin enabled.

```toml
[crawl]
assets = false
markdown_alternates = true
```

After ordinary discovery, Gossamer requests each remaining same-origin export
with `Accept: text/markdown`. It respects the existing URL, byte, robots,
path and rate limits, maps production URLs on previews, preserves queries
and removes fragments. Redirects share the same crawl budget. Exports get
the Markdown content checks without adding their outgoing links to the queue.
No paths are guessed. Without this option, bulk asset crawling can still
fetch alternate links as ordinary resources.

The snapshot stores one representation per URL. Ordinary requests win when
a URL is also linked elsewhere. A page advertising itself is skipped.
An ordinary HTML response cannot establish a format mismatch. Missing,
blocked, incomplete and uncaptured responses supply no proof of a broken
export. Use the same configuration for `lint` to recheck captured evidence
offline. The request type is recorded in new snapshots.

## Canonical comparison

Enable this optional AEO rule to compare captured exports with their referring
HTML pages.

```toml
[rules]
"markdown.canonical-mismatch" = "info"
```

The check requires a typed Markdown alternate and a captured HTTP 200 Markdown
body at that URL. An ordinary crawl of a linked `.md` file also qualifies.
The export must declare a single canonical in its HTTP `Link` header.
The HTML page can declare its canonical in the document head or an HTTP
`Link` header, including a canonical pointing to another page. Production
origins map to the crawl origin on previews. The check skips unavailable
exports, HTML fallbacks and ambiguous declarations. It makes no requests
and does not follow redirects.

## Content checks

The AEO plugin discovers HTTP(S) links and images in Markdown, including
references, autolinks and embedded anchors. Each link has kind `markdown`.
Code examples are excluded. Fragments survive for the link checker.
The [llms.txt proposal](https://llmstxt.org/) allows nested indexes and an
optional introductory `Base URL:` paragraph. Relative destinations use that
directory when present and otherwise resolve against the document URL.

These checks use recorded responses. Configure their severity under `[rules]`.

| Rule | Interpretation |
| --- | --- |
| `markdown.alternate-broken` | A declared export returned an HTTP error, excluding authentication, access, timeout and rate-limit responses. Reported on each referring page. |
| `markdown.alternate-format` | An explicit Markdown request returned HTTP 200 with an incompatible media type or an HTML document. Plain text is accepted. A missing type alone is inconclusive. |
| `markdown.html-fallback` | An HTML document was served instead of Markdown. |
| `markdown.empty` | No readable content remains. |
| `markdown.encoding` | NUL or replacement characters suggest damaged text. |
| `markdown.boilerplate` | A title alone or a common placeholder may indicate incomplete rendering. |
| `markdown.title` | Expect one nonempty H1. |
| `markdown.heading` | Empty subheading or skipped level in ordinary Markdown. |
| `markdown.title-mismatch` | The H1 differs from both the sibling HTML title and H1 after case and whitespace normalization. |
| `markdown.llms-stale` | A recorded index target redirects. |
| `markdown.llms-broken` | A recorded index target failed or returned HTTP 4xx or 5xx. |

For `guide.md` and `guide.markdown`, sibling candidates include `guide`,
`guide.html` and `guide/`. For `guide/index.md`, try `guide/` first.
The root index delegates empty response, HTML and title checks to the geo rules.
An index can have just an H1. Its H3 introductory subsections can precede H2 lists.
Index lookups strip fragments, preserve queries and map the configured production
origin to the crawl origin. Unseen targets are left to the link checker.
