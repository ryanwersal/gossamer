# Gossamer

[![Linux](https://github.com/ryanwersal/gossamer/actions/workflows/linux.yml/badge.svg)](https://github.com/ryanwersal/gossamer/actions/workflows/linux.yml)

A concurrent SEO linter and link checker for websites and documentation. Crawl a site, inspect the evidence behind a finding, then gate CI on regressions. Change a threshold and rerun the checks from a local SQLite snapshot without another network request.

## Install

Install [Gossamer Desktop](docs/desktop.md) on macOS 14 or later with Homebrew. The desktop cask also installs the CLI.

```sh
brew install --cask ryanwersal/tools/gossamer-desktop
```

For the CLI alone, run `brew install --cask ryanwersal/tools/gossamer`.

The macOS builds are not notarized. After Homebrew checks the release hashes, each cask removes the quarantine attribute from its own installed artifact. This skips the usual Gatekeeper first-open check for those files. If Homebrew asks for trust, review the [CLI cask](https://github.com/ryanwersal/homebrew-tools/blob/main/Casks/gossamer.rb) and [desktop cask](https://github.com/ryanwersal/homebrew-tools/blob/main/Casks/gossamer-desktop.rb) before trusting the ones you want to install.

For Linux and macOS on ARM64 or x86-64, add this pin to your project's `mise.toml`. The [mise GitHub backend](https://mise.jdx.dev/dev-tools/backends/github.html) selects the release for each host.

```toml
[tools]
"github:ryanwersal/gossamer" = "0.2.1"

[tasks.links]
run = "gossamer check --offline README.md docs"
```

Run `mise install` and `mise run links`. For CI, generate a lockfile for your runner platforms and commit `mise.lock`. This example pins all four release archives.

```sh
mise lock --platform linux-arm64,linux-x64,macos-arm64,macos-x64 github:ryanwersal/gossamer
mise install --locked
```

To try a single command, run `mise exec github:ryanwersal/gossamer@0.2.1 -- gossamer --version`.

[Releases](https://github.com/ryanwersal/gossamer/releases) include checksums. Linux binaries use system OpenSSL and are built and tested on Ubuntu 24.04.

## Development

Use `mise run check` for formatting, strict Clippy and rustdoc checks, Rust tests and tooling tests. Run `mise run audit` for the separate RustSec and dependency source checks. `mise run build` compiles the release binary. `mise run package` also checks the documentation and creates an archive in `target/`. Linux build hosts need a C compiler, pkg-config and OpenSSL development headers. SQLite is bundled.

Run `mise run coverage` for a clean LLVM report in `target/llvm-cov/html/index.html`. CI publishes the report and requires 90% line coverage. This metric includes Rust unit tests inside source files. Integration test files and the optional JavaScript helper are excluded.

One Linux job checks each push to main and each pull request. It runs the Rust unit and integration tests under coverage, then runs the doctest separately. The same job runs static checks, tooling tests, the dependency audit and the performance comparison.

### Releasing

Run `mise run release patch` from a clean JJ working copy directly on `main`. The other bump choices are `minor` and `major`. Authenticate the GitHub CLI and make sure both repositories can push to `origin`. The task uses a dedicated JJ workspace for [the tap](https://github.com/ryanwersal/homebrew-tools) at `../gossamer-tap`. Set `GOSSAMER_TAP` to use a different path. Both workspaces must be current with `main@origin`.

The task updates Cargo and the install examples, pushes the version commit and waits for Linux CI to pass. If the next version is already on main, it uses that commit. For custom release notes, commit `docs/releases/<version>.md` before running the task.

The tag starts three packaging jobs. Linux x86-64, Linux ARM64 and Intel macOS each run the native binary. The Intel Mac also runs `mise run package:apple-silicon` to cross-compile the ARM64 archive and verify its architecture and code signature. The same runner builds and tests the universal desktop app with `mise run package:desktop`. Running the [Release workflow](https://github.com/ryanwersal/gossamer/actions/workflows/release.yml) manually builds all five archives without publishing.

On a tag push, the publication job checks the tag against the manifest and publishes the four CLI archives, `Gossamer.app.zip` and `SHA256SUMS`. Its final step runs `mise run test:install` on Ubuntu x86-64 to check the published CLI. Keep the local release task running until it updates both Homebrew casks with the release checksums.

If a single job never starts and GitHub confirms it could not assign a hosted runner, the release task retries that job up to twice per workflow. Completed jobs stay intact. Failed steps and manual cancellations stop the release.

If a tagged build never published, a patch release from a newer commit on main skips the reserved patch number. The original tag stays on its original commit.

If publication succeeded but the install check or tap update failed, leave the published release intact. From the matching checkout, run `mise run update-tap` to repeat the install check locally and sync both casks. This command only syncs the latest release matching `Cargo.toml`.

## Performance

Run `mise run bench` for a release benchmark. To compare a change, save a reference binary before rebuilding.

```sh
mise run build
cp target/release/gossamer target/reference-gossamer
# Make the change, then run both versions on the same machine.
mise run bench --baseline target/reference-gossamer
```

The benchmark generates 256 HTML pages and 16,640 links in a temporary directory. It measures a loopback crawl, offline lint of one shared SQLite capture, and local link checking. No staging credentials or browser are needed. Every sample must find the expected broken fragments. The crawl and lint must also report the expected title and answer visibility findings.

Each workload gets one warm-up per binary and ten measured runs. The order alternates within pairs. Timing includes process startup and JSON output. Fixture setup and result validation happen outside the timed section.

[CI](.github/workflows/linux.yml) builds the pull request base or previous main commit on the same Linux runner. Manual runs compare with v0.1.0. Lint and local links each fail if the median paired time ratio exceeds 1.15 and the candidate is slower in at least nine pairs. Crawl timing is advisory because HTTP pacing and scheduling can dominate. Keep the raw samples in `target/perf.json` or download the `performance` artifact to investigate a change. Recheck a stable release periodically to catch cumulative drift.

## First audit

```sh
gossamer init
gossamer rules
gossamer explain title.too-long
mkdir -p .gossamer
gossamer crawl https://example.org/ --snapshot .gossamer/site.db \
  --format json -o .gossamer/before.json --fail-on never
gossamer lint .gossamer/site.db --format sarif -o .gossamer/audit.sarif
```

`init` writes [gossamer.toml](gossamer.example.toml) without overwriting existing files. Edit the URL before running a crawl without a positional URL. Use `-c path/to/site.toml` to select another file. Only load trusted configurations.

Use a new crawl to compare deployments. Use `lint` to inspect the same captured inputs after a rule change. A snapshot includes page bodies, URLs, response metadata and any rendered HTML. Treat snapshots and findings as private site data. Successful captures replace the previous snapshot at that path. Replay cannot discover new pages or repeat external network probes.

```sh
gossamer crawl --baseline .gossamer/before.json --fail-on warn
gossamer diff .gossamer/before.json .gossamer/after.json
gossamer lint .gossamer/site.db --format html -o .gossamer/report.html
```

[Reports](docs/report.md) support text, HTML, JSON, CSV and SARIF. Open an HTML report locally to filter issues and expand each group of identical findings to see all sources. Grouping happens after baseline filtering and leaves CI exit status unchanged. Baselines are JSON arrays. Exit status 0 means the configured gate passed, 1 means findings reached the threshold, and 2 means a configuration or execution failure. Set `fail_on` at the top of the TOML file to `error` (default), `warn`, `info` or `never`. The CLI flag `--fail-on` takes precedence for one run.

To review pages with measured activity first, join [offline Google Search Console and Bing data](docs/visibility.md) to the findings. This JSON view keeps periods and metrics separate and preserves the CI gate. Use ordinary `--format json` for baselines.

```sh
gossamer lint .gossamer/site.db --visibility exports.json --format visibility
```

## Control a staging crawl

```toml
[crawl]
url = "https://preview.example.org/"
production_origin = "https://example.org"
seeds = ["/landing/"]
sitemaps = ["/sitemap.xml", "/docs/sitemap.xml"]
exclude = ["/admin/**", "/logout"]
concurrency = 16
requests_per_second = 10
max_urls = 25000
max_bytes = 8388608
timeout_secs = 20
retries = 2
robots = true
assets = true

[auth.basic]
username_env = "GOSSAMER_USERNAME"
password_env = "GOSSAMER_PASSWORD"
```

- Credentials come from the named environment variables. Authenticated crawls require the exact configured origin over HTTPS or loopback. Other origins never receive these credentials.
- Omit `sitemaps` for robots.txt discovery with a /sitemap.xml fallback. Sitemap indexes and additional seeds feed the crawl queue. `include` and `exclude` match URL paths. Exclusions win. Robots and sitemap discovery requests are separate from the page budget.
- `production_origin` maps production paths to the preview for discovery and graph analysis. Raw canonical diagnostics preserve what appeared in the markup. This makes it possible to check production references on a protected preview.
- `concurrency` bounds in-flight work. `requests_per_second` paces crawl requests. Set `assets = false` to limit resource fetching. A truncated crawl can affect orphan and duplicate findings.
- With assets enabled, [`asset.heavy`](docs/page.md#asset-budgets) warns above 1 MB and shows an example referring page. The separate `image.large` advisory starts above 100 kB. Both accept `max` in bytes and a severity.

## Tune rules

Use `gossamer explain redirect.internal-link` for a rule’s impact, suggested action and primary reference. The [desktop inspector](docs/desktop.md#review-results) uses the same guidance. Thresholds and severity defaults are editorial choices. A reference may describe a standard, a crawler’s documented behavior or prior art from another tool.

`gossamer rules --format json` exports an array of rule IDs, descriptions, effective severities, plugin names and guidance. Use `--path /docs/intro/` to include path overrides. Project-specific selectors have a null guidance field.

Set any rule to `off`, `info`, `warn` or `error`. For example, promote the informational `page.large` check to an error for a 1 MB budget and keep it advisory under `/docs/`. The severity appears in reports. The separate `fail_on` setting controls when CI fails.

```toml
extends = "team.toml"
fail_on = "error"

[rules]
preset = "recommended"
"page.large" = { max = 1000000, severity = "error" }
"redirect.internal-link" = "error"
"image.empty-alt" = "off"

[rules."title.too-long"]
severity = "warn"
max = 65

[[overrides]]
paths = ["/docs/**"]
rules = { "page.large" = "info" }

[[custom_rules]]
id = "site.share-image"
selector = "meta[property='og:image'][content]"
min_count = 1
severity = "warn"
```

The [internal redirect rule](docs/graph.md#internal-links-to-redirects) warns by default. The example above makes an internal navigation link that redirects fail CI, even when the destination eventually returns 200.

`redirect.broken-target` separately flags a redirect ending at a captured same-origin 404 or 410 as an error, even on a legacy URL supplied through `crawl.seeds`. A missing or unusable Location produces `redirect.invalid-target`. The [publication date check](docs/freshness.md) warns when a sitemap modification date predates a corroborated article publication by more than one day.

Omit `extends` for a standalone file. Inherited paths resolve relative to the configuration file. Tables merge recursively and arrays replace earlier arrays. A rule string such as `"page.large" = "error"` changes only severity, preserving an inherited byte limit. Unknown IDs, invalid levels and options the rule cannot use fail before scanning.

The default `recommended` preset skips repeated heading text, multiple H2s, empty image alternatives, missing image titles and named links without anchor text. It also leaves [links to canonical aliases](docs/graph.md), [rendered navigation details](docs/render.md) and [Markdown canonical comparisons](docs/markdown.md#canonical-comparison) off until requested.

Choose `all` for every built-in or `none` for an allowlist. Per-rule severity overrides the preset. The last matching path override for that rule wins. Overrides match the source URL path without its query or the reported local filename. A `*` can span slashes. A disabled plugin stays off. Custom selectors accept `min_count` and `max_count`. To prohibit a selector set `max_count = 0`.

Inspect the effective policy without fetching anything. `explain` lists available fields, accepted types, preset membership and the plugin when applicable. Omit `--path` for global settings.

```sh
gossamer rules --path /docs/guide/
gossamer explain page.large --path /docs/guide/
```

After a policy change, run `lint` on a snapshot without a baseline to see all promotions. `diff` uses the saved severities. A severity change alone does not count as a new finding.

| Check families | Reference |
| --- | --- |
| HTML, titles, content, headings and accessibility | [Page rules](docs/page.md), [document quality](docs/quality.md), [snippet estimates](docs/snippet.md) |
| Headers, search directives, canonical, social and structured data | [Metadata](docs/meta.md) |
| Depth, duplicate groups, orphans, redirects, language alternates and sitemaps | [Site graph](docs/graph.md) |
| Local files, HTTP probes, fragments and asset references | [Local files](docs/local.md), [network policies](docs/links.md), [CSS](docs/css.md) |

See the [Rust audit and rule authoring guide](docs/rust-audit.md) for the extension contract, test plan and measured tradeoffs.

For native checks, add a `Check` entry in [checks.rs](src/checks.rs) with rule metadata and an evaluator over the shared response. Declare supported fields with `.settings(...)`, attach a compiled group with `.plugin("name")` and use `.optional()` to keep advice out of the recommended preset. Registration, severity, overrides and reporting follow from that entry. Group checks requiring the same HTML traversal in a module and export its rule list through [engine::rules](src/engine.rs). Use synthetic fixtures for passing and failing cases.

## Check links

```sh
gossamer check README.md 'docs/**/*.md' public --root public
gossamer check --offline docs
gossamer check https://example.org/docs/
gossamer crawl --external
```

`check` probes remote links by default. `crawl` stays on the start origin by default. A direct URL passed to `check` tests that destination. Use `crawl` to discover links on a page. Remote checks share results across sources, fall back from HEAD to GET, respect retry delays, and distinguish blocked requests from confirmed broken links.

To catch redirects to a signup site without checking every third party, add
the exact hostname to [`links.first_party_domains`](docs/links.md#first-party-domains).
Gossamer checks these links without forwarding credentials or crawling the other site.

```toml
[links]
first_party_domains = ["trial.example.org"]
external = false
```

```toml
[links]
external_fragments = true
concurrency = 32
per_host = 4

[links.hosts."docs.example.org"]
method = "get"
retries = 1
concurrency = 2

[links.hosts."partners.example.org"]
skip = true
```

Use `accept = [403]` on a specific host only if you intend to count that status as success. A skipped or accepted challenge does not verify the destination content.

## Answer engine optimization

```sh
gossamer rules --plugin aeo
gossamer crawl --aeo --snapshot .gossamer/answers.db
gossamer lint .gossamer/answers.db --aeo --citations observations.json
```

The built-in `aeo` plugin is enabled by default. Use `--aeo` to focus the report on answer visibility and explicitly probe `/llms.txt` during a crawl. Actual citations require observations.

Set `markdown_alternates = true` under `[crawl]` to verify [advertised Markdown exports](docs/markdown.md#advertised-exports) even with `assets = false`. Ordinary pages take priority. Same-origin exports use the remaining budget and report failures against their referring pages.

To disable the entire group, including Markdown discovery and citation analysis, set this in `gossamer.toml`. The switch takes precedence over individual rule settings. Ordinary SEO and link checks continue to run.

```toml
[plugins]
aeo = false
```

With the plugin enabled, you can audit four areas.

1. Set [per-agent expectations](docs/access.md) independently for search, user fetches, training and product controls. Review policy on parsed pages and in-scope sitemap entries, including URLs blocked by robots.txt.
2. Review [snippet restrictions and answer content](docs/answers.md), including excluded passages, heading links, article shells and provenance.
3. Verify [llms.txt structure](docs/geo.md) and [Markdown resources](docs/markdown.md) against crawled targets. These are optional publishing conventions.
4. Supply [observed answers](docs/citations.md) to catch missing, redirected, broken or unexpected citations in CI. Set `resolve_redirects = true` under `[rules."citation.wrong-destination"]` to accept a verified redirect to an expected page. The checker never sends the observations to a provider.

```toml
[rules."aeo.access".agents]
OAI-SearchBot = "allow"
Claude-SearchBot = "allow"
GPTBot = "block"
```

## JavaScript as a last resort

HTTP-only scans are the default. Install the optional [sandboxed Chromium helper](docs/render.md) before enabling rendering.

```toml
[crawl]
render = "auto"
render_paths = ["/interactive/**"]
render_limit = 10
render_concurrency = 2
render_timeout_secs = 10
# render_ready = 'html[data-has-hydrated="true"]'
```

`auto` selects sparse scripted pages and explicitly matched paths. `always` selects all HTML pages within the budget. Rust supplies the original response to the browser and handles permitted same-origin GETs. Each page gets a fresh browser. Gossamer compares the DOM with the raw response, keeps diagnostics from both and retains discovered links. Sites requiring third-party scripts, cookies, redirects or long hydration can produce incomplete renders.

Set `render_ready` to a CSS selector marking a completed page. It replaces the default 500 ms delay on every selected page. If the marker never appears, Gossamer keeps the original HTML and records `render.inconclusive` for offline replay.
