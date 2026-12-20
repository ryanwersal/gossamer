use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use gossamer::{
    Finding,
    config::Config,
    engine::{self, Audit},
    links, local, report,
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
    #[arg(long,global=true,default_value="text",value_parser=["text","json","csv","sarif"])]
    format: String,
    #[arg(long, short, global = true)]
    output: Option<PathBuf>,
    #[arg(long,global=true,value_parser=["error","warn","info","never"],default_value="error")]
    fail_on: String,
    #[arg(long, global = true)]
    baseline: Option<PathBuf>,
    /// Check recorded answers against this crawl or snapshot.
    #[arg(long, global = true)]
    citations: Option<PathBuf>,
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
    /// Compare two JSON reports and show new findings.
    Diff { before: PathBuf, after: PathBuf },
    /// Write a starter configuration.
    Init,
    /// List built-in checks and default severities.
    Rules {
        #[arg(long,value_parser=["aeo"])]
        plugin: Option<String>,
    },
    /// Describe a built-in check.
    Explain { id: String },
}

fn read(path: &Path) -> Result<Vec<Finding>> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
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
    let path = cli.config.as_deref().unwrap_or(Path::new("gossamer.toml"));
    let rules = engine::rules();
    match &cli.command {
        Command::Init => {
            use std::io::Write;
            fs::File::create_new(path)?.write_all(include_bytes!("../gossamer.example.toml"))?;
            return Ok(false);
        }
        Command::Rules { .. } | Command::Explain { .. } => {
            let rules = match &cli.command {
                Command::Rules { plugin: Some(_) } => gossamer::aeo::rules().collect(),
                _ => rules,
            };
            let mut count = 0;
            for r in &rules {
                if let Command::Explain { id } = &cli.command
                    && id != r.id
                {
                    continue;
                }
                println!("{:36} {:6} {}", r.id, r.severity, r.description);
                count += 1;
            }
            ensure!(count > 0, "unknown rule");
            return Ok(false);
        }
        _ => {}
    }
    ensure!(
        cli.citations.is_none()
            || matches!(&cli.command, Command::Crawl { .. } | Command::Lint { .. }),
        "--citations requires crawl or lint"
    );
    let config = if cli.config.is_some() || path.exists() {
        Config::read(path)?
    } else {
        Config::default()
    };
    let (mut crawl, auth, mut probes, policy) = config.compile(&rules)?;
    ensure!(
        policy.aeo || (!cli.aeo && cli.citations.is_none()),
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
                local::scan(&local, root.as_deref())?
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
            let mut audit = match command {
                Command::Lint { snapshot } => {
                    probes.external = false;
                    Audit::replay(&snapshot, &crawl, &policy)?
                }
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
                    engine::crawl(target, &crawl, &auth, policy.clone(), snapshot.as_deref())
                        .await?
                }
                _ => unreachable!(),
            };
            if let Some(path) = cli.citations {
                audit.findings.extend(gossamer::aeo::citations::analyze(
                    &audit.root,
                    &audit.site,
                    &fs::read_to_string(path)?,
                )?);
            }
            audit.finish(&policy, &probes).await?;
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
        let ids: std::collections::HashSet<_> =
            gossamer::aeo::rules().map(|rule| rule.id).collect();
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
    let output = report::format(&findings, &rules, &cli.format)?;
    if let Some(path) = cli.output {
        fs::write(path, output)?
    } else {
        println!("{output}")
    }
    eprintln!("{} findings", findings.len());
    let rank = |s: &str| match s {
        "error" => 3,
        "warn" => 2,
        "info" => 1,
        _ => 4,
    };
    Ok(findings
        .iter()
        .any(|f| rank(&f.severity) >= rank(&cli.fail_on)))
}
