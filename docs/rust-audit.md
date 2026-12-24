# Rust and architecture audit · 21 December 2026

The review started from v0.1.3 and covered the Rust library and CLI, browser boundary, snapshot format, dependencies, release tooling and Linux workflows. The Rust changes through `7f90e1b1` retain 240 built-in checks, including 41 in the AEO plugin.

## Findings and verification

| Risk | Change | Regression check |
| --- | --- | --- |
| A report could truncate an input, or an empty crawl could replace a good capture | Check destination identity before writes, including inherited configuration and expanded local files. Require a nonempty crawl before committing SQLite. | [Path aliases](../tests/paths.rs) and [rollback](../tests/coverage.rs) |
| Response timing changed which pages or browser candidates fit a budget | Fetch concurrently and consume in admission order. Count both queues against the document limit. Honor shared retry deadlines without sleeping under a lock. | [Delayed parents and simultaneous browsers](../tests/coverage.rs) |
| A later fragment check could reuse the wrong HTTP method's result | Cache HEAD and GET attempts separately and share the GET fallback. | [Probe order and retry tests](../src/links.rs) |
| Partial sitemaps produced unsupported absence claims | Decode XML references and CDATA. Consult unfiltered discovery findings on crawl and replay before reporting absence. | [Sitemap parsing](../src/discovery.rs) and [coverage tests](../tests/coverage.rs) |
| Graph checks used the wrong evidence | Respect HTTP robots scopes and line boundaries, head-only canonical and language declarations, significant URL characters and the first visible main landmark. Reject a DOM captured after a path or query change. | [HTTP tests](../tests/crawl.rs), [page tests](../src/page.rs), [browser tests](../src/render.rs) |
| One robots group multiplied memory use by its number of agents | Share the parsed rule list across agents. Normalize case-insensitive policy keys before merging inherited configuration. | [Access tests](../src/aeo/access.rs) and [registry tests](../tests/registry.rs) |
| Configuration could drift from the rule inventory | Store plugin, recommended status and typed setting declarations on each rule. Check definitions at startup. | [Registry contracts](../tests/registry.rs) and [CLI inspection](../tests/cli.rs) |

The lockfile contained three advisories. The XML upgrade covers [namespace processing](https://rustsec.org/advisories/RUSTSEC-2026-0195.html) and [attribute processing](https://rustsec.org/advisories/RUSTSEC-2026-0194.html). The bundled SQLite upgrade covers [malformed write-ahead logs](https://rustsec.org/advisories/RUSTSEC-2026-0459.html). A version match establishes exposure in the dependency graph. Reachability of each affected operation was not established. Both cargo-audit and cargo-deny cleared the updated versions.

## Adding a check

1. Specify a decision a maintainer can act on. Collect one failing example, one passing example and a counterexample that looks suspicious but is valid. Distinguish missing evidence from a confirmed failure. This follows [Ruff's rule proposal guidance](https://docs.astral.sh/ruff/rule-proposals/) and [Clippy's lint development workflow](https://doc.rust-lang.org/clippy/development/adding_lints.html).
2. Use a custom selector for a site-specific element count. For a check over an existing response, add one entry to [CHECKS](../src/checks.rs). Its executable example covers configuration, evaluation and severity. Use a stable ID, short description and default severity. Add `.optional()` for advice that should require explicit opt-in.
3. Declare supported fields with [Setting](../src/rule.rs). Consume those same keys in the evaluator. Test the threshold on both sides. All rules accept severity independently. A changed severity alone does not invalidate a saved baseline.
4. Use `.plugin("name")` to group independent checks. Registration makes the group available to `[plugins]` and `rules --plugin`. Disabled groups override path settings. Keep shared parsing and cross-page checks in their existing modules. A new collector that performs work must also guard that work with `policy.plugin_enabled(name)`, as [AEO](../src/aeo/mod.rs) does in the [engine](../src/engine.rs).
5. Add a table keyed by the exact ID in the relevant [rule guide](rules/). Explain the impact in `why` and the next decision in `fix`. Give the primary publisher and topic in `source` and link to the specific page in `url`. Identify tool heuristics explicitly. The [catalog test](../src/guidance.rs) checks every ID and rejects stale entries.
6. For new evidence, define what a capture stores and how older snapshots behave. Exercise live and offline paths with the same fixture. Compare existing reports before enabling a new diagnostic by default.

Plugins are compiled into the binary. Independent checks share the parsed response. The framework does not load executable code from a site or its configuration. Library consumers should construct rules with `Rule::new`, query `Policy::plugin_enabled(aeo::NAME)` and pass a compiled policy to `checks::analyze`. These replace direct struct literals, the old `Policy.aeo` field and the options-only evaluator argument.

## Repeatable checks

- `mise run check` uses [Rust 1.100.1](https://blog.rust-lang.org/2026/11/27/Rust-1.100.1/), edition 2024 and the committed lockfile. It runs rustfmt, all-target Clippy, strict rustdoc, Rust tests including documentation examples, and the Python tooling tests. [Cargo's lint configuration](https://doc.rust-lang.org/cargo/reference/manifest.html#the-lints-section) forbids unsafe code in this package. Production targets deny unchecked unwraps. Follow the [Clippy CI guidance](https://doc.rust-lang.org/clippy/usage.html) and [rustdoc lint guide](https://doc.rust-lang.org/rustdoc/lints.html) when changing the toolchain.
- `mise run audit` checks [advisories](https://embarkstudios.github.io/cargo-deny/checks/advisories/index.html), yanks and [dependency sources](https://embarkstudios.github.io/cargo-deny/checks/sources/index.html). The feed changes over time, so CI runs this separately from the locked build.
- `mise run coverage` gates Rust line coverage at 90%. This includes tests inside source modules and excludes standalone integration test files and JavaScript. Run `mise run test:browser` with the [browser dependencies](render.md) and `mise run test:aeo` separately.
- `mise run bench --baseline /path/to/saved/gossamer` compares ten alternating pairs and checks exact request counts and expected findings. See [the benchmark policy](../README.md#performance) for the blocking thresholds. Loopback timings depend heavily on pacing and socket scheduling.

## Measured results

On macOS ARM64 the standard LLVM run measured 91.19% line coverage. Four optional Chromium tests passed, including a two-browser fixture where neither page can finish until both have requested data. Replaying two existing SQLite captures produced identical rule, source, evidence and severity sets to v0.1.3. These replays exercise snapshot compatibility and unchanged findings. The new edge cases use dedicated regression fixtures.

The final local run used 256 synthetic pages and a saved native v0.1.3 release binary. Paired changes use the median of the ten ratios, which can differ from the ratio of the two medians.

| Workload | v0.1.3 median | Reviewed build median | Paired elapsed time change |
| --- | ---: | ---: | ---: |
| Loopback crawl | 285.8 ms | 51.1 ms | −82.1% |
| Offline lint | 76.8 ms | 77.0 ms | +1.6% |
| Local links | 43.3 ms | 37.2 ms | −2.7% |

A first run rejected four missing requests. The fixture server's default backlog was five connections for eight clients. Increasing the backlog fixed the incomplete run without relaxing the assertions. The crawl fixture sets the rate to 100,000 requests per second to exercise local throughput. Skipping waits for elapsed deadlines matters most at this setting. An earlier valid run showed +7.0% for offline lint and +1.9% for links. Neither run crossed the regression threshold. Use the same-runner Linux comparison for merge decisions.

## Remaining limits

- Ordered consumption can delay new work behind a slow early request. The concurrency setting bounds pending documents. The discovered URL set, graph, report and browser processes have separate memory costs. Profile peak memory on a representative large capture before adding another cache or queue.
- Stored headers from older captures cannot recover lost line boundaries. A skipped external sitemap or entry conservatively suppresses sitemap absence checks. Recheck incomplete crawls before acting on site-wide conclusions.
- Chromium coverage uses synthetic, same-origin pages. The test environment does not reproduce every site's hydration or consent flow. Windows path encoding has synthetic coverage only. Native release and installation targets remain Linux and macOS.
