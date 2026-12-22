# HTML page analysis

`page::analyze` reads a parsed document and returns a `Page` and findings. The
caller applies severity overrides using `page::RULES`. The analyzer does not
fetch resources, run scripts, compute styles or measure rendered pixel widths.

## Thresholds

Each threshold uses a nonnegative integer in its own TOML table. Omit the
setting to keep its default. The CLI rejects invalid settings. Equality passes. Character
counts use Unicode scalar values after whitespace normalization.

| Rule | Setting | Default | Measure |
| --- | --- | ---: | --- |
| `title.too-short` | min | 30 | First title, characters |
| `title.too-long` | max | 60 | First title, characters |
| `description.too-short` | min | 70 | First meta description, characters |
| `description.too-long` | max | 155 | First meta description, characters |
| `h1.too-long` | max | 70 | Each H1, characters |
| `h2.too-long` | max | 70 | Each H2, characters |
| `content.thin` | min | 200 | Main landmark words, falling back to body words |
| `image.long-alt` | max | 100 | Alt text, characters |
| `link.long-anchor` | max | 100 | Link name, characters |
| `link.high-internal` | max | 100 | Followed links to other pages on the same host |
| `link.high-external` | max | 10 | Followed links to other hosts |

For example, these entries in the options map allow longer titles and shorter pages.

```toml
[rules."title.too-long"]
max = 65

[rules."content.thin"]
min = 150
```

A blank first title or description triggers the missing rule. The analyzer also
checks for multiple elements, placement outside the head and a title repeating
the first nonempty H1. Heading checks cover empty, repeated and skipped levels
from H1 through H6. Multiple H2s are informational.

## Extraction

The first base href controls URL resolution. The page retains fragments,
document order, repeated links, element IDs and legacy named anchors.
Navigation from anchors and image maps has kind `a`. Other kinds include
`canonical`, `hreflang`, `stylesheet`, `script`, `image` (including srcset),
`iframe`, `video`, `audio`, `media`, `form` and pagination relations.
JavaScript links produce a finding and are omitted. Counts use HTTP(S)
navigation occurrences, exclude rel=nofollow and ignore same-page fragments.

The first resolved canonical and first alternate per lowercase language tag
populate the page. Robots and Googlebot meta directives containing noindex or
none set the noindex flag. Separate metadata rules handle validation.

The thin content rule prefers the first main landmark to avoid counting site navigation. Body words are whitespace-separated tokens. Block boundaries add spaces.
The analyzer skips hidden descendants, templates, scripts, styles, noscript,
SVG and titles. Normalized body text supplies the case-sensitive FNV-1a
fingerprint. Empty text has hash zero.

## Accessibility checks

Link and button names use referenced labels, aria-label, content (including
image alternatives) and title fallback. An unnamed image-only link can trigger
both `link.empty-anchor` and `image.missing-alt`. Empty alt text gets a separate
informational check because decorative images can legitimately have empty alt.

Checks include form labels, frame titles, duplicate IDs, main landmarks,
positive tabindex, and viewport settings that disable zoom or set maximum-scale
below 2. The language check tests tag structure without consulting a language
registry. These static checks approximate accessible names and visibility.

## Anchor wording and image details

`link.generic-anchor` checks both the visible wording and the accessible name.
For example, a link that reads “here” still gets a finding when an ARIA label
names the destination. Each link gets at most one generic wording finding,
with visible wording preferred as evidence. The extracted link retains its
accessible name.

Links in a subtree marked `hidden` still participate in discovery. Their
empty, generic or long names do not trigger advice by default. To include
unnamed anchors in hidden markup when comparing raw HTML, use the following
setting. The scanner does not evaluate CSS visibility.

```toml
[rules."link.empty-anchor"]
include_hidden = true
```

Two optional informational checks can be enabled explicitly.

```toml
[rules]
"link.no-anchor-text" = "info"
"image.missing-title" = "info"
```

- `link.no-anchor-text` identifies same-host HTTP(S) anchors named by a label
  or title that lack both visible text and a usable image alternative.
  Unnamed links receive `link.empty-anchor` instead. Image map areas are excluded.
- `image.missing-title` identifies images with an absent or blank title.
  An image title is optional and does not replace alt text.

`image.long-alt` reports the normalized character count, configured maximum
and image source. Image source evidence uses `srcset` when `src` is blank or absent.

## Asset budgets

With `crawl.assets = true` (the default), `asset.heavy` warns once per
asset over 1,000,000 bytes. It reports the asset URL, media type, size,
limit and one referring URL when known. The example is the first source
in lexical order, with the query omitted. Overrides match the asset path.
The rule uses the response media type, so an extensionless GIF also counts.
It covers images, audio, video, fonts, JavaScript, CSS, PDFs and WebAssembly.
Only HTTP 200 responses from the crawl are measured. Remote link probes
do not measure asset sizes.

```toml
[rules."asset.heavy"]
max = 1000000
severity = "warn"

[[overrides]]
paths = ["/downloads/**"]
rules = { "asset.heavy" = "info" }
```

The separate informational rule `image.large` compares each successful image
response with a 100,000-byte default budget. Set `max` on that rule to change
the budget. An image can trigger both rules. The crawler uses the available
content length or counts streamed bytes without storing binary bodies.
A stream interrupted by `crawl.max_bytes`
or a read error yields `http.incomplete`. An image that already exceeded
the budget also reports a lower bound. Decoded sizes can differ from wire sizes.
