#![cfg_attr(not(test), deny(clippy::unwrap_used))]

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use gossamer::{
    Finding, aeo,
    config::{Config, FailOn},
    engine::{self, Audit},
    guidance, links, local, report, visibility,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Instant,
};
use url::Url;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[arg(long, short, global = true)]
    config: Option<PathBuf>,
    #[arg(long,global=true,default_value="text",value_parser=["text","html","json","csv","sarif","visibility"])]
    format: String,
    #[arg(long, short, global = true)]
    output: Option<PathBuf>,
    /// Override fail_on from the configuration (default error).
    #[arg(long, global = true, value_enum)]
    fail_on: Option<FailOn>,
    #[arg(long, global = true)]
    baseline: Option<PathBuf>,
    /// Check recorded answers against this crawl or snapshot.
    #[arg(long, global = true)]
    citations: Option<PathBuf>,
    /// Join offline search and citation metrics to findings with --format visibility.
    #[arg(long, global = true, value_name = "FILE")]
    visibility: Option<PathBuf>,
    /// Restrict diagnostics to answer engine and crawler visibility checks.
    #[arg(long, global = true)]
    aeo: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Discover and audit a site. Save an optional private snapshot for offline rechecks.
    Crawl {
        url: Option<Url>,
        #[arg(long)]
        snapshot: Option<PathBuf>,
        #[arg(long)]
        external: bool,
    },
    /// Rerun checks against a saved snapshot without network access.
    Lint { snapshot: PathBuf },
    /// Check files, directories, globs and remote links.
    Check {
        #[arg(required = true)]
        paths: Vec<String>,
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        offline: bool,
    },
    /// Compare two JSON reports and show new findings at their saved severities.
    Diff { before: PathBuf, after: PathBuf },
    /// Write a starter configuration.
    Init,
    /// List checks and their configured severities.
    Rules {
        #[arg(long)]
        plugin: Option<String>,
        /// Include overrides for this URL or path.
        #[arg(long)]
        path: Option<String>,
    },
    /// Describe a check and show its configured severity and settings.
    Explain {
        id: String,
        /// Include overrides for this URL or path.
        #[arg(long)]
        path: Option<String>,
    },
}

fn destination(path: &Path) -> Result<PathBuf> {
    if path.try_exists()? {
        return Ok(path.canonicalize()?);
    }
    ensure!(
        !path.is_symlink(),
        "dangling output symlink {}",
        path.display()
    );
    let absolute = std::path::absolute(path)?;
    let parent = absolute.parent().context("invalid output path")?;
    Ok(parent
        .canonicalize()?
        .join(absolute.file_name().context("missing output filename")?))
}

fn protect_inputs(output: &Path, inputs: &[PathBuf]) -> Result<()> {
    if !output.try_exists()? {
        return Ok(());
    }
    let handle = same_file::Handle::from_path(output)?;
    for input in inputs {
        ensure!(
            same_file::Handle::from_path(input)? != handle,
            "output {} would overwrite input {}",
            output.display(),
            input.display()
        );
    }
    Ok(())
}

impl Cli {
    fn validate_outputs(&self, mut inputs: Vec<PathBuf>) -> Result<()> {
        inputs.extend(
            self.baseline
                .iter()
                .chain(&self.citations)
                .chain(&self.visibility)
                .cloned(),
        );
        match &self.command {
            Command::Lint { snapshot } => inputs.push(snapshot.clone()),
            Command::Diff { before, after } => inputs.extend([before.clone(), after.clone()]),
            Command::Crawl {
                snapshot: Some(snapshot),
                ..
            } => {
                let db = destination(snapshot)?;
                protect_inputs(snapshot, &inputs)?;
                if let Some(output) = &self.output {
                    ensure!(
                        db != destination(output)?,
                        "snapshot and output share a destination"
                    );
                    if snapshot.try_exists()? {
                        inputs.push(snapshot.clone());
                    }
                }
            }
            _ => {}
        }
        if let Some(output) = &self.output {
            protect_inputs(output, &inputs)?;
        }
        Ok(())
    }
}

fn read(path: &Path) -> Result<Vec<Finding>> {
    let findings: Vec<Finding> = serde_json::from_slice(&fs::read(path)?)?;
    for (i, f) in findings.iter().enumerate() {
        ensure!(
            matches!(f.severity.as_str(), "info" | "warn" | "error"),
            "{} finding {} has invalid severity {:?}",
            path.display(),
            i + 1,
            f.severity
        );
    }
    Ok(findings)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(true) => ExitCode::FAILURE,
        Ok(false) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gossamer: {e:#}");
            ExitCode::from(2)
        }
    }
}

async fn run() -> Result<bool> {
    let start = Instant::now();
    let cli = Cli::parse();
    ensure!(
        cli.visibility.is_some() == (cli.format == "visibility"),
        "use --visibility FILE and --format visibility together"
    );
    ensure!(
        cli.visibility.is_none()
            || matches!(
                cli.command,
                Command::Crawl { .. }
                    | Command::Lint { .. }
                    | Command::Diff { .. }
                    | Command::Check { .. }
            ),
        "--visibility requires crawl, lint, check or diff"
    );
    let path = cli.config.as_deref().unwrap_or(Path::new("gossamer.toml"));
    if matches!(cli.command, Command::Init) {
        use std::io::Write;
        fs::File::create_new(path)?.write_all(include_bytes!("../gossamer.example.toml"))?;
        return Ok(false);
    }
    ensure!(
        cli.citations.is_none()
            || matches!(&cli.command, Command::Crawl { .. } | Command::Lint { .. }),
        "--citations requires crawl or lint"
    );
    let rules = engine::rules();
    let (config, sources) = if cli.config.is_some() || path.try_exists()? {
        Config::read_with_sources(path, &rules)?
    } else {
        (Config::default(), Vec::new())
    };
    cli.validate_outputs(sources)?;
    let metrics = cli
        .visibility
        .as_ref()
        .map(|file| {
            let input =
                fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
            visibility::parse(&input)
                .with_context(|| format!("invalid visibility data in {}", file.display()))
        })
        .transpose()?;
    let fail_on = cli.fail_on.unwrap_or(config.fail_on);
    let (mut crawl, auth, mut probes, policy) = config.compile(&rules)?;
    ensure!(
        policy.plugin_enabled(aeo::NAME) || (!cli.aeo && cli.citations.is_none()),
        "the aeo plugin is disabled in this configuration"
    );
    if cli.aeo {
        ensure!(
            matches!(
                &cli.command,
                Command::Crawl { .. } | Command::Lint { .. } | Command::Diff { .. }
            ),
            "--aeo requires crawl, lint or diff"
        );
        crawl.probe_llms = true;
    }
    match &cli.command {
        Command::Rules { plugin, path } => {
            if let Some(name) = plugin {
                ensure!(
                    rules.iter().any(|r| r.plugin == Some(name)),
                    "unknown plugin {name}"
                );
            }
            let json = cli.format == "json";
            let guides = if json {
                guidance::catalog()?
            } else {
                Default::default()
            };
            let mut rows = Vec::new();
            let mut show = |id: &str, description: &str, plugin: Option<&str>| -> Result<()> {
                let severity = policy.severity(id, path.as_deref())?;
                if json {
                    rows.push(serde_json::json!({
                        "id": id, "description": description, "severity": severity,
                        "plugin": plugin, "guidance": guides.get(id),
                    }));
                } else {
                    println!("{id:36} {severity:6} {description}");
                }
                Ok(())
            };
            for rule in &rules {
                if plugin.is_none() || rule.plugin == plugin.as_deref() {
                    show(rule.id, rule.description, rule.plugin)?;
                }
            }
            if plugin.is_none() {
                for (id, description) in policy.custom_rules() {
                    show(id, &description, None)?;
                }
            }
            if json {
                let output = serde_json::to_string_pretty(&rows)?;
                if let Some(path) = cli.output {
                    fs::write(path, output)?;
                } else {
                    println!("{output}");
                }
            }
            return Ok(false);
        }
        Command::Explain { id, path } => {
            let level = policy.severity(id, path.as_deref())?;
            if let Some(rule) = rules.iter().find(|rule| rule.id == id) {
                println!("{id:36} {level:6} {}", rule.description);
                if let Some(guide) = guidance::catalog()?.get(id) {
                    println!("Why it matters  {}", guide.why);
                    println!("What to do      {}", guide.fix);
                    println!("Source          {}  {}", guide.source, guide.url);
                }
                if let Some(name) = rule.plugin {
                    println!("plugin = {name}");
                }
                println!("recommended = {}", rule.recommended);
                for setting in rule.settings {
                    println!("{} accepts {}", setting.name(), setting.kind());
                    if let gossamer::Setting::TokenMap(_, choices) = setting {
                        println!("allowed values = {}", choices.join(", "));
                    }
                }
            } else {
                let (_, description) = policy
                    .custom_rules()
                    .find(|(key, _)| key == id)
                    .with_context(|| format!("unknown rule {id}"))?;
                println!("{id:36} {level:6} {description}");
            }
            if let Some(options) = policy.options.get(id) {
                print!("{}", toml::to_string(options)?);
            }
            return Ok(false);
        }
        _ => {}
    }
    let policy = Arc::new(policy);
    let mut findings = match cli.command {
        Command::Diff { before, after } => report::diff(&read(&before)?, &read(&after)?),
        Command::Check {
            paths,
            root,
            offline,
        } => {
            probes.external = !offline;
            let (remote, local): (Vec<_>, Vec<_>) = paths
                .into_iter()
                .partition(|s| s.starts_with("http://") || s.starts_with("https://"));
            ensure!(
                !offline || remote.is_empty(),
                "direct URL checks require network access"
            );
            let (mut f, mut sources) = if local.is_empty() {
                (vec![], vec![])
            } else {
                let files = local::sources(&local)?;
                if let Some(output) = &cli.output {
                    protect_inputs(output, &files)?;
                }
                local::scan_files(files, root.as_deref())?
            };
            for s in remote {
                let url = Url::parse(&s)?;
                ensure!(
                    gossamer::http::safe(&url),
                    "URL credentials are not supported"
                );
                sources.push((s, url));
            }
            f.extend(links::check(sources, &Default::default(), &probes).await?);
            policy.apply(&mut f)?;
            f
        }
        command => {
            let observations = cli.citations.map(fs::read_to_string).transpose()?;
            let mut audit = match command {
                Command::Lint { snapshot } => Audit::replay(&snapshot, &crawl, &policy)?,
                Command::Crawl {
                    url,
                    snapshot,
                    external,
                } => {
                    let target = url
                        .or_else(|| crawl.url.clone())
                        .context("pass a URL or configure crawl.url")?;
                    if auth.basic.is_some() {
                        ensure!(
                            crawl
                                .url
                                .as_ref()
                                .is_some_and(|u| u.origin() == target.origin()),
                            "auth.basic requires a matching crawl.url origin"
                        );
                    }
                    probes.external |= external;
                    let audit =
                        engine::crawl(target, &crawl, &auth, policy.clone(), snapshot.as_deref())
                            .await?;
                    // A case-insensitive filesystem may alias two previously absent names.
                    if let (Some(output), Some(db)) = (&cli.output, snapshot) {
                        protect_inputs(output, &[db])?;
                    }
                    audit
                }
                _ => unreachable!(),
            };
            audit
                .finish_with_citations(&policy, &probes, observations.as_deref())
                .await?;
            eprintln!(
                "{} URLs, {} rendered, {:.2}s",
                audit.site.responses.len(),
                audit.rendered,
                start.elapsed().as_secs_f64()
            );
            audit.findings
        }
    };
    if cli.aeo {
        let ids: std::collections::HashSet<_> = rules
            .iter()
            .filter(|r| r.plugin == Some(aeo::NAME))
            .map(|r| r.id)
            .collect();
        findings.retain(|f| {
            ids.contains(f.rule.as_str())
                || matches!(
                    f.rule.split_once('.'),
                    Some(("render" | "robots" | "crawl" | "http", _))
                )
        });
    }
    if let Some(path) = cli.baseline {
        findings = report::diff(&read(&path)?, &findings)
    }
    let output = match metrics {
        Some(metrics) => metrics.report(&findings)?,
        None => report::format(&findings, &rules, &cli.format)?,
    };
    if let Some(path) = cli.output {
        fs::write(path, output)?
    } else {
        println!("{output}")
    }
    eprintln!("{} findings", findings.len());
    Ok(findings.iter().any(|f| fail_on.matches(&f.severity)))
}
