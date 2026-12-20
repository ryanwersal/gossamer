# CSS links

Use `css::extract(&page_url, &html)` for inline CSS. It reads CSS `<style>`
elements, `style` attributes and SVG presentation attributes such as `fill`,
`stroke`, `filter`, `mask`, `clip-path` and markers. Script bodies, event
handlers, ordinary text and arbitrary data attributes are outside the scan.

Use `css::stylesheet(&sheet_url, body)` for a fetched stylesheet. Pass the
stylesheet's own URL so relative paths resolve from its directory. Neither
function fetches resources.

Both functions return one `Link` per HTTP, HTTPS or file URL occurrence with
kind `css` and empty text. Fragments are preserved. For example, given
`https://example.org/docs/page?q=1`, `url(#blur)` resolves to
`https://example.org/docs/page?q=1#blur`, and `url(../icons.svg#logo)`
resolves to `https://example.org/icons.svg#logo`.

CSS tokenization handles quoted and unquoted URLs, escapes and nested
functions, including quoted image candidates in `image-set()`. Stylesheets also support quoted and URL-based top-level
`@import` rules. Namespace identifiers, comments and ordinary CSS strings such as
`content: "url(example)"` contribute no links. Extraction does not evaluate
selectors, media conditions or the cascade.

Inert templates are skipped. CSS fragments resolved within a declarative
shadow root do not require IDs in the outer document.
