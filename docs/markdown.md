# Markdown for agents

[Cloudflare Agent Readiness](https://developers.cloudflare.com/agent-readiness/features/diagnostics/)
and [Markdown for Agents](https://developers.cloudflare.com/fundamentals/reference/markdown-for-agents/)
describe serving readable Markdown to agents. These checks assess the body supplied
by the crawler. They do not measure search ranking or verify content negotiation.

Use `markdown::links(url, body)` for HTTP(S) links and images, including
references, autolinks and embedded anchors. Each link has kind `markdown`.
Code examples are excluded. Fragments survive for the link checker.
The [llms.txt proposal](https://llmstxt.org/) allows nested indexes and an
optional introductory `Base URL:` paragraph. Relative destinations use that
directory when present and otherwise resolve against the document URL.

Run `markdown::analyze(url, body, site, options, production)` after crawling.
These local diagnostics use recorded responses and have no additional settings.
The caller assigns severity.

| Rule | Interpretation |
| --- | --- |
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
