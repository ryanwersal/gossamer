use crate::{Finding, Options, Rule, Setting};
use scraper::{ElementRef, Html, Selector};
use serde_json::Value;
use std::sync::LazyLock;
use toml::value::{Date, Datetime, Offset};
use url::Url;

const ID: &str = "sitemap.lastmod-before-publication";
pub const RULES: &[Rule] = &[Rule::new(
    ID,
    "warn",
    "Sitemap lastmod predates the corroborated article publication date",
)
.settings(&[Setting::Integer("grace_days")])];

fn date(raw: &str) -> Option<Date> {
    let raw = raw.trim();
    let parsed = raw.parse::<Datetime>().ok()?;
    let day = parsed.date?;
    if day.year == 0 {
        return None;
    }
    if let Some(time) = parsed.time {
        if raw.as_bytes().get(10) != Some(&b'T') || raw.ends_with('z') || time.second == Some(60) {
            return None;
        }
        if let Offset::Custom { minutes } = parsed.offset?
            && minutes.abs() > 14 * 60
        {
            return None;
        }
    }
    Some(day)
}

// Gregorian days since the start of year 1, using the local date as written.
fn ordinal(day: Date) -> i64 {
    let y = i64::from(day.year) - 1;
    let preceding_years = 365 * y + y / 4 - y / 100 + y / 400;
    let month_start =
        [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][usize::from(day.month) - 1];
    let leap = day.year.is_multiple_of(4)
        && (!day.year.is_multiple_of(100) || day.year.is_multiple_of(400));
    preceding_years + month_start + i64::from(day.month > 2 && leap) + i64::from(day.day) - 1
}

fn is_article(value: &Value) -> bool {
    let types = &value["@type"];
    std::iter::once(types)
        .chain(types.as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .any(|kind| {
            let name = kind
                .strip_prefix("https://schema.org/")
                .or_else(|| kind.strip_prefix("http://schema.org/"))
                .unwrap_or(kind);
            matches!(
                name,
                "Article" | "NewsArticle" | "BlogPosting" | "TechArticle"
            )
        })
}

fn matches_page(article: &Value, url: &Url) -> bool {
    let mut matched = false;
    for key in ["mainEntityOfPage", "url"] {
        if let Some(value) = article.get(key) {
            let target = value.as_str().or_else(|| value["@id"].as_str());
            if !target
                .and_then(|s| Url::parse(s).ok())
                .is_some_and(|mut u| {
                    u.set_fragment(None);
                    u == *url
                })
            {
                return false;
            }
            matched = true;
        }
    }
    matched
}

fn article_date(value: &Value, url: &Url, found: &mut Option<Date>) -> Option<()> {
    if let Some(items) = value.as_array() {
        for item in items {
            article_date(item, url, found)?;
        }
    } else if let Some(object) = value.as_object() {
        if is_article(value) {
            if found.is_some() || !matches_page(value, url) {
                return None;
            }
            let published = date(value["datePublished"].as_str()?)?;
            if date(value["dateModified"].as_str()?)? != published {
                return None;
            }
            *found = Some(published);
        }
        for (key, child) in object {
            if key != "@context" && (child.is_array() || child.is_object()) {
                article_date(child, url, found)?;
            }
        }
    }
    Some(())
}

fn hidden(el: ElementRef<'_>) -> bool {
    el.attr("hidden").is_some()
        || el
            .attr("aria-hidden")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        || matches!(
            el.value().name(),
            "script" | "style" | "noscript" | "template" | "svg" | "title"
        )
}

fn publication(url: &Url, html: &Html) -> Option<Date> {
    static SIGNALS: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse("script[type], meta[property], time[datetime]")
            .expect("valid publication selector")
    });
    let mut article = None;
    let mut og = None;
    let mut visible = None;
    for el in html.select(&SIGNALS) {
        if el
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|a| matches!(a.value().name(), "template" | "noscript"))
        {
            continue;
        }
        match el.value().name() {
            "script"
                if el
                    .attr("type")?
                    .split(';')
                    .next()?
                    .trim()
                    .eq_ignore_ascii_case("application/ld+json") =>
            {
                let value = serde_json::from_str(&el.text().collect::<String>()).ok()?;
                article_date(&value, url, &mut article)?;
            }
            "meta"
                if el
                    .attr("property")?
                    .trim()
                    .eq_ignore_ascii_case("article:published_time") =>
            {
                if og.is_some() {
                    return None;
                }
                og = Some(date(el.attr("content")?)?);
            }
            "time"
                if el.descendants().any(|node| {
                    node.value().as_text().is_some_and(|s| !s.trim().is_empty())
                        && !node.ancestors().filter_map(ElementRef::wrap).any(hidden)
                }) =>
            {
                if visible.is_some() {
                    return None;
                }
                visible = Some(date(el.attr("datetime")?)?);
            }
            _ => {}
        }
    }
    let published = article?;
    (og? == published && visible? == published).then_some(published)
}

pub fn analyze(url: &Url, html: &Html, lastmod: &str, options: &Options) -> Vec<Finding> {
    let Some(modified) = date(lastmod) else {
        return vec![];
    };
    let Some(published) = publication(url, html) else {
        return vec![];
    };
    let grace = options
        .get(ID)
        .and_then(|t| t.get("grace_days"))
        .and_then(toml::Value::as_integer)
        .filter(|&n| n >= 0)
        .unwrap_or(1);
    let gap = ordinal(published) - ordinal(modified);
    if gap <= grace {
        return vec![];
    }
    vec![Finding::new(
        url,
        ID,
        format!("sitemap lastmod {modified}, publication {published}, gap {gap} days"),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"<head>
        <meta property="article:published_time" content="2024-03-01T00:30:00+02:00">
        <script type="application/ld+json">
        {"@context":"https://schema.org","@graph":[
            {"@type":"WebPage"},
            {"@type":["CreativeWork","BlogPosting"],
             "mainEntityOfPage":{"@id":"https://example.org/post#webpage"},
             "datePublished":"2024-03-01T00:30:00.123+02:00",
             "dateModified":"2024-03-01"}
        ]}</script></head>
        <body><time datetime="2024-03-01">March 1</time>"#;

    fn run(html: &str, lastmod: &str, grace: Option<i64>) -> Vec<Finding> {
        let mut options = Options::new();
        if let Some(days) = grace {
            options.insert(
                ID.into(),
                toml::Table::from_iter([("grace_days".into(), days.into())]),
            );
        }
        analyze(
            &Url::parse("https://example.org/post").unwrap(),
            &Html::parse_document(html),
            lastmod,
            &options,
        )
    }

    #[test]
    fn compares_written_calendar_dates_across_leap_day() {
        let issues = run(HTML, "2024-02-28T23:30:00-05:00", None);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].rule, ID);
        assert_eq!(issues[0].url, "https://example.org/post");
        assert!(issues[0].severity.is_empty());
        assert!(issues[0].evidence.contains("2024-02-28"));
        assert!(issues[0].evidence.contains("2024-03-01"));
        assert!(issues[0].evidence.contains("2 days"));
        assert!(run(HTML, "2024-02-29", None).is_empty());
        assert_eq!(run(HTML, "2024-02-29", Some(0)).len(), 1);
        assert!(run(HTML, "2024-02-28", Some(2)).is_empty());
        assert!(run(HTML, "2024-03-01", Some(0)).is_empty());
        assert!(run(HTML, "2024-05-12", Some(0)).is_empty());
    }

    #[test]
    fn rejects_invalid_dates_and_incomplete_timestamps() {
        for raw in [
            "",
            "0000-01-01",
            "1900-02-29",
            "2023-02-29",
            "2023-04-31",
            "2023-13-01",
            "2023-01-01junk",
            "2023-01-01T24:00:00Z",
            "2023-01-01T10:60:00Z",
            "2023-01-01T10:00:60Z",
            "2023-01-01T00:00:00+14:01",
            "2023-01-01T00:00:00+01:60",
            "2023-01-01T01:00:00Zjunk",
            "2023-01-01T01:00:00z",
            "2023-01-01t01:00:00Z",
            "2023-01-01T01:00:00",
            "2023-01-01 01:00:00Z",
            "2023-01-01T",
            "2023-01-01日",
            "11:00:00",
        ] {
            assert!(date(raw).is_none(), "{raw}");
        }
        assert_eq!(
            ordinal(date("2000-03-01").unwrap()) - ordinal(date("2000-02-28").unwrap()),
            2
        );
        assert_eq!(
            ordinal(date("1900-03-01").unwrap()) - ordinal(date("1900-02-28").unwrap()),
            1
        );
        assert_eq!(
            ordinal(date("2025-01-01").unwrap()) - ordinal(date("2024-12-31").unwrap()),
            1
        );
    }

    #[test]
    fn skips_ambiguous_or_unconfirmed_publication() {
        for html in [
            HTML.replace("dateModified", "other"),
            HTML.replace("datePublished", "other"),
            HTML.replace("article:published_time", "article:modified_time"),
            HTML.replace("2024-03-01T00:30:00+02:00", "2024-02-29"),
            HTML.replace("2024-03-01T00:30:00.123+02:00", "2024-02-30"),
            HTML.replace(
                r#""dateModified":"2024-03-01""#,
                r#""dateModified":"2024-03-02""#,
            ),
            HTML.replace("https://example.org/post", "https://example.org/other"),
            HTML.replace("mainEntityOfPage", "other"),
            HTML.replace("BlogPosting", "Product"),
            HTML.replace("<time ", "<time hidden "),
            HTML.replace("March 1", ""),
            HTML.replace("March 1", "<svg><title>Icon</title></svg>"),
            HTML.replace("March 1", "<span aria-hidden='true'>Date</span>"),
            HTML.replace(
                r#""@type":"WebPage""#,
                r#""@type":"WebPage","mainEntity":{"@type":"Article"}"#,
            ),
            HTML.replace("datetime=\"2024-03-01\"", "datetime=\"2024-03-02\""),
            format!(r#"{HTML}<time datetime="2024-03-01">Another date</time>"#),
            format!(r#"{HTML}<meta property="article:published_time" content="2024-03-01">"#),
            format!(
                r#"{HTML}<script type="application/ld+json">{{"@type":"Article","url":"https://example.org/post","datePublished":"2024-03-01","dateModified":"2024-03-01"}}</script>"#
            ),
        ] {
            assert!(run(&html, "2024-01-01", None).is_empty(), "{html}");
        }
    }

    #[test]
    fn accepts_a_single_article_and_ignores_hidden_dates() {
        let html = r#"<meta property="article:published_time" content="2032-01-01">
        <script type="application/ld+json">{"@type":"https://schema.org/NewsArticle","url":"https://example.org/post","datePublished":"2032-01-01","dateModified":"2032-01-01T10:15:00Z"}</script>
        <div hidden><time datetime="2031-01-01">Old</time></div>
        <template><time datetime="2033-01-01">Future</time></template>
        <time datetime="2032-01-01"><span>Jan 1</span></time>"#;
        assert_eq!(run(html, "2031-12-30", None).len(), 1);
        let direct = html.replace(
            r#""url":"https://example.org/post""#,
            r#""mainEntityOfPage":"https://example.org/post""#,
        );
        assert_eq!(run(&direct, "2031-12-30", None).len(), 1);
        assert!(run(html, "2031-02-29", None).is_empty());
    }
}
