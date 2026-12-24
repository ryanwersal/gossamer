# Offline visibility report

Use an existing snapshot and a local JSON export to review pages with observed
activity first.

```sh
gossamer lint site.db --format visibility --visibility exports.json
```

The report needs no provider login or API calls. Keep the export and report
private if they contain sensitive URLs or performance data.

## Preparing the export

Supply a nonempty JSON array. Each entry identifies its source and the inclusive
reporting period in YYYY-MM-DD dates. Use one property per file and the same
URLs as the audit. The example uses synthetic data.

```json
[
  {
    "source": "gsc",
    "period": {"start": "2026-01-01", "end": "2026-01-31"},
    "scope": "overall",
    "search_type": "web",
    "rows": [
      {"keys": ["https://example.org/guide"], "clicks": 4, "impressions": 50}
    ]
  },
  {
    "source": "gsc",
    "period": {"start": "2026-01-01", "end": "2026-01-31"},
    "scope": "generativeAi",
    "search_type": "web",
    "rows": [
      {"keys": ["https://example.org/guide"], "clicks": 1, "impressions": 8}
    ]
  },
  {
    "source": "bing",
    "period": {"start": "2026-01-01", "end": "2026-01-31"},
    "rows": [
      {"url": "https://example.org/guide", "citations": 3}
    ]
  }
]
```

For Google Search Console, copy the Search Analytics response's `rows` array
from a request grouped by page alone. Set `search_type` to the request's
`web`, `image`, `video`, `news`, `discover` or `googleNews` value. Use
`overall` or `generativeAi` for the scope. Each row must have exactly one
key, the page URL. Optional `ctr` and `position` fields are ignored. Overall
traffic already includes generative traffic. Never add those rows together.

For Bing, supply one page citation count per period. These aggregate counts
cannot identify individual answers. Use `--citations` for recorded answers.

Use absolute HTTP(S) URLs without credentials and nonnegative whole counts.
Google counts written with decimal points or exponents must be below 2^53.
URL matching drops fragments and preserves query strings. Duplicate page rows
for the same source, period, scope and search type are errors, including across
exports. Distinct periods remain separate even when dates overlap.

## Reading the report

The JSON array contains one object per URL with findings. Each object contains
`url`, `observations` and `findings`. A positive click, impression or citation
count puts the page in the first group. URLs sort alphabetically within each
group. Observations sort by period and remain separate by source and scope.
There is no composite score or change to severity.

All findings remain in the report, including repeated findings and local paths.
An empty `observations` array means no matching row was supplied. Explicit zero
counts remain visible. Pages without findings are omitted.
