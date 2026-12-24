# Sitemap dates before article publication

`sitemap.lastmod-before-publication` is a recommended warning. It reports a
sitemap date earlier than the article's publication date by more than the
configured allowance. The evidence includes both dates and the gap in days.

The caller supplies raw HTML for a successful self-canonical page and one
unambiguous sitemap `lastmod`. Skip URLs with missing or conflicting sitemap
dates, including captures that did not record a date.

The check requires all four publication signals to agree on one calendar day.

- One JSON-LD article has both `datePublished` and `dateModified`. The check
  recognizes Article, BlogPosting, NewsArticle and TechArticle, including
  type arrays, nested objects and `@graph`. The article must point to the
  page via `url` or `mainEntityOfPage` (a URL or an object with `@id`).
  Targets must be absolute and agree with the page URL after dropping fragments.
- One visible `time[datetime]` contains nonblank text. This static check skips
  hidden and aria-hidden text and inert markup. It does not render CSS or
  execute scripts.
- One Open Graph `article:published_time` property supplies the same date.

Malformed JSON-LD, multiple articles, missing evidence or disagreement skip
the warning. Dates use Gregorian `YYYY-MM-DD` or an ISO timestamp with a
`T` separator and `Z` or an explicit offset up to ±14:00. The comparison
uses each date as written, without converting to UTC or consulting the clock.
The default one-day allowance accommodates timezone differences. Equal dates
and newer sitemap dates always pass.

To allow two days, set a nonnegative integer in the rule table.

```toml
[rules."sitemap.lastmod-before-publication"]
grace_days = 2
```

For a scheduled article, check whether the sitemap generator retained a
draft edit date. Verify publication and the last significant change before
correcting either source. A later sitemap date can reflect changes elsewhere
on the page.
