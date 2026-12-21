use crate::{Finding, Rule};
use anyhow::{Context, Result, bail, ensure};
use globset::GlobBuilder;
use pulldown_cmark::{Options, Parser, html};
use rayon::prelude::*;
use regex::Regex;
use scraper::{ElementRef, Html};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};
use url::Url;
use walkdir::WalkDir;

const MISSING_FILE: &str = "local.missing-file";
const MISSING_FRAGMENT: &str = "local.missing-fragment";

pub const RULES: &[Rule] = &[
    Rule::new(
        MISSING_FILE,
        "error",
        "A link points to a missing local file.",
    ),
    Rule::new(
        MISSING_FRAGMENT,
        "error",
        "A local link points to an unknown fragment.",
    ),
];

type ScanResult = (Vec<Finding>, Vec<(String, Url)>);

/// Check local links and return HTTP(S) destinations for the remote checker.
/// A supplied root resolves links beginning with a single slash.
pub fn scan(paths: &[String], root: Option<&Path>) -> Result<ScanResult> {
    scan_files(sources(paths)?, root)
}

pub fn sources(paths: &[String]) -> Result<Vec<PathBuf>> {
    let mut sources = BTreeSet::new();
    for input in paths {
        expand(Path::new(input), &mut sources).with_context(|| format!("Scanning {input}"))?;
    }

    Ok(sources.into_iter().collect())
}

pub fn scan_files(sources: Vec<PathBuf>, root: Option<&Path>) -> Result<ScanResult> {
    let root = root.map(std::path::absolute).transpose()?;
    let mut anchors = HashMap::new();
    let mut links = Vec::new();
    let docs: Vec<_> = sources.par_iter().map(|source| read(source)).collect();
    for (source, doc) in sources.into_iter().zip(docs) {
        let path = std::path::absolute(&source)?;
        let doc = doc?;
        if matches!(format_of(&path), Some(Format::Html | Format::Markdown)) {
            anchors.insert(path.clone(), doc.ids);
        }
        let base = Url::from_file_path(&path)
            .map_err(|_| anyhow::anyhow!("Invalid path: {}", path.display()))?;
        links.push((source.display().to_string(), base, doc.links));
    }

    let mut findings = Vec::new();
    let mut remote = Vec::new();
    for (source, base, targets) in links {
        for target in targets {
            let href = target.trim_ascii();
            let url = if href.starts_with("//") {
                Url::parse(&format!("https:{href}"))
            } else {
                base.join(href)
            };
            let Ok(url) = url else { continue };
            match url.scheme() {
                "http" | "https" => remote.push((source.clone(), url)),
                "file" => {
                    let site_root = root.as_deref().filter(|_| href.starts_with('/'));
                    if let Some(rule) = check_local(&url, site_root, &mut anchors)? {
                        findings.push(Finding::new(&source, rule, href));
                    }
                }
                _ => {}
            }
        }
    }
    Ok((findings, remote))
}

fn check_local(
    url: &Url,
    root: Option<&Path>,
    anchors: &mut HashMap<PathBuf, HashSet<String>>,
) -> Result<Option<&'static str>> {
    let Ok(mut path) = url.to_file_path() else {
        return Ok(None);
    };
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Ok(Some(MISSING_FILE));
    }
    if let Some(root) = root {
        let relative: PathBuf = path
            .components()
            .skip_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
            .collect();
        path = root.join(relative);
    }
    let fragment = url.fragment().filter(|s| !s.is_empty());
    // Path equality ignores trailing separators, but a file and a directory URL differ.
    let directory = url.path().ends_with('/');
    if !directory && let Some(ids) = anchors.get(&path) {
        return Ok(fragment.and_then(|id| missing_fragment(id, ids)));
    }
    let metadata = match fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(Some(MISSING_FILE));
        }
        Err(error) => return Err(error).with_context(|| format!("Checking {}", path.display())),
    };
    if directory && !metadata.is_dir() {
        return Ok(Some(MISSING_FILE));
    }
    let Some(fragment) = fragment else {
        return Ok(None);
    };
    if metadata.is_dir() {
        path.push("index.html");
        if !path.is_file() {
            return Ok(None);
        }
    } else if !metadata.is_file()
        || !matches!(format_of(&path), Some(Format::Markdown | Format::Html))
    {
        return Ok(None);
    }
    if !anchors.contains_key(&path) {
        anchors.insert(path.clone(), read(&path)?.ids);
    }
    Ok(missing_fragment(fragment, &anchors[&path]))
}

fn missing_fragment(fragment: &str, ids: &HashSet<String>) -> Option<&'static str> {
    let fragment = percent_encoding::percent_decode_str(fragment).decode_utf8_lossy();
    (!ids.contains(fragment.as_ref())).then_some(MISSING_FRAGMENT)
}

enum Format {
    Markdown,
    Html,
    Text,
}

fn format_of(path: &Path) -> Option<Format> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "md" | "markdown" | "mdown" | "mkd" => Some(Format::Markdown),
        "html" | "htm" => Some(Format::Html),
        "txt" | "text" => Some(Format::Text),
        _ => None,
    }
}

fn expand(input: &Path, sources: &mut BTreeSet<PathBuf>) -> Result<()> {
    ensure!(!input.as_os_str().is_empty(), "Empty input path");
    let input = input.strip_prefix(".").unwrap_or(input);
    let input = if input.as_os_str().is_empty() {
        Path::new(".")
    } else {
        input
    };
    if input.is_file() {
        sources.insert(input.into());
        return Ok(());
    }
    let (start, matcher) = if input.is_dir() {
        (input.to_owned(), None)
    } else {
        let prefix: PathBuf = input
            .iter()
            .take_while(|part| !part.to_string_lossy().contains(['*', '?', '[', '{']))
            .collect();
        ensure!(
            prefix != input,
            "No such file or directory: {}",
            input.display()
        );
        let pattern = GlobBuilder::new(&input.to_string_lossy())
            .literal_separator(true)
            .build()?;
        (
            if prefix.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                prefix
            },
            Some(pattern.compile_matcher()),
        )
    };
    let mut matched = false;
    for entry in WalkDir::new(start) {
        let entry = entry?;
        let path = entry.path();
        let path = path.strip_prefix(".").unwrap_or(path);
        if entry.file_type().is_file()
            && format_of(path).is_some()
            && matcher.as_ref().is_none_or(|glob| glob.is_match(path))
        {
            matched = true;
            sources.insert(path.to_owned());
        }
    }
    if matcher.is_some() && !matched {
        bail!("No documents matched {}", input.display());
    }
    Ok(())
}

#[derive(Default)]
struct Document {
    ids: HashSet<String>,
    links: Vec<String>,
}

fn read(path: &Path) -> Result<Document> {
    let text = fs::read_to_string(path).with_context(|| format!("Reading {}", path.display()))?;
    let mut doc = Document::default();
    let markdown = matches!(format_of(path), Some(Format::Markdown));
    let tree = match format_of(path) {
        Some(Format::Markdown) => {
            let mut rendered = String::new();
            let options = Options::ENABLE_TABLES
                | Options::ENABLE_STRIKETHROUGH
                | Options::ENABLE_HEADING_ATTRIBUTES;
            html::push_html(&mut rendered, Parser::new_ext(&text, options));
            Html::parse_fragment(&rendered)
        }
        Some(Format::Html) => Html::parse_document(&text),
        _ => {
            extract_urls(&text, &mut doc.links);
            return Ok(doc);
        }
    };
    let mut suffixes = HashMap::<String, usize>::new();
    for node in tree.tree.root().descendants() {
        if let Some(element) = ElementRef::wrap(node) {
            let name = element.value().name();
            if let Some(id) = element.attr("id") {
                doc.ids.insert(id.to_owned());
            } else if markdown && matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
                let heading = element.text().collect::<String>();
                let base: String = heading
                    .trim()
                    .to_lowercase()
                    .chars()
                    .filter(|c| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '-' | '_'))
                    .map(|c| if c.is_whitespace() { '-' } else { c })
                    .collect();
                if !doc.ids.insert(base.clone()) {
                    let suffix = suffixes.entry(base.clone()).or_default();
                    loop {
                        *suffix += 1;
                        if doc.ids.insert(format!("{base}-{suffix}")) {
                            break;
                        }
                    }
                }
            }
            if name == "a"
                && let Some(anchor) = element.attr("name")
            {
                doc.ids.insert(anchor.to_owned());
            }
            for attr in ["href", "src", "poster"] {
                if let Some(value) = element.attr(attr) {
                    doc.links.push(value.to_owned());
                }
            }
        } else if let Some(text) = node.value().as_text()
            && text.contains("://")
            && !node.ancestors().filter_map(ElementRef::wrap).any(|parent| {
                matches!(
                    parent.value().name(),
                    "code" | "pre" | "script" | "style" | "a"
                )
            })
        {
            extract_urls(text, &mut doc.links);
        }
    }
    Ok(doc)
}

fn extract_urls(text: &str, links: &mut Vec<String>) {
    static URL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bhttps?://[^\s<>"']+"#).expect("valid URL pattern"));
    for found in URL.find_iter(text) {
        let mut url = found
            .as_str()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ']', '}']);
        if url.ends_with(')') {
            let extra = url
                .matches(')')
                .count()
                .saturating_sub(url.matches('(').count());
            url = &url[..url.len() - extra.min(url.len() - url.trim_end_matches(')').len())];
        }
        links.push(url.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rejects_empty_inputs_and_reports_invalid_path_components() -> Result<()> {
        assert!(scan(&[String::new()], None).is_err());
        let dir = tempdir()?;
        let source = dir.path().join("page.md").display().to_string();
        fs::write(
            &source,
            "# First {#item}\n# Item-1\n# Item\n# Item\n\n[second](#item-2) [third](#item-3) [bad](page.md/child) [next](#gone)",
        )?;
        let (issues, _) = scan(std::slice::from_ref(&source), None)?;
        assert_eq!(
            issues,
            [
                Finding::new(&source, MISSING_FILE, "page.md/child"),
                Finding::new(&source, MISSING_FRAGMENT, "#gone"),
            ]
        );
        Ok(())
    }

    #[test]
    fn decoded_nul_reports_a_missing_file_and_continues() -> Result<()> {
        let dir = tempdir()?;
        let source = dir.path().join("page.md").display().to_string();
        fs::write(dir.path().join("a%00b"), "")?;
        fs::write(
            &source,
            "[bad](a%00b) [literal](a%2500b) [query](page.md?q=%00) [next](missing.md)",
        )?;
        let (issues, _) = scan(std::slice::from_ref(&source), None)?;
        assert_eq!(
            issues,
            [
                Finding::new(&source, MISSING_FILE, "a%00b"),
                Finding::new(&source, MISSING_FILE, "missing.md"),
            ]
        );
        Ok(())
    }

    #[test]
    fn scanning_the_target_does_not_change_fragment_or_directory_checks() -> Result<()> {
        let dir = tempdir()?;
        let source = dir.path().join("a.md").display().to_string();
        let target = dir.path().join("b.html").display().to_string();
        fs::write(
            &source,
            "[ok](b.html#here) [bad](b.html#there) [dir](b.html/) [both](b.html/#here) [root](/b.html/)",
        )?;
        fs::write(&target, "<h1 id=here>Here</h1>")?;
        let (issues, _) = scan(std::slice::from_ref(&source), Some(dir.path()))?;
        assert_eq!(
            issues,
            [
                Finding::new(&source, MISSING_FRAGMENT, "b.html#there"),
                Finding::new(&source, MISSING_FILE, "b.html/"),
                Finding::new(&source, MISSING_FILE, "b.html/#here"),
                Finding::new(&source, MISSING_FILE, "/b.html/"),
            ]
        );
        assert_eq!(scan(&[source, target], Some(dir.path()))?.0, issues);
        Ok(())
    }

    #[test]
    fn checks_relative_root_and_same_document_links() -> Result<()> {
        let dir = tempdir()?;
        let root = dir.path();
        fs::create_dir(root.join("pages"))?;
        let source = root.join("pages/start.md").display().to_string();
        fs::write(
            &source,
            r#"# Start

[here](#start) [missing](#absent) [root](/other%20page.html?lang=en#caf%C3%A9)
[old](../other%20page.html#legacy) [case](../other%20page.html#Legacy)
![ok](../photo.png?size=1) ![missing](lost.png#x) [mail](mailto:hi@example.org)
[dir](./#intro) [empty](#)
"#,
        )?;
        fs::write(
            root.join("other page.html"),
            r#"<p id="café"></p><a name="legacy"></a>"#,
        )?;
        fs::write(root.join("pages/index.html"), r#"<h1 id="intro">Hi</h1>"#)?;
        fs::write(root.join("photo.png"), [255])?;
        let (issues, remote) = scan(std::slice::from_ref(&source), Some(root))?;
        assert_eq!(
            issues,
            [
                Finding::new(&source, "local.missing-fragment", "#absent"),
                Finding::new(
                    &source,
                    "local.missing-fragment",
                    "../other%20page.html#Legacy"
                ),
                Finding::new(&source, "local.missing-file", "lost.png#x"),
            ]
        );
        assert!(remote.is_empty());
        Ok(())
    }

    #[test]
    fn checks_markdown_target_outside_inputs_and_ignores_code() -> Result<()> {
        let dir = tempdir()?;
        fs::write(
            dir.path().join("guide.md"),
            r#"# *Café* `Test_1`!

Café Test_1
------------

# Café Test_1
# Custom {#chosen}

~~~md
# Fake
~~~
"#,
        )?;
        let source = dir.path().join("start.md").display().to_string();
        fs::write(
            &source,
            r#"[first](guide.md#caf%C3%A9-test_1) [next](guide.md#café-test_1-1)
[last](guide.md#café-test_1-2) [custom](guide.md#chosen) [bad](guide.md#fake)

`[example](missing.md) https://example.org/code`

```html
<a href="missing.html"></a>
https://example.org/fenced
```

    ![bad](absent.png)

[reference][ext] <https://example.org/auto#part>

[ext]: http://example.org/doc#section "Title"
"#,
        )?;
        let (issues, remote) = scan(std::slice::from_ref(&source), None)?;
        assert_eq!(
            issues,
            [Finding::new(&source, MISSING_FRAGMENT, "guide.md#fake")]
        );
        assert_eq!(
            remote,
            [
                (
                    source.clone(),
                    Url::parse("http://example.org/doc#section")?
                ),
                (source, Url::parse("https://example.org/auto#part")?),
            ]
        );
        Ok(())
    }

    #[test]
    fn expands_globs_and_overlapping_directories_once() -> Result<()> {
        let dir = tempdir()?;
        let root = dir.path();
        fs::create_dir(root.join("sub"))?;
        let path = |name: &str| root.join(name).display().to_string();
        fs::write(
            path("a.html"),
            r#"<a href="//example.org/a?x=1&amp;y=2#top">link</a><img src="gone.png">"#,
        )?;
        fs::write(
            path("sub/b.txt"),
            "See (https://example.org/wiki/Foo_(bar)#a).",
        )?;
        fs::write(path("sub/c.MD"), "https://example.org/c#test")?;
        fs::write(path("sub/data.bin"), [255])?;
        let (issues, remote) = scan(&[path("**/*.{html,txt}")], None)?;
        assert_eq!(
            issues,
            [Finding::new(path("a.html"), MISSING_FILE, "gone.png")]
        );
        assert_eq!(
            remote,
            [
                (
                    path("a.html"),
                    Url::parse("https://example.org/a?x=1&y=2#top")?
                ),
                (
                    path("sub/b.txt"),
                    Url::parse("https://example.org/wiki/Foo_(bar)#a")?
                ),
            ]
        );
        let (_, all) = scan(&[path(""), path("sub/*"), path("a.html")], None)?;
        assert_eq!(all.len(), 3);
        assert_eq!(
            all[2],
            (path("sub/c.MD"), Url::parse("https://example.org/c#test")?)
        );
        assert!(scan(&[path("*.txt")], None).is_err());
        assert!(scan(&[path("missing.md")], None).is_err());
        Ok(())
    }
}
