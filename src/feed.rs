//! Turns the bytes of a feed into entries.

use std::cmp::Reverse;

use feed_rs::model::{self, FeedType, Link, LinkTarget};
use mediatype::MediaTypeBuf;
use reqwest::Url;

use crate::NAME_CHARS;
use crate::http::{ADDRESS_BYTES, web_link, web_link_on};
use crate::text::{Markup, first_picture, plain};

const HEADLINE_CHARS: usize = 300;
const DESCRIPTION_CHARS: usize = 300;
/// This many entries of a feed are taken, the newest ones.
const ENTRIES: usize = 500;
/// A cut title of a feed with its "…" is a name of full length.
const TITLE_CHARS: usize = NAME_CHARS - 1;
/// An entry without a headline takes this much of its description for one.
const HEADLINE_FROM_DESCRIPTION: usize = 100;

pub struct Feed {
    /// The title of the feed, or its address when it has none.
    pub title: String,
    pub site_url: Option<String>,
    pub entries: Vec<Entry>,
}

pub struct Entry {
    /// The id inside the feed. When the feed gives none, the link and the
    /// headline together stand in, and the description when both are absent.
    pub id_in_feed: String,
    pub link: Option<String>,
    pub discussion_link: Option<String>,
    pub headline: String,
    pub description: String,
    /// The address of the picture that the feed gives with the entry.
    pub picture: Option<String>,
    pub published_at: Option<i64>,
}

/// Reads a feed that came from `feed_url`. It may write its links from that
/// address on.
pub fn parse(body: &[u8], feed_url: &str) -> Result<Feed, String> {
    let parsed = feed_rs::parser::Builder::new()
        .base_uri(Some(feed_url))
        // feed-rs would give an item without id, link and title a random
        // id, new at every parse. `entry` gives it one that stays.
        .id_generator(|links, title, uri| {
            let untitled = title.as_ref().is_none_or(|t| t.content.is_empty());
            if links.is_empty() && untitled {
                String::new()
            } else {
                feed_rs::parser::generate_id(links, title, uri)
            }
        })
        .build()
        .parse(body)
        .map_err(|_| "not a feed")?;

    // Atom and JSON Feed say of each text whether it is HTML, and RSS does not.
    let typed = matches!(parsed.feed_type, FeedType::Atom | FeedType::JSON);
    let one_text = all_have_one_text(&parsed.entries);
    // Most feeds list the newest item first, and some the oldest. An item
    // without a time is sorted by the last time before it, and as the sort
    // is stable, keeps its place among its neighbours.
    let mut items: Vec<(i64, model::Entry)> = Vec::new();
    let mut last = i64::MAX;
    for mut item in parsed.entries {
        if one_text {
            item.summary = None;
            item.content = None;
        }
        last = time(&item).unwrap_or(last);
        items.push((last, item));
    }
    items.sort_by_key(|(time, _)| Reverse(*time));

    let named = parsed.title.as_ref().map(plain_title).unwrap_or_default();
    let title = if named.is_empty() { feed_url } else { &named };
    Ok(Feed {
        title: cut(title, TITLE_CHARS),
        site_url: article_link(&parsed.links),
        entries: items
            .into_iter()
            .take(ENTRIES)
            .filter_map(|(_, item)| entry(item, typed, feed_url))
            .collect(),
    })
}

/// Whether all items of a feed have the same text. It is the text of none of
/// them then, or of one at most: cicero.de gives each of its articles the
/// text and the picture of the first one.
fn all_have_one_text(items: &[model::Entry]) -> bool {
    let same =
        |a: &model::Entry, b: &model::Entry| a.summary == b.summary && a.content == b.content;
    items.len() > 1 && items.windows(2).all(|pair| same(&pair[0], &pair[1]))
}

/// The entry that an item of the feed gives, or nothing when the item has
/// nothing to show or no id to keep.
fn entry(item: model::Entry, typed: bool, feed_url: &str) -> Option<Entry> {
    let link = article_link(&item.links);
    let published_at = time(&item);
    let picture = picture(&item, typed, link.as_deref().unwrap_or(feed_url));
    let description = description_text(&item, typed);
    let discussion_link = discussion_link(&item, link.as_deref());
    // An entry without a title takes the beginning of its description for
    // one, and without either its link.
    let title = item.title.as_ref().map(plain_title).unwrap_or_default();
    let headline = if !title.is_empty() {
        title
    } else if !description.is_empty() {
        cut(&description, HEADLINE_FROM_DESCRIPTION)
    } else if let Some(link) = &link {
        link.clone()
    } else {
        return None;
    };
    let id_in_feed = if item.id.is_empty() {
        cut(&description, DESCRIPTION_CHARS)
    } else {
        item.id
    };
    // An id is often the address of the article, and may be as long as one.
    if id_in_feed.is_empty() || id_in_feed.len() > ADDRESS_BYTES {
        return None;
    }
    // Where a discussion goes on elsewhere, the feed puts in the place of a
    // description what is about the discussion.
    let description = if discussion_link.is_some() {
        String::new()
    } else {
        cut(&description, DESCRIPTION_CHARS)
    };
    Some(Entry {
        id_in_feed,
        discussion_link,
        link,
        picture,
        published_at,
        headline: cut(&headline, HEADLINE_CHARS),
        description,
    })
}

/// The description of an item as plain text: its summary, else its content.
fn description_text(item: &model::Entry, typed: bool) -> String {
    if let Some(summary) = &item.summary {
        plain(&summary.content, body_markup(&summary.content_type, typed))
    } else if let Some(content) = &item.content
        && let Some(body) = &content.body
    {
        plain(body, body_markup(&content.content_type, typed))
    } else {
        String::new()
    }
}

/// The address where a discussion of the item goes on elsewhere. The
/// comments that a blog names under its own article are no such discussion.
fn discussion_link(item: &model::Entry, link: Option<&str>) -> Option<String> {
    let comments = item
        .links
        .iter()
        .filter(|l| l.target == Some(LinkTarget::Comments))
        .find_map(|l| web_link(&l.href))?;
    match link {
        Some(link) if same_page(link, &comments) => None,
        _ => Some(comments),
    }
}

/// A title as plain text.
fn plain_title(title: &model::Text) -> String {
    plain(&title.content, markup(&title.content_type))
}

/// The picture of an item: the widest media file that is a picture, else
/// the widest thumbnail, else an enclosed picture, else the first picture in
/// the text. An address in the text may be written from `page` on.
fn picture(item: &model::Entry, typed: bool, page: &str) -> Option<String> {
    media_file(item)
        .or_else(|| thumbnail(item))
        .or_else(|| enclosure(item))
        .or_else(|| picture_in_text(item, typed, page))
}

/// The widest media file of the item that is a picture.
fn media_file(item: &model::Entry) -> Option<String> {
    let files = item.media.iter().flat_map(|m| &m.content);
    let widest = files
        .filter(|file| is_picture_file(file))
        .max_by_key(|file| file.width)?;
    web_link(widest.url.as_ref()?.as_str())
}

/// Whether a media file is a picture, as its type says, or without a type
/// the ending of its address.
fn is_picture_file(file: &model::MediaContent) -> bool {
    match &file.content_type {
        Some(kind) => kind.ty().as_str() == "image",
        None => file.url.as_ref().is_some_and(|url| {
            let path = url.path().to_ascii_lowercase();
            [".jpg", ".jpeg", ".png", ".webp", ".gif"]
                .iter()
                .any(|ending| path.ends_with(ending))
        }),
    }
}

/// The widest thumbnail of the item.
fn thumbnail(item: &model::Entry) -> Option<String> {
    let thumbnails = item.media.iter().flat_map(|m| &m.thumbnails);
    let widest = thumbnails.max_by_key(|t| t.image.width)?;
    web_link(&widest.image.uri)
}

/// The first picture that the item encloses.
fn enclosure(item: &model::Entry) -> Option<String> {
    let enclosed = item.links.iter().find(|l| {
        l.rel.as_deref() == Some("enclosure")
            && l.media_type
                .as_deref()
                .is_some_and(|kind| kind.starts_with("image/"))
    })?;
    web_link(&enclosed.href)
}

/// The first picture in the text of the item: in its content, else in its
/// summary. Its address may be written from `page` on.
fn picture_in_text(item: &model::Entry, typed: bool, page: &str) -> Option<String> {
    let written = if let Some(content) = &item.content
        && let Some(body) = &content.body
        && let Some(written) = picture_in(body, &content.content_type, typed)
    {
        written
    } else if let Some(summary) = &item.summary
        && let Some(written) = picture_in(&summary.content, &summary.content_type, typed)
    {
        written
    } else {
        return None;
    };
    web_link_on(&Url::parse(page).ok()?, &written)
}

/// The address of the first picture in the summary or the content of an
/// item, as it is written there. Only HTML holds pictures.
fn picture_in(text: &str, kind: &MediaTypeBuf, typed: bool) -> Option<String> {
    if body_markup(kind, typed) == Markup::Html {
        first_picture(text)
    } else {
        None
    }
}

/// The time of publication. Sites write year 1 for "no date", and a time
/// before 1970 counts as none.
fn time(item: &model::Entry) -> Option<i64> {
    let at = item.published.as_ref().or(item.updated.as_ref())?;
    let seconds = at.timestamp().as_second();
    if seconds > 0 { Some(seconds) } else { None }
}

fn markup(kind: &MediaTypeBuf) -> Markup {
    if kind.subty().as_str().contains("html") {
        Markup::Html
    } else {
        Markup::Text
    }
}

/// What counts as markup in the summary or the content of an item. A typed
/// feed says it for each text, and in RSS such a text is HTML by custom.
fn body_markup(kind: &MediaTypeBuf, typed: bool) -> Markup {
    if typed { markup(kind) } else { Markup::Html }
}

/// The link to the page itself, as opposed to comments, enclosures and the
/// feed. A link that is marked as the alternate form of the entry, or not
/// marked at all, comes before the others.
fn article_link(links: &[Link]) -> Option<String> {
    let pages: Vec<&Link> = links.iter().filter(|l| l.target.is_none()).collect();
    let preferred = pages
        .iter()
        .filter(|l| l.rel.as_deref().is_none_or(|rel| rel == "alternate"));
    let link = preferred.chain(&pages).find_map(|l| web_link(&l.href))?;
    Some(untracked(link))
}

/// The address of an article without the `utm_` marks by which a site counts
/// where its readers come from. Two feeds of one site that mark an article
/// differently then give it one address.
fn untracked(link: String) -> String {
    let Ok(mut url) = Url::parse(&link) else {
        return link;
    };
    let tracking = |name: &str| name.starts_with("utm_");
    // An address without such marks stays as it is written: its query is
    // not written anew.
    if !url.query_pairs().any(|(name, _)| tracking(&name)) {
        return link;
    }
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| !tracking(name))
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    if kept.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(kept);
    }
    url.into()
}

/// Whether two addresses name one page: they are the same, the "#" part
/// aside, and aside a "?" part that only one of them has.
fn same_page(a: &str, b: &str) -> bool {
    let page = |address: &str| {
        let mut url = Url::parse(address).ok()?;
        url.set_fragment(None);
        Some(url)
    };
    let (Some(mut a), Some(mut b)) = (page(a), page(b)) else {
        return false;
    };
    if a.query().is_none() != b.query().is_none() {
        a.set_query(None);
        b.set_query(None);
    }
    a == b
}

/// `text` up to `chars` characters. A longer text is cut there and ends in
/// "…", which is one character more.
fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_article_keeps_its_address_without_the_marks_of_where_its_readers_come_from() {
        let habr =
            "https://habr.com/ru/articles/1/?utm_campaign=1&utm_source=habrahabr&utm_medium=rss";
        assert_eq!(untracked(habr.into()), "https://habr.com/ru/articles/1/");
        let kept = "https://example.org/item?id=1&utm_source=rss#top";
        assert_eq!(untracked(kept.into()), "https://example.org/item?id=1#top");
        let plain = "https://example.org/item?q=a+b";
        assert_eq!(untracked(plain.into()), plain);
    }

    fn rss(items: &str) -> Vec<u8> {
        format!(
            "<rss version=\"2.0\" xmlns:media=\"http://search.yahoo.com/mrss/\"><channel><title>Site</title><link>https://example.org/</link>{items}</channel></rss>"
        )
        .into_bytes()
    }

    #[test]
    fn a_long_title_of_a_feed_is_cut() {
        let long = "t".repeat(NAME_CHARS + 50);
        let feed = format!("<rss version=\"2.0\"><channel><title>{long}</title></channel></rss>");
        let title = parse(feed.as_bytes(), "https://example.org/feed")
            .unwrap()
            .title;
        assert_eq!(title.chars().count(), NAME_CHARS);

        let untitled = b"<rss version=\"2.0\"><channel></channel></rss>";
        let address = "https://example.org/feed";
        assert_eq!(parse(untitled, address).unwrap().title, address);
    }

    #[test]
    fn a_long_text_is_kept_once_however_many_items_it_holds_for() {
        let long = "t".repeat(100_000);
        let groups = "<media:group><media:thumbnail url=\"a\"/></media:group>".repeat(30);
        let body = rss(&format!(
            "<item><media:title>{long}</media:title><media:thumbnail url=\"b\"/>{groups}</item>"
        ));
        let read = feed_rs::parser::parse(&body[..]).unwrap();
        let media = &read.entries[0].media;
        assert_eq!(media.len(), 31);
        assert_eq!(media.iter().filter(|m| m.title.is_some()).count(), 1);

        let items = vec![r#"{"id":"a"}"#; 30].join(",");
        let body = format!(
            r#"{{"version":"https://jsonfeed.org/version/1.1","title":"t","authors":[{{"name":"{long}"}}],"items":[{items}]}}"#
        );
        let read = feed_rs::parser::parse(body.as_bytes()).unwrap();
        assert_eq!(read.authors.len(), 1);
        assert!(read.entries.iter().all(|e| e.authors.is_empty()));
    }

    #[test]
    fn cut_keeps_whole_characters() {
        assert_eq!(cut("привет мир", 6), "привет…");
        assert_eq!(cut("short", 10), "short");
    }

    #[test]
    fn rss_item_with_discussion() {
        let rss = br#"<rss version="2.0"><channel><title>Lobsters</title><link>https://lobste.rs/</link>
            <item><title>A &lt;i&gt;fine&lt;/i&gt; post</title><link>https://example.org/post</link>
            <guid>https://lobste.rs/s/abc</guid><comments>https://lobste.rs/s/abc/a_fine_post</comments>
            <pubDate>Mon, 07 Dec 2026 10:00:00 +0000</pubDate>
            <description>&lt;p&gt;Body &lt;a href="x"&gt;text&lt;/a&gt;, more&lt;/p&gt;</description></item>
            </channel></rss>"#;
        let feed = parse(rss, "https://lobste.rs/rss").unwrap();
        assert_eq!(feed.title, "Lobsters");
        let e = &feed.entries[0];
        assert_eq!(e.id_in_feed, "https://lobste.rs/s/abc");
        assert_eq!(e.headline, "A fine post");
        // What stands in the place of a description is about the discussion.
        assert_eq!(e.description, "");
        assert_eq!(e.link.as_deref(), Some("https://example.org/post"));
        assert_eq!(
            e.discussion_link.as_deref(),
            Some("https://lobste.rs/s/abc/a_fine_post")
        );
        assert_eq!(e.published_at, Some(1_796_637_600));
    }

    #[test]
    fn the_comments_under_an_article_are_no_discussion() {
        let item = |link: &str, comments: &str| {
            format!(
                "<item><title>t</title><link>{link}</link><guid>{link}</guid>
                 <comments>{comments}</comments><description>About {link}</description></item>"
            )
        };
        let rss = format!(
            r#"<rss version="2.0"><channel><title>Blog</title>{}{}{}{}</channel></rss>"#,
            item("https://example.org/a/", "https://example.org/a/#comments"),
            item(
                "https://example.org/b/?utm_source=rss",
                "https://example.org/b/#respond"
            ),
            item(
                "https://example.org/item?id=1",
                "https://example.org/item?id=2"
            ),
            item("https://example.org/d", "https://example.org/d"),
        );
        let feed = parse(rss.as_bytes(), "https://example.org/feed").unwrap();
        let found: Vec<(Option<&str>, bool)> = feed
            .entries
            .iter()
            .map(|e| (e.discussion_link.as_deref(), !e.description.is_empty()))
            .collect();
        assert_eq!(
            found,
            [
                (None, true),
                (None, true),
                (Some("https://example.org/item?id=2"), false),
                (None, true),
            ]
        );
    }

    #[test]
    fn atom_with_empty_and_oddly_typed_text() {
        let atom = br#"<feed xmlns="http://www.w3.org/2005/Atom"><title type="text">Blog</title>
            <subtitle type="text"></subtitle><id>https://example.org/feed</id>
            <entry><id>https://example.org/a</id><title type="text/plain">First</title>
            <link rel="alternate" href="https://example.org/a"/>
            <content type="html">&lt;p&gt;Body&lt;/p&gt;</content>
            <summary type="text"><![CDATA[]]></summary><updated>2026-12-07T10:00:00Z</updated></entry>
            </feed>"#;
        let feed = parse(atom, "https://example.org/feed").unwrap();
        assert_eq!(feed.title, "Blog");
        assert_eq!(feed.entries[0].headline, "First");
        assert_eq!(feed.entries[0].description, "Body");
    }

    #[test]
    fn a_headline_keeps_what_only_looks_like_a_tag() {
        let atom = br#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Blog</title>
            <entry><id>a</id><title type="text">Why std::vector&lt;bool&gt; is odd</title></entry>
            <entry><id>b</id><title type="html">Why &lt;b&gt;bold&lt;/b&gt; is html</title></entry>
            </feed>"#;
        let feed = parse(atom, "https://example.org/feed").unwrap();
        assert_eq!(feed.entries[0].headline, "Why std::vector<bool> is odd");
        assert_eq!(feed.entries[1].headline, "Why bold is html");

        let feed = parse(
            &rss("<item><guid>a</guid><title><![CDATA[Use <template> wisely]]></title></item>"),
            "https://example.org/feed",
        )
        .unwrap();
        assert_eq!(feed.entries[0].headline, "Use <template> wisely");
    }

    #[test]
    fn a_json_feed_says_which_text_is_html() {
        let json = br#"{"version":"https://jsonfeed.org/version/1.1","title":"Site","items":[
            {"id":"1","title":"a","content_text":"Include <vector> and <map>"},
            {"id":"2","title":"b","content_html":"<p>Include <code>vector</code></p>"}]}"#;
        let feed = parse(json, "https://example.org/feed.json").unwrap();
        assert_eq!(feed.entries[0].description, "Include <vector> and <map>");
        assert_eq!(feed.entries[1].description, "Include vector");
    }

    #[test]
    fn an_entry_without_an_id_gets_one_that_stays() {
        let body = rss(
            "<item><title>Titled</title><link>https://example.org/t</link></item>
             <item><description>Only a description</description></item>
             <item></item>",
        );
        let first = parse(&body, "https://example.org/feed").unwrap();
        let second = parse(&body, "https://example.org/feed").unwrap();
        let ids = |f: &Feed| {
            f.entries
                .iter()
                .map(|e| e.id_in_feed.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(first.entries.len(), 2);
        assert_eq!(ids(&first), ids(&second));
        assert_eq!(first.entries[1].id_in_feed, "Only a description");
        assert_eq!(first.entries[1].headline, "Only a description");
    }

    #[test]
    fn oversized_fields_are_cut_or_left_out() {
        let long = "x".repeat(5000);
        let body = rss(&format!(
            "<item><guid>ok</guid><title>{long}</title></item>
             <item><guid>{long}</guid><title>Too long an id</title></item>"
        ));
        let feed = parse(&body, "https://example.org/feed").unwrap();
        assert_eq!(feed.entries.len(), 1);
        assert_eq!(feed.entries[0].headline.chars().count(), HEADLINE_CHARS + 1);

        let many: String = (0..ENTRIES + 10)
            .map(|n| format!("<item><guid>{n}</guid><title>{n}</title></item>"))
            .collect();
        let feed = parse(&rss(&many), "https://example.org/feed").unwrap();
        assert_eq!(feed.entries.len(), ENTRIES);
    }

    #[test]
    fn escaped_brackets_in_atom_html_are_text() {
        let atom = br#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Blog</title>
            <entry><id>a</id><title type="html">Why std::vector&amp;lt;bool&amp;gt; is &lt;em&gt;odd&lt;/em&gt;</title>
            <content type="html">&lt;p&gt;Include &amp;lt;algorithm&amp;gt; first&lt;/p&gt;</content></entry>
            <entry><id>b</id><title type="xhtml"><div xmlns="http://www.w3.org/1999/xhtml">Why
            <code>Rc&lt;T&gt;</code> &amp; friends</div></title></entry>
            </feed>"#;
        let feed = parse(atom, "https://example.org/feed").unwrap();
        assert_eq!(feed.entries[0].headline, "Why std::vector<bool> is odd");
        assert_eq!(feed.entries[0].description, "Include <algorithm> first");
        assert_eq!(feed.entries[1].headline, "Why Rc<T> & friends");
    }

    #[test]
    fn the_newest_entries_are_taken_from_a_feed_that_lists_the_oldest_first() {
        let many: String = (0..ENTRIES + 20)
            .map(|n| {
                let date = format!("Mon, 01 Jan {} 10:00:00 +0000", 1990 + n);
                format!("<item><guid>{n}</guid><title>{n}</title><pubDate>{date}</pubDate></item>")
            })
            .collect();
        let feed = parse(&rss(&many), "https://example.org/feed").unwrap();
        assert_eq!(feed.entries.len(), ENTRIES);
        assert_eq!(feed.entries[0].id_in_feed, (ENTRIES + 19).to_string());
        assert_eq!(feed.entries[ENTRIES - 1].id_in_feed, "20");
    }

    #[test]
    fn a_feed_of_too_many_entries_gives_the_first_ones() {
        // Listed the oldest first, so the newest entry taken is the last one kept.
        let kept = feed_rs::parser::ENTRIES_KEPT;
        let clock = |n: usize| format!("{:02}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60);
        let items = (0..=kept).map(|n| {
            let at = format!("Sat, 01 Jan 2000 {} +0000", clock(n));
            format!("<item><guid>{n}</guid><title>{n}</title><pubDate>{at}</pubDate></item>")
        });
        let entries = (0..=kept).map(|n| {
            let at = format!("2000-01-01T{}Z", clock(n));
            format!("<entry><id>{n}</id><title>{n}</title><updated>{at}</updated></entry>")
        });
        let json_items: Vec<String> = (0..=kept)
            .map(|n| {
                let at = format!("2000-01-01T{}Z", clock(n));
                format!(r#"{{"id":"{n}","title":"{n}","date_published":"{at}"}}"#)
            })
            .collect();
        let feeds = [
            rss(&items.collect::<String>()),
            format!(
                r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Site</title>{}</feed>"#,
                entries.collect::<String>()
            )
            .into_bytes(),
            format!(
                r#"{{"version":"https://jsonfeed.org/version/1.1","title":"Site","items":[{}]}}"#,
                json_items.join(",")
            )
            .into_bytes(),
        ];
        for body in feeds {
            let feed = parse(&body, "https://example.org/feed").unwrap();
            assert_eq!(feed.entries[0].id_in_feed, (kept - 1).to_string());
        }
    }

    #[test]
    fn an_entry_without_a_time_keeps_its_place_and_year_one_is_no_time() {
        let body = rss(
            "<item><guid>c</guid><title>c</title><pubDate>Wed, 09 Dec 2026 10:00:00 +0000</pubDate></item>
             <item><guid>b</guid><title>b</title></item>
             <item><guid>a</guid><title>a</title><pubDate>Mon, 01 Jan 0001 00:00:00 +0000</pubDate></item>
             <item><guid>d</guid><title>d</title><pubDate>Thu, 10 Dec 2026 10:00:00 +0000</pubDate></item>",
        );
        let feed = parse(&body, "https://example.org/feed").unwrap();
        let ids: Vec<&str> = feed.entries.iter().map(|e| e.id_in_feed.as_str()).collect();
        assert_eq!(ids, ["d", "c", "b", "a"]);
        assert_eq!(feed.entries[3].published_at, None);
    }

    #[test]
    fn an_entry_takes_the_picture_that_its_feed_gives() {
        let body = rss(r#"<item><guid>media</guid><title>t</title>
                 <media:content url="https://example.org/small.jpg" width="140" medium="image"/>
                 <media:content url="https://example.org/wide.jpg" width="460" medium="image"/>
                 <media:content url="https://example.org/talk.mp3" type="audio/mpeg"/></item>
               <item><guid>thumbnail</guid><title>t</title>
                 <media:thumbnail url="https://example.org/thumb.png"/></item>
               <item><guid>enclosure</guid><title>t</title>
                 <enclosure url="https://example.org/enclosed" type="image/webp" length="1"/></item>
               <item><guid>text</guid><title>t</title><link>https://example.org/2026/story</link>
                 <description>&lt;img src="/smiley.png" width="16"&gt; Text
                   &lt;img alt='a &gt; b' src='../lead.jpg?w=1&amp;amp;h=2'&gt;</description></item>
               <item><guid>podcast</guid><title>t</title>
                 <enclosure url="https://example.org/talk.mp3" type="audio/mpeg" length="1"/></item>
               <item><guid>script</guid><title>t</title>
                 <description>javascript: &lt;img src="javascript:alert(1)"&gt;</description></item>"#);
        let feed = parse(&body, "https://example.org/feed").unwrap();
        let pictures: Vec<(&str, Option<&str>)> = feed
            .entries
            .iter()
            .map(|e| (e.id_in_feed.as_str(), e.picture.as_deref()))
            .collect();
        assert_eq!(
            pictures,
            [
                ("media", Some("https://example.org/wide.jpg")),
                ("thumbnail", Some("https://example.org/thumb.png")),
                ("enclosure", Some("https://example.org/enclosed")),
                ("text", Some("https://example.org/lead.jpg?w=1&h=2")),
                ("podcast", None),
                ("script", None),
            ]
        );
    }

    #[test]
    fn a_text_that_all_items_have_gives_none_of_them_a_description_or_a_picture() {
        let item = |id: &str, picture: &str| {
            format!(
                "<item><guid>{id}</guid><title>{id}</title>
                 <description>&lt;img src=\"https://example.org/{picture}.jpg\"&gt; About {picture}</description></item>"
            )
        };
        let read = |items: &[String]| {
            let feed = parse(&rss(&items.concat()), "https://example.org/feed").unwrap();
            let given = |e: Entry| (e.description, e.picture.is_some());
            feed.entries.into_iter().map(given).collect::<Vec<_>>()
        };
        let own = |picture: &str| (format!("About {picture}"), true);

        let none = (String::new(), false);
        assert_eq!(
            read(&[item("a", "a"), item("b", "a")]),
            [none.clone(), none]
        );
        assert_eq!(
            read(&[item("a", "a"), item("b", "a"), item("c", "c")]),
            [own("a"), own("a"), own("c")]
        );
        assert_eq!(read(&[item("a", "a")]), [own("a")]);
    }

    #[test]
    fn untitled_entries_without_links_stay_apart() {
        let body = rss(
            "<item><title> </title><description>First note</description></item>
             <item><title></title><description>Second note</description></item>",
        );
        let feed = parse(&body, "https://example.org/feed").unwrap();
        let ids: Vec<&str> = feed.entries.iter().map(|e| e.id_in_feed.as_str()).collect();
        assert_eq!(ids, ["First note", "Second note"]);
    }
}
