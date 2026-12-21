# Page-level AI access

The AEO plugin checks the robots.txt policy against the pages in the crawl. Only successful fetches with a parsed page on that origin participate. An empty policy implies default allow. Check `robots.unavailable` before relying on the result.

## Expectations

Set `agents` under the full rule ID in the options map. Keys match tokens case-insensitively. A child configuration replaces the corresponding parent token regardless of case. Repeating a token with different casing in one file is an error. Each entry replaces one default. The example opts into a training restriction and a separate Google product restriction while disabling one user-fetch check.

```toml
[rules."aeo.access".agents]
GPTBot = "block"
Google-Extended = "block"
ChatGPT-User = "ignore"
OAI-SearchBot = "allow"
```

| Role | Tokens | Default |
| --- | --- | --- |
| search | Googlebot, OAI-SearchBot, Claude-SearchBot, PerplexityBot | allow |
| user-fetch | ChatGPT-User, Claude-User, Perplexity-User | allow |
| training | GPTBot, ClaudeBot, CCBot, Applebot-Extended | ignore |
| google-extended | Google-Extended | ignore |
| custom | Other configured tokens | ignore |

The role groups reflect the distinctions in the [OpenAI crawler guide](https://developers.openai.com/api/docs/bots), [Claude crawler guide](https://support.claude.com/en/articles/8896518-does-anthropic-crawl-data-from-the-web-and-how-can-site-owners-block-the-crawler) and [Perplexity crawler guide](https://docs.perplexity.ai/docs/resources/perplexity-crawlers). User-triggered requests may bypass robots rules. [Google-Extended](https://developers.google.com/crawling/docs/google-extended) is a product control for certain training and grounding uses. It has no separate HTTP crawler and its setting is independent of Googlebot search access.

## Findings

- `aeo.access` reports mismatches at the page URL with token, role, expected and actual policy, selected group and matching line or default decision. Specific groups replace wildcard rules. Repeated groups merge. The longest matching path pattern wins with Allow winning ties. Matching includes the query and excludes the fragment.
- `aeo.access-config` flags invalid expectation values or a malformed agents table.
- `aeo.content-signal` reports explicit yes/no preferences for search, ai-input and ai-train in [robots.txt](https://developers.cloudflare.com/bots/additional-configurations/managed-robots-txt/) and the [Content-Signal response header](https://blog.cloudflare.com/markdown-for-agents/). Unset means no recognized declaration from that source.
- `aeo.content-signal-conflict` reports both yes and no for one use within a scope or between a robots declaration and the page header. Named groups remain separate from wildcard declarations. Preferences never change robots matching. Allowing a fetch and declining training are compatible.

These checks describe published policy. They cannot verify enforcement, provider compliance, indexing or citations.

## Benchmark

Run `mise run test:aeo`. The timer covers analysis of 10,000 distinct HTML paths against 101 rules and seven configured agents. Site construction is excluded. Parsing happens once and agents sharing a group reuse each page decision.
