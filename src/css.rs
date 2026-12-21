use crate::Link;
use cssparser::{Parser, ParserInput, Token};
use percent_encoding::percent_decode_str;
use scraper::{ElementRef, Html};
use std::collections::{HashMap, HashSet};
use url::{Position, Url};

/// Find CSS resources in style sheets, inline styles and SVG presentation attributes.
pub fn extract(url: &Url, html: &Html) -> Vec<Link> {
    let mut links = Vec::new();
    let mut local_ids = HashMap::new();
    for element in html.tree.root().descendants().filter_map(ElementRef::wrap) {
        let before = links.len();
        let svg = element.value().name.ns.as_ref() == "http://www.w3.org/2000/svg";
        for (name, value) in element.value().attrs() {
            if name == "style" || (svg && presentation_url(name)) {
                collect(url, value, Context::Values, &mut links);
            }
        }
        if element.value().name() == "style"
            && element.attr("type").is_none_or(|mime| {
                let mime = mime.trim();
                mime.is_empty() || mime.eq_ignore_ascii_case("text/css")
            })
        {
            collect(
                url,
                &element.text().collect::<String>(),
                Context::Sheet,
                &mut links,
            );
        }
        if links.len() == before {
            continue;
        }
        if let Some(scope) = template(element) {
            if !scope
                .attr("shadowrootmode")
                .is_some_and(|s| s.eq_ignore_ascii_case("open") || s.eq_ignore_ascii_case("closed"))
            {
                links.truncate(before);
                continue;
            }
            let ids = local_ids.entry(scope.id()).or_insert_with(|| {
                scope
                    .descendants()
                    .filter_map(ElementRef::wrap)
                    .filter(|el| el.attr("id").is_some() && template(*el) == Some(scope))
                    .filter_map(|el| el.attr("id"))
                    .collect::<HashSet<_>>()
            });
            links
                .extract_if(before.., |link| {
                    let target = &link.url;
                    target[..Position::AfterQuery] == url[..Position::AfterQuery]
                        && target
                            .fragment()
                            .and_then(|f| percent_decode_str(f).decode_utf8().ok())
                            .is_some_and(|id| ids.contains(id.as_ref()))
                })
                .for_each(drop);
        }
    }
    links
}

fn template(element: ElementRef<'_>) -> Option<ElementRef<'_>> {
    element
        .ancestors()
        .filter_map(ElementRef::wrap)
        .find(|e| e.value().name() == "template")
}

fn presentation_url(name: &str) -> bool {
    matches!(
        name,
        "fill"
            | "stroke"
            | "clip-path"
            | "mask"
            | "filter"
            | "cursor"
            | "marker"
            | "marker-start"
            | "marker-mid"
            | "marker-end"
            | "color-profile"
    )
}

/// Resolve CSS URLs and imports against the stylesheet's own URL.
pub fn stylesheet(url: &Url, body: &str) -> Vec<Link> {
    let mut links = Vec::new();
    collect(url, body, Context::Sheet, &mut links);
    links
}

#[derive(Clone, Copy, PartialEq)]
enum Context {
    Sheet,
    Values,
    ImageSet,
}

fn collect(base: &Url, css: &str, context: Context, links: &mut Vec<Link>) {
    let mut input = ParserInput::new(css);
    visit(base, &mut Parser::new(&mut input), context, 0, links);
}

fn visit(
    base: &Url,
    parser: &mut Parser<'_, '_>,
    context: Context,
    depth: usize,
    links: &mut Vec<Link>,
) {
    let mut first = true;
    while let Ok(token) = parser.next() {
        let starts_image = context == Context::ImageSet && first;
        first = matches!(token, Token::Comma);
        let value = match token {
            Token::QuotedString(value) if starts_image => value.clone(),
            Token::UnquotedUrl(value) => value.clone(),
            Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                let Ok(value) =
                    parser.parse_nested_block::<_, _, ()>(|p| Ok(p.expect_string_cloned()?))
                else {
                    continue;
                };
                value
            }
            Token::AtKeyword(name)
                if context == Context::Sheet && name.eq_ignore_ascii_case("namespace") =>
            {
                // Namespace URIs identify vocabularies and require no fetch.
                while let Ok(token) = parser.next() {
                    if matches!(token, Token::Semicolon) {
                        break;
                    }
                }
                continue;
            }
            Token::AtKeyword(name)
                if context == Context::Sheet && name.eq_ignore_ascii_case("import") =>
            {
                let Ok(value) = parser.expect_url_or_string() else {
                    continue;
                };
                value
            }
            Token::Function(_)
            | Token::CurlyBracketBlock
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock => {
                // Let cssparser skip extremely deep blocks without growing the call stack.
                if depth < 128 {
                    let nested = match token {
                        Token::Function(name)
                            if name.eq_ignore_ascii_case("image-set")
                                || name.eq_ignore_ascii_case("-webkit-image-set") =>
                        {
                            Context::ImageSet
                        }
                        _ => Context::Values,
                    };
                    let _ = parser.parse_nested_block::<_, _, ()>(|inner| {
                        visit(base, inner, nested, depth + 1, links);
                        Ok(())
                    });
                }
                continue;
            }
            _ => continue,
        };
        if !value.trim_ascii().is_empty()
            && let Ok(url) = base.join(&value)
            && matches!(url.scheme(), "http" | "https" | "file")
        {
            links.push(Link {
                url,
                kind: "css".into(),
                text: String::new(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn destinations(links: &[Link]) -> Vec<&str> {
        assert!(links.iter().all(|link| link.kind == "css"));
        links.iter().map(|link| link.url.as_str()).collect()
    }

    #[test]
    fn svg_references_resolve_only_inside_their_own_shadow_root() {
        let url = Url::parse("https://example.org/").unwrap();
        let html = Html::parse_document(
            r#"<div><template shadowrootmode="open"><svg><defs><marker id="end"/></defs><path marker-end="url(#end)" fill="url(#absent)"/></svg></template></div>
        <section><template shadowrootmode="closed"><svg><path marker-end="url(#end)"/></svg></template></section>
        <template><img style="background:url(inactive.png)"></template>"#,
        );
        assert_eq!(
            destinations(&extract(&url, &html)),
            ["https://example.org/#absent", "https://example.org/#end"]
        );
    }

    #[test]
    fn shadow_ids_match_once_decoded_fragments_only_in_the_same_document() {
        let url = Url::parse("https://example.org/").unwrap();
        let html = Html::parse_document(
            r#"<div><template shadowrootmode="open"><svg>
                <g id="café" fill="url(#caf%C3%A9)"/>
                <path fill="url(#caf%25C3%25A9)"/>
                <path fill="url(other.svg#caf%C3%A9)"/>
            </svg></template></div>"#,
        );
        assert_eq!(
            destinations(&extract(&url, &html)),
            [
                "https://example.org/#caf%25C3%25A9",
                "https://example.org/other.svg#caf%C3%A9",
            ]
        );
    }

    #[test]
    fn resolves_inline_and_svg_fragments() {
        let url = Url::parse("https://example.org/docs/page?q=1#old").unwrap();
        let html = Html::parse_document(
            r##"
            <style type="text/css">.logo { background: URL( '../icons.svg#logo' ) }</style>
            <div style="filter: url(&quot;#blur&quot;) url(#second)"></div>
            <svg>
                <style>g { stroke: url(#paint) }</style>
                <g fill="url(#grad) red"><path marker-end="url('marks.svg#end')" /></g>
                <rect clip-path="url(#cut)" />
            </svg>
        "##,
        );
        assert_eq!(
            destinations(&extract(&url, &html)),
            [
                "https://example.org/icons.svg#logo",
                "https://example.org/docs/page?q=1#blur",
                "https://example.org/docs/page?q=1#second",
                "https://example.org/docs/page?q=1#paint",
                "https://example.org/docs/page?q=1#grad",
                "https://example.org/docs/marks.svg#end",
                "https://example.org/docs/page?q=1#cut",
            ]
        );
    }

    #[test]
    fn ignores_examples_scripts_strings_and_comments() {
        let url = Url::parse("https://example.org/").unwrap();
        let html = Html::parse_document(
            r#"
            <script>const example = '<style>p { mask: url(fake) }</style>';</script>
            <pre><code>background: url(example)</code></pre>
            <style type="text/plain">url(other)</style>
            <div fill="url(no)" onclick="url(no)" data-style="url(no)"></div>
            <style>/* url(no) */ p::before { content: "url(no)" }</style>
            <svg><text data-note="url(no)">url(no)</text></svg>
        "#,
        );
        assert!(extract(&url, &html).is_empty());
    }

    #[test]
    fn distinguishes_image_candidates_from_namespace_and_descriptor_strings() {
        let url = Url::parse("https://example.org/css/main.css").unwrap();
        let css = r#"
            @namespace svg url(http://www.w3.org/2000/svg);
            svg|a { background: image-set("a.svg#first" type("image/svg+xml"), "b.png" 2x) }
        "#;
        assert_eq!(
            destinations(&stylesheet(&url, css)),
            [
                "https://example.org/css/a.svg#first",
                "https://example.org/css/b.png",
            ]
        );
    }

    #[test]
    fn resolves_imports_escapes_and_nested_functions_in_external_css() {
        let url = Url::parse("https://example.org/css/main.css?v=2").unwrap();
        let css = r#"
            @import "theme.css" screen;
            @import url(//cdn.example.org/base.css);
            @media screen {
                a { background: image-set(url("a(b).svg#icon") 1x, url(../b.svg\23 large) 2x) }
                b { filter: url(#fx); cursor: url(data:image/png,abc), auto }
                c { mask: url(bad token); fill: url(''); stroke: url(#ok) }
            }
        "#;
        assert_eq!(
            destinations(&stylesheet(&url, css)),
            [
                "https://example.org/css/theme.css",
                "https://cdn.example.org/base.css",
                "https://example.org/css/a(b).svg#icon",
                "https://example.org/b.svg#large",
                "https://example.org/css/main.css?v=2#fx",
                "https://example.org/css/main.css?v=2#ok",
            ]
        );
    }
}
