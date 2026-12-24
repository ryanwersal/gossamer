# Reports and baselines

`gossamer::report::format(findings, rules, format)` returns a string in memory.
Pass the rule registry and findings with any severity overrides already applied.
Unknown format names return an error. The five names are lowercase.

- `text` groups by severity and rule ID. Repeated content preferences, breadcrumb
  diagnostics and noncanonical links show each distinct piece of evidence once
  with its count and the full list of affected URLs. Other checks show each URL
  alongside its evidence. Control characters are escaped.
- `html` creates a searchable, self-contained report. See below for filters.
- `json` returns an array of findings in input order. Use this for baselines.
- `csv` writes a header of `url,rule,evidence,severity` and one record per finding.
  Records end in CRLF. Fields containing commas, quotes or line breaks are
  quoted and embedded quotes are doubled. Import untrusted fields as plain text
  in spreadsheet software.
- `sarif` produces one SARIF 2.1.0 run. Each result uses the finding URL as its
  artifact URI and the evidence as its message. Empty evidence falls back to
  the rule description or ID. CI viewers that require repository paths may
  show web URLs without inline source annotations.

Text, HTML and SARIF use the registry default for an empty severity, then `warn` for
unknown rules. SARIF maps `error`, `warn` and `info` to `error`, `warning` and
`note`. JSON and CSV preserve the original fields.

The CLI also supports [visibility reports](visibility.md) for `crawl`, `lint`,
`check` and `diff`. Supply both `--format visibility` and `--visibility FILE`.
This view needs a separate metrics file and uses `visibility::parse` and
`Visibility::report`. Keep ordinary JSON as the input to `diff` and `--baseline`.

## Watch a crawl

Run `gossamer crawl https://example.org --progress --format json -o report.json`.
The CLI flushes one JSON object per line to stdout. Treat the stream as private
audit data. The final report goes to the required output file in the requested format.

Each update includes `phase`, `seconds` since that phase started, `completed`,
`pending` and an array of newly reported `findings`. Discovery reads robots and
sitemaps. Crawl counts checked URLs and pending candidates, including in-flight
work within the crawl budget. New discoveries and scope exclusions can change
that estimate. Analysis runs sitewide checks. Links counts distinct link targets,
including destinations checked from the capture.

The stream applies policy, path overrides, `--aeo` and `--baseline`. Results
are provisional. Sitewide checks can add context, such as the referring page
for a heavy asset, and the final report deduplicates across batches. Use the
completed report for exports and CI. An interrupted stream can be incomplete.

## Exploring an HTML report

Run `gossamer lint site.db --format html -o report.html` and open the file
in a browser with JavaScript enabled. The report works offline. Each group
shares an exact rule ID, effective severity and evidence string. Errors appear
first, then warnings and informational findings. Larger groups appear first
within each severity. Counts include repeated occurrences of the same URL.

Combine severity and rule filters with **Link issues only** to focus on
`links.broken`, `links.missing-fragment` and `redirect.internal-link`.
Search is case-insensitive. A rule or evidence match keeps the whole group.
Otherwise only matching source rows contribute to the displayed count.
Use **Reset** to restore all findings.

Press Enter or Space on a group to expand it. Groups and sources each have
50 entries per page. Use Previous, Next or the page number to navigate.
The file contains every row, even when filtered. Treat it as sensitive.
Only HTTP(S) source URLs without credentials are clickable. Opening a link
visits that page in a new tab.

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
