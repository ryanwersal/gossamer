# Answer citation checks

Use `--citations observations.json` with crawl or lint to compare recorded answers
with the local site snapshot. The analyzer makes no requests. It cannot verify
that a provider gave an answer, infer relevance, or measure visibility beyond
the supplied observations. It produces findings, never a score.

## JSON input

Provide an array with one object per observed answer. Group all citations from
that answer together. Use an explicit empty array for an answer without citations.

```json
[
  {
    "provider": "assistant",
    "query": "How do I install the package?",
    "date": "2026-01-15",
    "urls": ["https://example.org/start#install", "https://other.test/guide"],
    "expected_urls": ["https://example.org/start", "https://example.org/install"],
    "evidence": "Saved answer excerpt",
    "metadata": {"language": "en"}
  },
  {
    "provider": "assistant",
    "query": "Where is the reference?",
    "urls": [],
    "expected_url": "https://example.org/reference"
  }
]
```

- `provider` and `query` are required nonblank strings. Outer whitespace is trimmed.
- Supply exactly one of `url` or `urls`. Both accept a string or an array of strings.
- Optionally supply `expected_url` or `expected_urls` with the same syntax. The
  list must be nonempty and all entries must be owned. Null means omitted.
- `date` is an optional string, preferably YYYY-MM-DD. Dates are not validated.
  `evidence` and `metadata` accept any JSON. These fields do not affect checks.
- All URLs must be absolute HTTP(S) without credentials. Invalid input or
  unknown fields fail the import. An empty input array yields no findings.

## Interpretation

Owned URLs share the root scheme, host and effective port. Subdomains are
separate. Paths outside the root directory still count. URL parsing normalizes
hosts and default ports. Fragments are ignored. Queries and trailing slashes
remain significant. External citations are excluded from page checks.

| Rule | Default | Condition |
|---|---|---|
| `citation.missing` | warn | No owned URL in the answer. Reported on the first sorted expected URL or the root. |
| `citation.wrong-destination` | warn | Owned URLs exist but none match any expected page. Reported on each owned URL. |
| `citation.broken` | error | HTTP 4xx or 5xx except 401, 403 and 429. |
| `citation.redirect` | warn | HTTP 301, 302, 303, 307 or 308. |
| `citation.noindex` | warn | A successfully parsed 2xx page has the noindex flag. |
| `citation.unverified` | info | No crawl entry, restricted access, rate limiting, unparsed success or otherwise unusable response. |

Checks use the directly cited URL. Redirects and canonical tags do not substitute
for expected URLs. A redirect target is not checked unless separately cited.
A crawl error reflects the snapshot and may be transient.

## CI baselines

Each answer is checked independently, including older observations. Supply only
the desired observation window. Findings are sorted and deduplicated. Provider,
query, URL, rule and diagnostic details distinguish findings. Dates, notes,
citation order and duplicate rows do not create regressions. A different HTTP
error or redirect destination can change evidence. Reports include queries and
URLs, so keep sensitive inputs and outputs out of public artifacts.
