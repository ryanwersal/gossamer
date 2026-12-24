use crate::{Finding, Options, Rule, Setting, Site};

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use url::{Position, Url};

pub const RULES: &[Rule] = &[
    Rule::new(
        "aeo.access",
        "warn",
        "Page robots policy differs from the configured agent expectation",
    )
    .settings(&[Setting::TokenMap("agents", &["allow", "block", "ignore"])]),
    Rule::new(
        "aeo.content-signal",
        "info",
        "Declared content use preference",
    ),
    Rule::new(
        "aeo.content-signal-conflict",
        "warn",
        "Content use preferences disagree for the same scope",
    ),
    Rule::new(
        "aeo.access-config",
        "warn",
        "Invalid agent access expectation",
    ),
];

const BOTS: &[(&str, &str)] = &[
    ("Googlebot", "search"),
    ("OAI-SearchBot", "search"),
    ("Claude-SearchBot", "search"),
    ("PerplexityBot", "search"),
    ("ChatGPT-User", "user-fetch"),
    ("Claude-User", "user-fetch"),
    ("Perplexity-User", "user-fetch"),
    ("GPTBot", "training"),
    ("ClaudeBot", "training"),
    ("CCBot", "training"),
    ("Applebot-Extended", "training"),
    ("Google-Extended", "google-extended"),
];

#[derive(Default)]
struct Policy {
    groups: Vec<Rc<[PathRule]>>,
    signals: Signals,
}

struct PathRule {
    pattern: String,
    allow: bool,
    line: usize,
}

impl PathRule {
    fn priority(&self) -> (usize, bool) {
        (self.pattern.len(), self.allow)
    }

    fn matches(&self, path: &str) -> bool {
        let exact = self.pattern.strip_suffix('$');
        let pattern = exact.unwrap_or(&self.pattern);
        let Some((prefix, tail)) = pattern.split_once('*') else {
            return if exact.is_some() {
                path == pattern
            } else {
                path.starts_with(pattern)
            };
        };
        let Some(mut rest) = path.strip_prefix(prefix) else {
            return false;
        };
        let mut chunks = tail.split('*');
        if exact.is_some() {
            let Some(before) = rest.strip_suffix(chunks.next_back().unwrap_or_default()) else {
                return false;
            };
            rest = before;
        }
        for chunk in chunks {
            let Some((_, after)) = rest.split_once(chunk) else {
                return false;
            };
            rest = after;
        }
        true
    }
}

const KEYS: [&str; 3] = ["search", "ai-input", "ai-train"];
#[derive(Default, Clone, Copy)]
struct Signals([u8; 3]);

impl Signals {
    fn add(&mut self, value: &str) {
        for pair in value.split(',') {
            let Some((key, v)) = pair.split_once('=') else {
                continue;
            };
            if let Some(i) = KEYS.iter().position(|k| key.trim().eq_ignore_ascii_case(k)) {
                self.0[i] |= match v.trim().to_ascii_lowercase().as_str() {
                    "yes" => 1,
                    "no" => 2,
                    _ => 0,
                };
            }
        }
    }
    fn report(&self, url: &Url, scope: &str, header: Signals, out: &mut Vec<Finding>) {
        for (i, key) in KEYS.iter().enumerate() {
            let r = self.0[i];
            let h = header.0[i];
            if r | h == 0 {
                continue;
            }
            let label = |n: u8| ["unset", "yes", "no", "yes+no"][n as usize];
            let id = if r | h == 3 {
                "aeo.content-signal-conflict"
            } else {
                "aeo.content-signal"
            };
            out.push(Finding::new(
                url,
                id,
                format!(
                    "preference={key} scope={scope} robots.txt={} Content-Signal-header={}",
                    label(r),
                    label(h)
                ),
            ));
        }
    }
}

#[derive(Default)]
struct Group {
    names: BTreeSet<String>,
    rules: Option<Vec<PathRule>>,
    signals: Signals,
}

impl Group {
    fn finish(self, policies: &mut BTreeMap<String, Policy>) {
        let rules = self.rules.map(|mut rules| {
            rules.sort_by_key(|r| std::cmp::Reverse(r.priority()));
            Rc::<[PathRule]>::from(rules)
        });
        for name in self.names {
            let policy = policies.entry(name).or_default();
            if let Some(rules) = &rules {
                policy.groups.push(Rc::clone(rules));
            }
            for (value, signal) in policy.signals.0.iter_mut().zip(self.signals.0) {
                *value |= signal;
            }
        }
    }
}

fn parse(text: &str) -> BTreeMap<String, Policy> {
    let mut policies = BTreeMap::<String, Policy>::new();
    let mut group = Group::default();
    let mut directives = false;
    for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let Some((key, val)) = line.split('#').next().unwrap_or("").split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let val = val.trim();
        if key == "user-agent" {
            if directives {
                std::mem::take(&mut group).finish(&mut policies);
                directives = false;
            }
            if let Some(name) = val.split_ascii_whitespace().next() {
                group.names.insert(name.to_ascii_lowercase());
            }
            continue;
        }
        if !matches!(key.as_str(), "allow" | "disallow" | "content-signal") {
            continue;
        }
        directives = true;
        if key == "content-signal" {
            if group.names.is_empty() {
                group.names.insert("*".to_owned());
            }
            group.signals.add(val);
        } else if !group.names.is_empty() {
            // Even an empty Disallow selects this group over the wildcard.
            let rules = group.rules.get_or_insert_default();
            if !val.is_empty() {
                rules.push(PathRule {
                    pattern: robotstxt::parser::escape_pattern(val),
                    allow: key == "allow",
                    line: i + 1,
                });
            }
        }
    }
    if directives {
        group.finish(&mut policies);
    }
    policies
}

#[cfg(test)]
pub fn analyze(root: &Url, robots: &str, site: &Site, options: &Options) -> Vec<Finding> {
    analyze_scoped(root, Some(robots), site, options, |_| true)
}

/// Apply crawl scope to sitemap entries independently of robots permission.
/// An unavailable policy leaves only response header preferences to inspect.
pub fn analyze_scoped(
    root: &Url,
    robots: Option<&str>,
    site: &Site,
    options: &Options,
    in_scope: impl Fn(&Url) -> bool,
) -> Vec<Finding> {
    let mut out = Vec::new();
    let policies = robots.map(parse).unwrap_or_default();
    let mut bots: BTreeMap<_, _> = BOTS
        .iter()
        .map(|&(token, role)| {
            (
                token.to_ascii_lowercase(),
                (
                    token,
                    role,
                    matches!(role, "search" | "user-fetch").then_some(true),
                ),
            )
        })
        .collect();
    if let Some(agents) = options.get("aeo.access").and_then(|t| t.get("agents")) {
        if let Some(table) = agents.as_table() {
            for (token, value) in table {
                let expected = match value.as_str() {
                    Some("allow") => Some(true),
                    Some("block") => Some(false),
                    Some("ignore") => None,
                    _ => {
                        out.push(Finding::new(
                            root,
                            "aeo.access-config",
                            format!("{token}: expected allow, block or ignore"),
                        ));
                        continue;
                    }
                };
                bots.entry(token.to_ascii_lowercase())
                    .or_insert((token, "custom", None))
                    .2 = expected;
            }
        } else {
            out.push(Finding::new(
                root,
                "aeo.access-config",
                "agents must be a table",
            ));
        }
    }
    let fallback = Policy::default();
    let global = policies.get("*").unwrap_or(&fallback);
    let mut groups: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for (name, &(token, role, expected)) in &bots {
        if robots.is_some()
            && let Some(expected) = expected
        {
            let scope = if policies.get(name).is_some_and(|p| !p.groups.is_empty()) {
                name.as_str()
            } else {
                "*"
            };
            groups
                .entry(scope)
                .or_default()
                .push((token, role, expected));
        }
    }
    let scoped_signals: Vec<_> = policies
        .iter()
        .filter(|(scope, p)| scope.as_str() != "*" && p.signals.0 != [0; 3])
        .collect();
    let origin = root.origin();
    let eligible = |url: &Url| crate::http::safe(url) && url.origin() == origin;
    let mut targets = BTreeSet::new();
    for (url, response) in &site.responses {
        if response.page.is_some() && response.error.is_none() && eligible(url) {
            targets.insert(Cow::Borrowed(url));
        }
    }
    if !groups.is_empty() {
        for url in &site.sitemap {
            if !eligible(url) {
                continue;
            }
            let mut url = Cow::Borrowed(url);
            if url.fragment().is_some() {
                url.to_mut().set_fragment(None);
            }
            if in_scope(&url) {
                targets.insert(url);
            }
        }
    }
    for target in targets {
        let url = target.as_ref();
        let response = site.responses.get(url);
        let page = response.filter(|r| r.page.is_some() && r.error.is_none());
        let observation = if page.is_none() && response.is_none_or(|r| r.status == 0) {
            " (policy-only)"
        } else {
            ""
        };
        let path =
            robotstxt::parser::escape_pattern(&url[Position::BeforePath..Position::AfterQuery]);
        for (&scope, agents) in &groups {
            let policy = policies.get(scope).unwrap_or(&fallback);
            let matched = policy
                .groups
                .iter()
                .filter_map(|rules| rules.iter().find(|r| r.matches(&path)))
                .min_by_key(|r| std::cmp::Reverse(r.priority()));
            let allowed = matched.is_none_or(|r| r.allow);
            for &(token, role, expected) in agents {
                if allowed == expected {
                    continue;
                }
                let state = |allow| if allow { "allow" } else { "block" };
                let evidence = matched.map_or_else(
                    || "no matching path rule".to_string(),
                    |r| {
                        format!(
                            "line {} {}: {}",
                            r.line,
                            if r.allow { "Allow" } else { "Disallow" },
                            r.pattern
                        )
                    },
                );
                let expected = state(expected);
                let actual = state(allowed);
                out.push(Finding::new(url,"aeo.access",format!(
                    "bot={token} role={role} expected={expected} actual={actual} robots.txt group={scope} {evidence}{observation}"
                )));
            }
        }
        let Some(response) = page else { continue };
        let mut header = Signals::default();
        if let Some(value) = response.headers.get("content-signal") {
            header.add(value);
        }
        global.signals.report(url, "*", header, &mut out);
        for &(scope, p) in &scoped_signals {
            let mut relevant = header;
            for (v, r) in relevant.0.iter_mut().zip(p.signals.0) {
                if r == 0 {
                    *v = 0;
                }
            }
            p.signals.report(url, scope, relevant, &mut out);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Page, Response};
    fn root() -> Url {
        Url::parse("https://example.org/").unwrap()
    }
    fn site(paths: &[&str]) -> Site {
        let mut s = Site::default();
        for path in paths {
            s.responses.insert(
                root().join(path).unwrap(),
                Response {
                    page: Some(Page::default()),
                    ..Default::default()
                },
            );
        }
        s
    }
    #[test]
    fn listed_and_parsed_urls_share_one_policy_check() {
        let mut s = site(&["/both", "/page"]);
        for path in [
            "/both",
            "/both#part",
            "/blocked#one",
            "/blocked#two",
            "/listed?q=1",
        ] {
            s.sitemap.insert(root().join(path).unwrap());
        }
        s.robots_blocked.insert(root().join("/blocked").unwrap());
        let robots =
            "User-agent: *\nContent-Signal: search=yes\nUser-agent: Googlebot\nDisallow: /";
        let results = analyze_scoped(&root(), Some(robots), &s, &Options::new(), |url| {
            url.path() != "/page"
        });
        let access: Vec<_> = results.iter().filter(|f| f.rule == "aeo.access").collect();
        assert_eq!(access.len(), 4);
        for path in ["/page", "/both", "/blocked", "/listed?q=1"] {
            let url = root().join(path).unwrap();
            let finding = access.iter().find(|f| f.url == url.as_str()).unwrap();
            assert_eq!(
                finding.evidence.contains("policy-only"),
                !s.responses.contains_key(&url)
            );
        }
        let signals: Vec<_> = results
            .iter()
            .filter(|f| f.rule == "aeo.content-signal")
            .collect();
        assert_eq!(signals.len(), 2);
        assert!(
            signals
                .iter()
                .all(|f| f.url.ends_with("/page") || f.url.ends_with("/both"))
        );
    }

    #[test]
    fn listed_targets_require_safe_origin_scope_and_explicit_bingbot_expectation() {
        let mut s = site(&["https://user@example.org/page"]);
        for path in [
            "/included",
            "/excluded",
            "https://example.net/",
            "https://user@example.org/",
            "file:///other",
        ] {
            s.sitemap.insert(root().join(path).unwrap());
        }
        let robots = Some("User-agent: Bingbot\nDisallow: /");
        let scope = |url: &Url| url.path() != "/excluded";
        assert!(analyze_scoped(&root(), robots, &s, &Options::new(), scope).is_empty());
        let options = toml::from_str(
            r#"["aeo.access".agents]
Bingbot = "allow""#,
        )
        .unwrap();
        let results = analyze_scoped(&root(), robots, &s, &options, scope);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://example.org/included");
        assert!(results[0].evidence.contains("bot=Bingbot"));
    }

    #[test]
    fn unavailable_policy_preserves_header_preferences_without_assuming_allow() {
        let mut s = site(&["/"]);
        s.sitemap.insert(root().join("/listed").unwrap());
        s.responses
            .get_mut(&root())
            .unwrap()
            .headers
            .insert("content-signal".into(), "ai-train=no".into());
        let options = toml::from_str(
            r#"["aeo.access".agents]
GPTBot = "block""#,
        )
        .unwrap();
        let results = analyze_scoped(&root(), None, &s, &options, |_| true);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].rule, "aeo.content-signal");
        assert!(results[0].evidence.contains("Content-Signal-header=no"));
        let known = analyze_scoped(&root(), Some(""), &s, &options, |_| true);
        assert_eq!(known.iter().filter(|f| f.rule == "aeo.access").count(), 2);
    }

    #[test]
    fn listed_nonpages_distinguish_http_responses_from_missing_observations() {
        let mut s = Site::default();
        for (path, status) in [("/denied", 403), ("/failed", 0)] {
            let url = root().join(path).unwrap();
            s.sitemap.insert(url.clone());
            s.responses.insert(
                url,
                Response {
                    status,
                    headers: BTreeMap::from([("content-signal".into(), "ai-input=no".into())]),
                    error: (status == 0).then(|| "timeout".into()),
                    ..Default::default()
                },
            );
        }
        let results = analyze(
            &root(),
            "User-agent: Googlebot\nDisallow: /",
            &s,
            &Options::new(),
        );
        assert_eq!(results.len(), 2);
        for f in results {
            assert_eq!(f.rule, "aeo.access");
            assert_eq!(
                f.evidence.contains("policy-only"),
                f.url.ends_with("/failed")
            );
        }
    }

    #[test]
    fn per_page_roles_and_exceptions() {
        let mut s = site(&[
            "/",
            "/private/a",
            "/private/view?ok",
            "https://example.net/private/a",
        ]);
        s.responses
            .insert(root().join("/private/file").unwrap(), Response::default());
        let robots = "User-agent: Googlebot\nDisallow: /private/*\nAllow: /private/view?ok$\nUser-agent: GPTBot\nDisallow: /\nUser-agent: Google-Extended\nDisallow: /";
        let results = analyze(&root(), robots, &s, &Options::new());
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://example.org/private/a");
        assert!(
            results[0]
                .evidence
                .contains("bot=Googlebot role=search expected=allow actual=block")
        );
        let opts = toml::from_str(
            r#"["aeo.access".agents]
 googlebot="ignore"
 GPTBot="allow"
 Google-Extended="allow"
 ChatGPT-User="block""#,
        )
        .unwrap();
        let results = analyze(&root(), robots, &s, &opts);
        assert_eq!(results.len(), 9);
        for role in ["training", "google-extended", "user-fetch"] {
            assert!(
                results
                    .iter()
                    .any(|f| f.evidence.contains(&format!("role={role}")))
            );
        }
    }
    #[test]
    fn preference_conflicts_are_independent_of_access() {
        let mut s = site(&["/", "/other"]);
        s.responses
            .get_mut(&root())
            .unwrap()
            .headers
            .insert("content-signal".into(), "search=no, ai-input=yes".into());
        let results = analyze(
            &root(),
            "User-agent: *\nContent-Signal: Search=YES, ai-train=no # ai-input=no\nAllow: /",
            &s,
            &Options::new(),
        );
        assert_eq!(results.len(), 5);
        assert_eq!(
            results
                .iter()
                .filter(|f| f.rule == "aeo.content-signal-conflict")
                .count(),
            1
        );
        assert!(
            results
                .iter()
                .all(|f| f.rule.starts_with("aeo.content-signal")
                    && f.severity.is_empty()
                    && RULES.iter().any(|r| r.id == f.rule))
        );
    }
    #[test]
    fn agents_share_one_rule_list_per_group() {
        let mut robots = String::new();
        for i in 0..500 {
            robots.push_str(&format!("User-agent: Bot{i}\n"));
        }
        for i in 0..500 {
            robots.push_str(&format!("Disallow: /section/{i}\n"));
        }
        let policies = parse(&robots);
        let shared = &policies["bot0"].groups[0];
        assert_eq!(shared.len(), 500);
        assert_eq!(policies.len(), 500);
        for policy in policies.values() {
            assert_eq!(policy.groups.len(), 1);
            assert!(Rc::ptr_eq(shared, &policy.groups[0]));
        }
    }

    #[test]
    fn overlapping_groups_keep_precedence_evidence_and_scoped_signals() {
        let robots = "User-agent: Googlebot
User-agent: Claude-User
Disallow: /docs
Content-Signal: search=yes
User-agent: GOOGLEBOT
Allow: /docs/public
Disallow: /docs
Content-Signal: search=no";
        let results = analyze(
            &root(),
            robots,
            &site(&["/docs/public", "/docs/private"]),
            &Options::new(),
        );
        let access: Vec<_> = results.iter().filter(|f| f.rule == "aeo.access").collect();
        assert_eq!(access.len(), 3);
        assert!(
            access
                .iter()
                .all(|f| f.evidence.contains("line 3 Disallow: /docs"))
        );
        assert!(
            access
                .iter()
                .all(|f| f.url.ends_with("/private") || f.evidence.contains("bot=Claude-User"))
        );
        let conflicts: Vec<_> = results
            .iter()
            .filter(|f| f.rule == "aeo.content-signal-conflict")
            .collect();
        assert_eq!(conflicts.len(), 2);
        assert!(
            conflicts
                .iter()
                .all(|f| f.evidence.contains("scope=googlebot"))
        );
    }

    #[test]
    fn merges_specific_groups_and_prefers_allow_on_ties() {
        let robots = "User-agent: *\nDisallow: /\nUser-agent: ClaudeBot\nDisallow: /one\nUser-agent: claudebot\nAllow: /one";
        let opts = toml::from_str(
            r#"["aeo.access".agents]
 ClaudeBot="block""#,
        )
        .unwrap();
        let results = analyze(&root(), robots, &site(&["/one"]), &opts);
        assert!(results.iter().any(|f|f.evidence.contains("bot=ClaudeBot")&&f.evidence.contains("Allow: /one")));
    }
    #[test]
    #[ignore = "manual many-path benchmark"]
    fn many_paths() {
        let mut s = Site::default();
        for i in 0..10_000 {
            s.responses.insert(
                root().join(&format!("/articles/{i}")).unwrap(),
                Response {
                    page: Some(Page::default()),
                    ..Default::default()
                },
            );
        }
        let mut robots = "User-agent: *\nDisallow: /*?draft=1$\n".to_owned();
        for i in 0..100 {
            robots.push_str(&format!("Disallow: /category/{i}/\n"));
        }
        let now = std::time::Instant::now();
        let results = analyze(&root(), &robots, &s, &Options::new());
        eprintln!("10,000 pages, 101 rules, 7 agents: {:?}", now.elapsed());
        assert!(results.is_empty());
    }

    #[test]
    fn empty_specific_rule_and_repeated_suffix() {
        let robots = "User-agent: *
Disallow: /*a$
User-agent: Googlebot
Disallow:";
        let results = analyze(&root(), robots, &site(&["/aa", "/aab"]), &Options::new());
        assert_eq!(results.len(), 6);
        assert!(
            results
                .iter()
                .all(|f| f.url.ends_with("/aa") && !f.evidence.contains("Googlebot"))
        );
    }
}
