//! What the server reads out of HTML: the text of a feed field as plain
//! text on one line, the first picture in the text of an entry, and the
//! picture and the feeds that a page names.

/// What counts as markup in a field.
#[derive(Clone, Copy, PartialEq)]
pub enum Markup {
    /// The field holds HTML, and every tag is markup.
    Html,
    /// The field holds text. Sites still put formatting tags into it, and
    /// only those are markup: in `vector<bool>` nothing is.
    Text,
}

/// Tags that format words inside a line. Any other tag ends a run of text.
const FORMATTING: [&str; 27] = [
    "a", "abbr", "b", "bdi", "bdo", "cite", "code", "del", "dfn", "em", "font", "i", "ins", "kbd",
    "mark", "q", "s", "samp", "small", "span", "strong", "sub", "sup", "time", "tt", "u", "var",
];

/// Elements whose content is not text of the page.
const UNSHOWN: [&str; 2] = ["script", "style"];

struct Tag<'a> {
    /// Empty for a comment, a declaration or a processing instruction.
    name: &'a str,
    closing: bool,
    /// The length of the tag in bytes, with its brackets.
    len: usize,
}

impl Tag<'_> {
    fn is(&self, names: &[&str]) -> bool {
        names.iter().any(|n| self.name.eq_ignore_ascii_case(n))
    }
}

/// Removes the markup, decodes the character references and puts the text on one line.
pub fn plain(input: &str, markup: Markup) -> String {
    let mut text = String::new();
    let mut rest = input;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(tag) = tag(rest, markup) else {
            // A "<" that opens no tag stays, as in "a < b".
            text.push('<');
            rest = &rest[1..];
            continue;
        };
        if !tag.is(&FORMATTING) {
            text.push(' ');
        }
        rest = &rest[tag.len..];
        if !tag.closing && tag.is(&UNSHOWN) {
            rest = after_closing(rest, tag.name);
        }
    }
    text.push_str(rest);
    html_escape::decode_html_entities(&text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A folder name or a source title is at most this long.
pub const NAME_CHARS: usize = 100;

/// A picture with a side under this many pixels is a sign, such as a smiley
/// or a counter, and not the picture of an entry.
pub const SIGN_PIXELS: u32 = 100;

/// The address of the first picture in `html` that is not a sign.
pub fn first_picture(html: &str) -> Option<String> {
    opening(html, "img").find_map(|img| {
        let sign = ["width", "height"].iter().any(|side| {
            attribute(img, side)
                .and_then(|px| px.parse::<u32>().ok())
                .is_some_and(|px| px < SIGN_PIXELS)
        });
        address(img, "src").filter(|_| !sign)
    })
}

/// The address of the picture that a page names for itself, for a site that
/// shows a link to it.
pub fn page_picture(html: &str) -> Option<String> {
    const NAMES: [&str; 5] = [
        "og:image",
        "og:image:url",
        "og:image:secure_url",
        "twitter:image",
        "twitter:image:src",
    ];
    opening(html, "meta").find_map(|meta| {
        let names_it = ["property", "name"]
            .iter()
            .filter_map(|key| attribute(meta, key))
            .any(|name| NAMES.iter().any(|n| name.trim().eq_ignore_ascii_case(n)));
        address(meta, "content").filter(|_| names_it)
    })
}

/// The addresses of the feeds that a page declares, as they are written
/// there and in their order.
pub fn declared_feeds(html: &str) -> Vec<String> {
    const KINDS: [&str; 4] = [
        "application/rss+xml",
        "application/atom+xml",
        "application/rdf+xml",
        "application/feed+json",
    ];
    let declares = |link: &str| {
        let alternate = attribute(link, "rel").is_some_and(|rel| {
            rel.split_ascii_whitespace()
                .any(|r| r.eq_ignore_ascii_case("alternate"))
        });
        // The kind without what may follow it, such as a charset.
        let kind = attribute(link, "type").and_then(|kind| kind.split(';').next());
        alternate
            && kind.is_some_and(|kind| KINDS.iter().any(|k| kind.trim().eq_ignore_ascii_case(k)))
    };
    opening(html, "link")
        .filter(|link| declares(link))
        .filter_map(|link| address(link, "href"))
        .collect()
}

/// The address that the attribute `name` of a tag holds, when it holds one.
fn address(tag: &str, name: &str) -> Option<String> {
    let written = html_escape::decode_html_entities(attribute(tag, name)?);
    Some(written.trim().to_string()).filter(|address| !address.is_empty())
}

/// The tags of `html` that open an element `name`, each as it is written.
/// What a script or a style sheet holds is no tag.
fn opening<'a>(html: &'a str, name: &'static str) -> impl Iterator<Item = &'a str> {
    let mut rest = html;
    std::iter::from_fn(move || {
        while let Some(open) = rest.find('<') {
            rest = &rest[open..];
            let Some(tag) = tag(rest, Markup::Html) else {
                rest = &rest[1..];
                continue;
            };
            let whole = &rest[..tag.len];
            rest = &rest[tag.len..];
            if tag.closing {
                continue;
            }
            if tag.is(&UNSHOWN) {
                rest = after_closing(rest, tag.name);
            }
            if tag.is(&[name]) {
                return Some(whole);
            }
        }
        None
    })
}

/// The value of the attribute `name` in a tag, as it is written there.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let between = |c: char| c.is_whitespace() || c == '/';
    // The name of the tag comes first.
    let mut rest = &tag[tag.find(between)?..];
    loop {
        rest = rest.trim_start_matches(between);
        let end = rest.find(|c: char| between(c) || c == '=' || c == '>')?;
        let found = &rest[..end];
        rest = rest[end..].trim_start();
        if found.is_empty() && !rest.starts_with('=') {
            // The end of the tag.
            return None;
        }
        let Some(after) = rest.strip_prefix('=') else {
            // An attribute without a value.
            continue;
        };
        let after = after.trim_start();
        let (value, len) = match after.chars().next()? {
            quote @ ('"' | '\'') => {
                let end = after[1..].find(quote)?;
                (&after[1..1 + end], end + 2)
            }
            _ => {
                let end = after
                    .find(|c: char| c.is_whitespace() || c == '>')
                    .unwrap_or(after.len());
                (&after[..end], end)
            }
        };
        if found.eq_ignore_ascii_case(name) {
            return Some(value);
        }
        rest = &after[len..];
    }
}

/// The tag that `html` starts with.
///
/// Every byte is looked at a bounded number of times, whatever the input: a
/// look ahead that finds no tag ends at the next "<", and one that runs to
/// the end of the input takes the whole rest.
fn tag(html: &str, markup: Markup) -> Option<Tag<'_>> {
    if markup == Markup::Html && html[1..].starts_with(['!', '?']) {
        // A comment, or a declaration. One that is never closed hides the rest, as in a browser.
        let (end, close) = if html.starts_with("<!--") {
            (html.find("-->"), 3)
        } else {
            (html.find('>'), 1)
        };
        return Some(Tag {
            name: "",
            closing: false,
            len: end.map_or(html.len(), |end| end + close),
        });
    }
    let closing = html[1..].starts_with('/');
    let name_from = 1 + usize::from(closing);
    // A name may have several parts, as in `o:p` and `amp-img`.
    let name_len = html[name_from..]
        .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | ':'))
        .unwrap_or(html.len() - name_from);
    let name = &html[name_from..name_from + name_len];
    // What ends in ":" begins an address, as in `<https://example.org>`.
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) || name.ends_with(':') {
        return None;
    }
    let after = &html[name_from + name_len..];
    let tag = |after_len| Tag {
        name,
        closing,
        len: name_from + name_len + after_len,
    };
    match markup {
        Markup::Html => {
            if !after.is_empty()
                && !after.starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>')
            {
                return None;
            }
            // A ">" inside a quoted attribute value does not end the tag,
            // and a quote opens a value only after "=". A tag that is never
            // closed hides the rest, as in a browser.
            let mut quote = None;
            let mut last = ' ';
            for (at, c) in after.char_indices() {
                match (quote, c) {
                    (None, '>') => return Some(tag(at + 1)),
                    (None, '"' | '\'') if last == '=' => quote = Some(c),
                    (Some(q), c) if c == q => quote = None,
                    _ => {}
                }
                if !c.is_whitespace() {
                    last = c;
                }
            }
            Some(tag(after.len()))
        }
        Markup::Text => {
            // In text only a formatting tag that is closed counts.
            if !FORMATTING.iter().any(|n| name.eq_ignore_ascii_case(n)) {
                return None;
            }
            match after.find(['<', '>'])? {
                end if after[end..].starts_with('>') => Some(tag(end + 1)),
                _ => None,
            }
        }
    }
}

/// What follows the closing tag of the element `name`, or nothing when it is never closed.
fn after_closing<'a>(html: &'a str, name: &str) -> &'a str {
    for (at, _) in html.match_indices("</") {
        let closes = html[at + 2..]
            .get(..name.len())
            .is_some_and(|n| n.eq_ignore_ascii_case(name));
        if closes {
            return html[at..].find('>').map_or("", |end| &html[at + end + 1..]);
        }
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::Markup::{Html, Text};
    use super::*;

    #[test]
    fn the_feeds_that_a_page_declares_are_found_in_their_order() {
        let page = r#"<html><head><title>A</title>
            <link rel="stylesheet" href="/a.css">
            <link rel="alternate" type="application/rss+xml" title="A" href="/feed?a=1&amp;b=2">
            <link href='https://example.org/atom.xml' type='application/atom+xml; charset=utf-8' rel='ALTERNATE home'>
            <link rel="alternate" type="application/json" href="/wp-json/wp/v2/posts/1">
            <link rel="alternate" hreflang="de" href="/de/">
            <link rel="alternate" type="application/feed+json" href=" ">
            <script>document.write('<link rel="alternate" type="application/rss+xml" href="/written">');</script>
            </head><body><link rel="alternate" type="application/feed+json" href="feed.json"></body></html>"#;
        assert_eq!(
            declared_feeds(page),
            ["/feed?a=1&b=2", "https://example.org/atom.xml", "feed.json"]
        );
        assert!(declared_feeds("<html><body>No feed here</body></html>").is_empty());
    }

    #[test]
    fn a_stray_quote_does_not_hide_what_follows_its_tag() {
        let page = r#"<meta name="description" content="The new 27" iMac in review">
            <meta property="og:image" content="/a.jpg">
            <link rel="alternate" type="application/rss+xml" href="/feed">"#;
        assert_eq!(page_picture(page).as_deref(), Some("/a.jpg"));
        assert_eq!(declared_feeds(page), ["/feed"]);
        assert_eq!(
            plain(r#"<a href="x"">link</a> and the rest"#, Html),
            "link and the rest"
        );
    }

    #[test]
    fn the_picture_that_a_page_names_is_found_in_its_head() {
        let page =
            |head: &str| format!("<!doctype html><html><head>{head}</head><body></body></html>");
        let found = |head: &str| page_picture(&page(head));
        let named = Some("https://example.org/a.jpg?w=1200&h=630".to_string());
        assert_eq!(
            found(
                r#"<title>A</title><meta property="og:image" content="https://example.org/a.jpg?w=1200&amp;h=630">"#
            ),
            named
        );
        // The attributes in the other order, the other name, and other quotes.
        assert_eq!(
            found("<meta content='https://example.org/a.jpg?w=1200&h=630' name='twitter:image' />"),
            named
        );
        assert_eq!(
            found(
                r#"<meta property="og:title" content="A"><meta property="OG:IMAGE" content=" /a.jpg ">"#
            ),
            Some("/a.jpg".to_string())
        );
        // What a script writes is no tag of the page, and an empty address is none.
        assert_eq!(
            found(r#"<script>var a = '<meta property="og:image" content="x">';</script>"#),
            None
        );
        assert_eq!(found(r#"<meta property="og:image" content="">"#), None);
        assert_eq!(
            found(r#"<meta property="og:image:width" content="1200">"#),
            None
        );
        // A page that is cut in the middle of a tag.
        assert_eq!(
            page_picture(r#"<head><meta property="og:image" content="https://exam"#),
            None
        );
    }

    #[test]
    fn the_first_picture_of_a_text_is_found_whatever_the_tags_hold() {
        let found = |html| first_picture(html);
        assert_eq!(
            found(r#"<p>a</p><img src="a.jpg">"#).as_deref(),
            Some("a.jpg")
        );
        assert_eq!(found("<IMG alt=x SRC=b.png>").as_deref(), Some("b.png"));
        assert_eq!(
            found("<img src='c.jpg?a=1&amp;b=2' />").as_deref(),
            Some("c.jpg?a=1&b=2")
        );
        assert_eq!(
            found(r#"<img width=1 src="pixel.gif"><img src="d.jpg" width="640">"#).as_deref(),
            Some("d.jpg")
        );
        assert_eq!(found(r#"<script><img src="e.jpg"></script>"#), None);
        for broken in [
            "<img>",
            "<img src>",
            "<img =>",
            "<img src=>",
            "<img src=\"",
            "<img / / >",
            "<img",
            "a < b",
        ] {
            assert_eq!(found(broken), None, "{broken}");
        }
    }

    #[test]
    fn html_loses_its_tags_and_keeps_its_words_together() {
        assert_eq!(
            plain("<p>Tom &amp; <b>Jerry</b></p>\n<p>again</p>", Html),
            "Tom & Jerry again"
        );
        assert_eq!(
            plain(
                "See the <a href=\"x\">post</a>, which is <em>good</em>. H<sub>2</sub>O",
                Html
            ),
            "See the post, which is good. H2O"
        );
        assert_eq!(plain("one<br/>two<img src=x>three", Html), "one two three");
    }

    #[test]
    fn a_tag_with_a_name_of_several_parts_is_a_tag() {
        assert_eq!(plain("Hello<o:p></o:p> world", Html), "Hello world");
        assert_eq!(
            plain("<lite-youtube videoid=\"x\"></lite-youtube>Watch", Html),
            "Watch"
        );
        // An address in brackets is none.
        assert_eq!(
            plain("See <https://example.org/a>", Html),
            "See <https://example.org/a>"
        );
        assert_eq!(plain("a<b, c", Html), "a<b, c");
    }

    #[test]
    fn html_shows_no_scripts_styles_or_comments() {
        assert_eq!(
            plain(
                "<style>p{color:red}</style><SCRIPT>var a = '<b>';</SCRIPT><!-- b --> Text",
                Html
            ),
            "Text"
        );
        assert_eq!(plain("Shown<script>never closed", Html), "Shown");
    }

    #[test]
    fn a_bracket_that_opens_no_tag_stays() {
        assert_eq!(plain("if a < b and b > c", Html), "if a < b and b > c");
        assert_eq!(plain("I <3 feeds", Html), "I <3 feeds");
        assert_eq!(
            plain("Apple&#8217;s &lt;b&gt; tag", Html),
            "Apple’s <b> tag"
        );
    }

    #[test]
    fn a_quoted_bracket_does_not_end_a_tag() {
        assert_eq!(plain("<a title=\"a > b\">link</a> text", Html), "link text");
    }

    #[test]
    fn text_keeps_what_only_looks_like_a_tag() {
        assert_eq!(
            plain("Why std::vector<bool> is odd", Text),
            "Why std::vector<bool> is odd"
        );
        assert_eq!(
            plain("Use <template> wisely", Text),
            "Use <template> wisely"
        );
        assert_eq!(
            plain("A <i>fine</i> post &amp; more", Text),
            "A fine post & more"
        );
    }

    #[test]
    fn a_tag_that_is_never_closed_hides_the_rest_of_html_and_stays_in_text() {
        assert_eq!(
            plain("Cut in the middle of <a href=\"https://exam", Html),
            "Cut in the middle of"
        );
        assert_eq!(plain("Before <!-- never closed", Html), "Before");
        assert_eq!(plain("Less <b than this", Text), "Less <b than this");
        assert_eq!(plain("Less <b than <i>this</i>", Text), "Less <b than this");
    }

    #[test]
    fn hostile_input_takes_linear_time() {
        let started = std::time::Instant::now();
        for (piece, markup) in [
            ("<a ", Html),
            ("<a ", Text),
            ("<a \"", Html),
            ("<!", Html),
            ("<!--", Html),
            ("<!--", Text),
            ("<script></script>", Html),
            ("<script>", Html),
            ("</", Html),
        ] {
            plain(&piece.repeat(2_000_000 / piece.len()), markup);
        }
        // Quadratic code needs minutes for one of these.
        assert!(started.elapsed().as_secs() < 20);
    }
}
