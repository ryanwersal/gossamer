# Snippet width checks

`snippet::analyze` estimates how much horizontal space the page title and
meta description occupy. A short string of wide letters can exceed the
budget even when a longer string of narrow letters fits.

| Rule | Default max_pixels | Assumed font size |
| --- | ---: | ---: |
| `title.too-wide` | 561 | 20 px |
| `description.too-wide` | 985 | 14 px |

Each rule defaults to `warn`. Findings contain the estimated width and limit
in pixels. The caller applies severity through the rule registry.

## Configuration

Each full rule ID in `Options` accepts its own `max_pixels` setting. For example,
these TOML tables show the options map directly.

```toml
[rules."title.too-wide"]
max_pixels = 600

[rules."description.too-wide"]
max_pixels = 1000
```

Use a nonnegative integer. Zero flags any positive rounded width. Omit the
setting to keep its default. The CLI rejects invalid settings. A width equal to the limit
passes. Empty and whitespace-only fields pass both checks.

## Interpretation

The estimator collapses whitespace, sums approximate proportional sans-serif
character widths and rounds once to the nearest pixel. It treats common CJK
characters and many emoji as one em and ignores common combining accents.
The description budget applies to the total width across lines.

These warnings help prioritize manual review. Actual rendering depends on the
font, device, line breaks and search engine rewrites. Complex scripts, joined
emoji and kerning can give different results from the estimate.
