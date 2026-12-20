# Search snippets and answer content

Google requires indexing and snippet eligibility for pages to appear as
supporting links in its generative search features. It requires no special
answer markup. See [Google Search Central’s AI guidance](https://developers.google.com/search/docs/fundamentals/ai-optimization-guide).
These checks inspect a response and its supplied HTML. They cannot verify
indexing, predict inclusion or establish how a crawler rendered a page.
They produce findings without assigning an AEO score.

## Snippet controls

- `answers.snippet-blocked` consolidates explicit nosnippet and max-snippet
  zero directives from robots and Googlebot meta tags and applicable
  X-Robots-Tag headers. A positive limit or -1 alone does not trigger it.
  A named crawler scope continues through comma-separated directives until
  another scope appears. Combined response headers lose original line boundaries.
- `answers.excluded-content` identifies text covered by data-nosnippet on a
  div, span or section within or enclosing main or article content. Even a
  value of false activates this boolean attribute. A restricted passage can
  coexist with other eligible text. Review whether the exclusion is intentional.

Google documents [preview controls and their limits](https://developers.google.com/search/docs/crawling-indexing/robots-meta-tag).
Separately permitted uses of content may still apply. Existing metadata
rules cover indexing, generic directive validation and JSON-LD completeness.

## Editorial diagnostics

These checks describe specific markup patterns. They impose no requirement to
add FAQs, structured data, bylines or question headings.

- `answers.article-shell` flags a single articleBody or a lone article with
  scripts but no body text or media outside headings, header and time elements.
  Compare the response with a rendered page to investigate JavaScript dependence.
  The presence of a script alone cannot establish the cause.
- `answers.empty-answer` checks empty question disclosures, FAQ microdata
  questions without an answer property and empty Answer microdata. It skips
  itemref cases that may supply content elsewhere.
- `answers.section-links` summarizes missing fragment targets when at least
  two H2 or H3 headings in primary content end with a question mark. IDs on
  the heading, its descendants or a directly enclosing section or div starting
  with the heading can provide targets. This is an optional navigation aid.
- `answers.date-order` compares publication and modification within an article
  JSON-LD object or an Open Graph date pair. It skips unparseable dates and
  unequal offsets. Review [Google’s publication date guidance](https://developers.google.com/search/docs/appearance/publication-dates).
- `answers.author-identity` checks declared Article, NewsArticle and BlogPosting
  JSON-LD authors for a name, plain string, URL, sameAs or identifier. It does
  not verify credentials or resolve references. See [article author guidance](https://developers.google.com/search/docs/appearance/structured-data/article).

The shared registry controls severity. There are no module-specific settings.
