# Site-level AI visibility

Call `geo::analyze` with the site root, robots.txt text and optional llms.txt text. The caller fetches both files and assigns severity.

`geo.bot-blocked` reports each denied agent and URL using the robots.txt matcher. It checks the supplied root and, if available, the origin’s `/llms.txt`. An empty robots policy imposes no restrictions. A block can be intentional, so the default severity is informational. These checks describe policy for the sampled URLs only. They cannot establish actual crawler traffic, indexing or inclusion in generated answers.

## Settings

The following tables show the defaults. Set `agents` to replace the list or use an empty array to skip bot checks. The byte threshold excludes a leading UTF-8 byte order mark.

```toml
[rules."geo.bot-blocked"]
agents = [
  "GPTBot", "OAI-SearchBot", "ChatGPT-User",
  "ClaudeBot", "Claude-SearchBot", "Claude-User",
  "PerplexityBot", "Perplexity-User", "Google-Extended",
  "CCBot", "Applebot-Extended", "Amazonbot"
]

[rules."geo.llms-large"]
max = 100000
```

## Markdown checks

Missing, blank and HTML responses produce separate findings. The [llms.txt proposal](https://llmstxt.org/) requires a leading H1. An introductory blockquote and H2 resource sections are optional, so their absence produces suggestions.

The analyzer checks section names, list items, link labels and HTTP(S) destinations. Relative links resolve against the file URL or an introductory `Base URL` declaration. Duplicate resource checks compare resolved URLs including fragments. The analyzer does not fetch linked resources.
