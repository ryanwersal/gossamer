# Gossamer Desktop

Use the macOS app to run an audit, triage findings and share a filtered JSON report. The app runs the Gossamer CLI locally. It has no independent crawler or rule engine.

![A sample report with severity filters, affected rules, a sortable table and the explanation of a broken link](desktop.png)

## Install or build

On macOS 14 or later, run `brew install --cask ryanwersal/tools/gossamer-desktop`. Homebrew installs the matching CLI as a dependency. Each cask removes macOS quarantine on its installed artifact after checksum verification, skipping the usual Gatekeeper first-open check. No system-wide settings change.

If you installed 0.2.0 before the cask fix, refresh the tap and reinstall both casks to apply the steps.

```sh
brew update
brew reinstall --cask ryanwersal/tools/gossamer ryanwersal/tools/gossamer-desktop
```

For a manual installation that keeps quarantine in place, download `Gossamer.app.zip`, `SHA256SUMS` and a CLI archive from the [same GitHub release](https://github.com/ryanwersal/gossamer/releases/latest). Choose `darwin_arm64` for Apple Silicon or `darwin_amd64` for Intel. Check the two archive hashes against `SHA256SUMS`, extract both and move Gossamer.app into Applications. Choose the extracted `gossamer` executable in **Gossamer → Settings**.

Release builds use an ad-hoc signature. They are not notarized. If macOS blocks a downloaded app, review [Apple’s guidance on opening apps safely](https://support.apple.com/en-us/102445) and verify the release before deciding whether to open it.

To build both locally, install Xcode with Swift 6 and run `mise run package:desktop`. Launch `target/Gossamer.app` and choose `target/release/gossamer` in Settings. The default search covers the standard Apple Silicon and Intel Homebrew locations. A selected executable runs with your user permissions, so choose a trusted binary.

## Run a crawl

1. Choose **Project folder** to set the CLI working directory. The CLI reads `gossamer.toml` there automatically. Use **Choose config** to pass another TOML file explicitly. Choosing a file first sets its parent as the working directory. Changing folders resets the explicit file and clears credentials.
2. Enter a full HTTP or HTTPS URL, or leave the field blank to use `crawl.url` from your project. Without a project the app runs in a private temporary folder with CLI defaults.
3. For an authenticated site, configure [Basic authentication](../README.md#control-a-staging-crawl) with `GOSSAMER_USERNAME` and `GOSSAMER_PASSWORD`. Expand **Basic authentication** and enter the values. The app sends them to this crawl process only. The CLI checks that the requested origin matches the configuration. The app does not load shell profiles or .env files. For other credential variable names, run the CLI and open its JSON output.
4. Select **Start crawl**. Use search, filters and the inspector while new findings arrive. Cancel stops the process and restores the previous report.

**Live** marks provisional results. The app shows discovery, crawling, sitewide analysis and link validation. During crawling, pending URLs include in-flight work and candidates within the URL budget. Link validation counts distinct targets, including those already checked locally. After the first few completions the time estimate uses the current phase’s average rate and known queue. Discoveries, exclusions and slow responses can change the estimate.

When the crawl finishes, Desktop loads the final report with sitewide evidence and duplicates resolved. Filters and the selected finding carry over when still present. Export becomes available once the final rows match the filters. Live crawls require CLI 0.2.1 or newer. See the [progress stream](report.md#watch-a-crawl) for the CLI interface.

Rule presets, overrides, thresholds, request budgets, external probes and rendering come from the same config as CI. The app passes `--fail-on never` so it can display findings at every severity. Configuration and execution failures still stop the audit. Optional [rendering](render.md) requires a working Node and Playwright setup available to the app.

## Review results

- Open a Gossamer JSON array to review it exactly as saved, including historical severities and duplicate rows. Opening a JSON report does not recrawl the site. You can read the rows even when the CLI is missing.
- Open a SQLite snapshot (`.db`, `.sqlite` or `.sqlite3`) to rerun `gossamer lint` with the selected policy offline. To save snapshots, use [the CLI](../README.md#first-audit).
- The summary shows reported errors, warnings and info findings across the whole report. **Coverage limited** flags reported crawl, sitemap, fetch or render gaps. The affected count is the number of unique URL or path strings with findings. An empty or filtered report cannot establish full coverage.
- Desktop lists errors first, then warnings and info. Within each severity it orders findings by rule ID, URL or path, then evidence. Click a column to change the sort.
- Choose a rule, filter by severity or search for a URL, evidence, rule ID or description. **All findings** clears filters. Select a row to read the evidence, the impact, a suggested fix and a source. The inspector uses the installed CLI's rule guide. Custom checks show their selector when the matching config is available.
- Save the matching rows with **Shift-Command-S**. Treat exported URLs, evidence and snapshots as private data. Use **Command-O** to open another file, **Command-N** for a new audit and **Option-Command-I** to toggle the inspector.

## Develop

`mise run fmt:desktop` formats Swift sources. `mise run test:desktop` builds the CLI and tests report loading, filters, a local authenticated crawl and offline replay. `mise run package:desktop` also produces the universal app and `target/Gossamer.app.zip`. The macOS release job runs this task on its existing Intel runner.
