# Metadata checks

Call `meta::analyze` once per internal URL. Supply lowercase response header names and a parsed document for HTML. A fetch error produces only URL findings. Other resources still get HTTP, security, robots and HTTP Link checks. The caller assigns severity using `meta::RULES` and the configured overrides.

## URL thresholds

Each rule accepts a nonnegative integer `max` in its settings table. The rule fires above that value. These examples show the defaults in the map passed to the analyzer.

```toml
[rules."url.long"]
max = 115

[rules."url.deep"]
max = 5

[rules."url.parameters"]
max = 1
```

Length counts bytes in the serialized URL. Depth counts nonempty path segments before percent decoding. Parameter count includes repeated query keys. Other URL checks cover whitespace, case, non-ASCII paths, escaping, underscores, empty or repeated segments, credentials, tracking and session identifiers.

## Interpreting findings

- **HTTP and security** inspect media type, cache policy, HTTPS, HSTS, MIME sniffing, CSP, framing restrictions, referrer policy, refresh metadata, insecure form actions and mixed resources. `security.unsafe-cross-origin-links` flags HTTP(S) anchors and areas with an explicit `target="_blank"` and neither `noopener` nor `noreferrer`. Origin comparisons include scheme, host and effective port. This rule checks explicit markup even when a browser supplies implicit protection.
- **Robots** combines general and crawler-specific meta directives with `X-Robots-Tag`. Evidence identifies the scope. Only general `noindex` or `none` triggers canonical and hreflang interaction checks. Expiration dates are reported as supplied without deciding whether they have passed.
- **Canonical and hreflang** compare HTTP Link and HTML declarations together. HTML references resolve against the first applicable base URL. HTTP references resolve against the requested URL. Language checks recognize language, optional script and optional region subtags plus `x-default`. They check syntax and common region mistakes without consulting a language registry. Target reachability and reciprocal links require crawl-wide data.
- **Structured data** detects JSON-LD, microdata and RDFa. JSON-LD checks cover parsing, context, types, arrays, graphs, nested items and selected rich result fields. For example, `Product.offers|review|aggregateRating` means all three alternatives are absent or empty. These are heuristics. They do not expand remote contexts, resolve references between nodes or determine search eligibility.
- **Social** checks core Open Graph fields and card metadata, accepts supported Open Graph fallbacks, and compares the social URL with the canonical when there is one distinct valid target.
