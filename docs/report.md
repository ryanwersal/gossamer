# Reports and baselines

`gossamer::report::format(findings, rules, format)` returns a string in memory.
Pass the rule registry and findings with any severity overrides already applied.
Unknown format names return an error. The four names are lowercase.

- `text` groups by severity and rule ID, with a count and every URL and evidence
  pair in input order within the group. Control characters are escaped to keep
  each finding on one line.
- `json` returns an array of findings in input order. Use this for baselines.
- `csv` writes a header of `url,rule,evidence,severity` and one record per finding.
  Records end in CRLF. Fields containing commas, quotes or line breaks are
  quoted and embedded quotes are doubled. Import untrusted fields as plain text
  in spreadsheet software.
- `sarif` produces one SARIF 2.1.0 run. Each result uses the finding URL as its
  artifact URI and the evidence as its message. Empty evidence falls back to
  the rule description or ID. CI viewers that require repository paths may
  show web URLs without inline source annotations.

Text and SARIF use the registry default for an empty severity, then `warn` for
unknown rules. SARIF maps `error`, `warn` and `info` to `error`, `warning` and
`note`. JSON and CSV preserve the original fields.

## Comparing runs

The CLI expects each saved finding to have severity `info`, `warn` or `error`.
It applies the configured `fail_on` threshold to the new findings in `diff`
using the levels saved in the second report. To evaluate a different rule
policy, run `lint` on the snapshot without `--baseline`.

```rust
use gossamer::{Finding, report};

fn main() -> anyhow::Result<()> {
    let before: Vec<Finding> = serde_json::from_str("[]")?;
    let after = [Finding::new("https://example.org/", "page.title", "Missing title")];
    let regressions = report::diff(&before, &after);
    let output = report::format(&regressions, &[], "json")?;
    assert!(output.contains("page.title"));
    Ok(())
}
```

`diff` returns the first occurrence of each new issue in the order it appears
in the second run. It compares the exact URL, rule ID and evidence. Two broken
targets on the same page can therefore be tracked separately. A change in
evidence wording or URL spelling counts as new. Reordering, duplicate counts,
severity changes and resolved issues do not count as regressions.
