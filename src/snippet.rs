use crate::{Finding, Options, Page, Rule, Setting};
use url::Url;

pub const RULES: &[Rule] = &[
    Rule::new(
        "title.too-wide",
        "warn",
        "Estimated title width exceeds the snippet budget",
    )
    .settings(&[Setting::Integer("max_pixels")]),
    Rule::new(
        "description.too-wide",
        "warn",
        "Estimated description width exceeds the snippet budget",
    )
    .settings(&[Setting::Integer("max_pixels")]),
];

pub fn analyze(url: &Url, page: &Page, options: &Options) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (rule, text, size, default) in [
        (RULES[0], &page.title, 20, 561),
        (RULES[1], &page.description, 14, 985),
    ] {
        let limit = options
            .get(rule.id)
            .and_then(|table| table.get("max_pixels"))
            .and_then(toml::Value::as_integer)
            .filter(|&n| n >= 0)
            .unwrap_or(default);
        let pixels = estimate(text, size);
        if pixels > limit {
            findings.push(Finding::new(
                url,
                rule.id,
                format!("estimated {pixels} px exceeds {limit} px"),
            ));
        }
    }
    findings
}

fn estimate(text: &str, size: i64) -> i64 {
    let mut width = 0;
    for word in text.split_whitespace() {
        let word_width = word.chars().map(advance).sum::<i64>();
        if word_width == 0 {
            continue;
        }
        if width > 0 {
            width += 278;
        }
        width += word_width;
    }
    (width * size + 500) / 1000
}

// Approximate proportional sans-serif advances in thousandths of an em.
fn advance(c: char) -> i64 {
    match c {
        '\u{0300}'..='\u{036f}' | '\u{200b}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}' => 0,
        'i' | 'l' | 'j' | '\'' => 222,
        'f' | 't' | 'I' | '.' | ',' | ':' | ';' | '!' | '|' | '/' | '\\' => 278,
        'r' | '-' | '(' | ')' | '[' | ']' | '"' => 333,
        'c' | 'k' | 's' | 'v' | 'x' | 'y' | 'z' => 500,
        'w' | 'A' | 'B' | 'E' | 'K' | 'P' | 'S' | 'V' | 'X' | 'Y' | '&' => 667,
        'F' | 'T' | 'Z' => 611,
        'L' => 556,
        'G' | 'O' | 'Q' => 778,
        'M' | 'm' | '%' => 833,
        'W' | '@' => 944,
        'A'..='Z' => 722,
        '\u{2e80}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7af}'
        | '\u{ff01}'..='\u{ff60}'
        | '\u{1f300}'..='\u{1faff}'
        | '\u{20000}'..='\u{323af}' => 1000,
        _ => 556,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze_text(title: &str, description: &str, options: &Options) -> Vec<Finding> {
        let url = Url::parse("https://example.org/article").unwrap();
        let page = Page {
            title: title.into(),
            description: description.into(),
            ..Page::default()
        };
        analyze(&url, &page, options)
    }

    #[test]
    fn equal_length_strings_can_have_different_outcomes() {
        let options = Options::new();
        assert!(analyze_text(&"i".repeat(40), &"i".repeat(100), &options).is_empty());
        let findings = analyze_text(&"W".repeat(40), &"W".repeat(100), &options);
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].rule, "title.too-wide");
        assert_eq!(findings[1].rule, "description.too-wide");
        assert!(findings[0].evidence.contains("561 px"));
        assert!(findings[1].evidence.contains("985 px"));
        for finding in findings {
            assert_eq!(finding.url, "https://example.org/article");
            assert!(finding.severity.is_empty());
        }
    }

    #[test]
    fn independent_limits_allow_exact_fit() {
        let options = toml::from_str(
            r#"
            ["title.too-wide"]
            max_pixels = 20
            ["description.too-wide"]
            max_pixels = 13
        "#,
        )
        .unwrap();
        let findings = analyze_text("界", "界", &options);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "description.too-wide");
        assert!(findings[0].evidence.contains("14 px"));
        assert!(findings[0].evidence.contains("13 px"));
        let findings = analyze_text("界界", "", &options);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "title.too-wide");
    }

    #[test]
    fn invalid_limits_use_defaults() {
        let options = toml::from_str(
            r#"
            ["title.too-wide"]
            max_pixels = -1
            ["description.too-wide"]
            max_pixels = "10000"
        "#,
        )
        .unwrap();
        let findings = analyze_text("short", &"界".repeat(80), &options);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, "description.too-wide");
    }

    #[test]
    fn whitespace_and_combining_marks_do_not_inflate_width() {
        let options = toml::from_str(
            r#"["title.too-wide"]
            max_pixels = 0"#,
        )
        .unwrap();
        assert!(analyze_text(" \t\n", "", &options).is_empty());
        assert_eq!(analyze_text("i", "", &options).len(), 1);
        assert_eq!(estimate("  e\u{301} \t  x\n", 20), estimate("e x", 20));
        assert_eq!(estimate("a \u{200b} b \u{200b}", 20), estimate("a b", 20));
        assert_eq!(estimate("🌍", 14), 14);
    }
}
