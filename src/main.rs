#![cfg_attr(not(test), deny(clippy::unwrap_used))]

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use gossamer::{
    Finding, aeo,
    config::{Config, FailOn},
    engine::{self, Audit, Observer, Phase},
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
        /// Stream provisional progress and findings as JSON lines on stdout. Requires --output.
        #[arg(long, requires = "output")]
        progress: bool,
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

fn progress_stream(
    policy: &gossamer::config::Policy,
    select: impl Fn(&mut Vec<Finding>),
) -> impl FnMut(Phase, usize, usize, &[Finding]) -> Result<()> {
    use std::io::{self, Write};

    #[derive(serde::Serialize)]
    struct Update {
        phase: Phase,
        completed: usize,
        pending: usize,
        seconds: f64,
        findings: Vec<Finding>,
    }

    let mut phase = None;
    let mut start = Instant::now();
    let mut last = start;
    let mut cursor = 0;
    move |next, completed, pending, findings| {
        let now = Instant::now();
        if phase != Some(next) {
            phase = Some(next);
            start = now;
        } else if completed != 1 && pending != 0 && now.duration_since(last).as_millis() < 500 {
            return Ok(());
        }
        last = now;
        let mut delta = findings[cursor..].to_vec();
        cursor = findings.len();
        policy.apply(&mut delta)?;
        select(&mut delta);
        let line = serde_json::to_vec(&Update {
            phase: next,
            completed,
            pending,
            seconds: now.duration_since(start).as_secs_f64(),
            findings: delta,
        })?;
        let mut out = io::stdout().lock();
        out.write_all(&line)?;
        out.write_all(b"\n")?;
        out.flush()?;
        Ok(())
    }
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
    let baseline = cli.baseline.as_deref().map(read).transpose()?;
    let aeo_ids = cli.aeo.then(|| {
        rules
            .iter()
            .filter(|r| r.plugin == Some(aeo::NAME))
            .map(|r| r.id)
            .collect::<std::collections::HashSet<_>>()
    });
    let select = |findings: &mut Vec<Finding>| {
        if let Some(ids) = &aeo_ids {
            findings.retain(|f| {
                ids.contains(f.rule.as_str())
                    || matches!(
                        f.rule.split_once('.'),
                        Some(("render" | "robots" | "crawl" | "http", _))
                    )
            });
        }
        if let Some(before) = &baseline {
            *findings = report::diff(before, findings);
        }
    };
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
            let mut stream = progress_stream(&policy, &select);
            let mut observer: Option<&mut Observer<'_>> = match command {
                Command::Crawl { progress: true, .. } => Some(&mut stream),
                _ => None,
            };
            let mut audit = match command {
                Command::Lint { snapshot } => Audit::replay(&snapshot, &crawl, &policy)?,
                Command::Crawl {
                    url,
                    snapshot,
                    external,
                    ..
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
                    let audit = engine::crawl_with_progress(
                        target,
                        &crawl,
                        &auth,
                        policy.clone(),
                        snapshot.as_deref(),
                        observer.as_deref_mut(),
                    )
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
                .finish_with_progress(&policy, &probes, observations.as_deref(), observer)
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
    select(&mut findings);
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
