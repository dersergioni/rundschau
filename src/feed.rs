//! Turns the bytes of a feed into entries.

use feed_rs::model::{self, FeedType, Link, LinkTarget};
use mediatype::MediaTypeBuf;
use reqwest::Url;
use std::cmp::Reverse;

use crate::text::{Markup, NAME_CHARS, first_picture, plain};

const HEADLINE_CHARS: usize = 300;
const DESCRIPTION_CHARS: usize = 300;
/// A longer link is not kept, and an entry with a longer id is not taken.
const ADDRESS_BYTES: usize = 2048;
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
        // feed-rs would give an entry without id, link and title a random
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
        .map_err(|e| format!("not a feed: {e}"))?;

    // Atom and JSON Feed say of each text whether it is HTML. RSS does not,
    // and there a description is HTML by custom.
    let typed = matches!(parsed.feed_type, FeedType::Atom | FeedType::JSON);
    // Most feeds list the newest entry first, and some the oldest. An entry
    // without a time keeps its place among its neighbours.
    let mut last = i64::MAX;
    let mut entries: Vec<(i64, model::Entry)> = parsed
        .entries
        .into_iter()
        .map(|e| {
            last = time(&e).unwrap_or(last);
            (last, e)
        })
        .collect();
    entries.sort_by_key(|(time, _)| Reverse(*time));
    Ok(Feed {
        title: parsed
            .title
            .map(|t| plain(&t.content, markup(&t.content_type)))
            .filter(|t| !t.is_empty())
            .map_or_else(|| cut(feed_url, TITLE_CHARS), |t| cut(&t, TITLE_CHARS)),
        site_url: article_link(&parsed.links),
        entries: entries
            .into_iter()
            .take(ENTRIES)
            .filter_map(|(_, e)| entry(e, typed, feed_url))
            .collect(),
    })
}

fn entry(e: model::Entry, typed: bool, feed_url: &str) -> Option<Entry> {
    let link = article_link(&e.links);
    let published_at = time(&e);
    let picture = picture(&e, typed, link.as_deref().unwrap_or(feed_url));
    let description = e
        .summary
        .map(|t| (t.content, t.content_type))
        .or_else(|| e.content.and_then(|c| Some((c.body?, c.content_type))))
        .map(|(text, kind)| plain(&text, if typed { markup(&kind) } else { Markup::Html }))
        .unwrap_or_default();
    let headline = e
        .title
        .map(|t| plain(&t.content, markup(&t.content_type)))
        .filter(|t| !t.is_empty())
        .or_else(|| (!description.is_empty()).then(|| cut(&description, HEADLINE_FROM_DESCRIPTION)))
        .or_else(|| link.clone())?;
    let id_in_feed = if e.id.is_empty() {
        cut(&description, DESCRIPTION_CHARS)
    } else {
        e.id
    };
    if id_in_feed.is_empty() || id_in_feed.len() > ADDRESS_BYTES {
        return None;
    }
    // A blog names the comments under its article. A discussion is one that
    // goes on elsewhere, and there the feed puts in the place of a
    // description what is about the discussion.
    let discussion_link = e
        .links
        .iter()
        .filter(|l| l.target == Some(LinkTarget::Comments))
        .find_map(|l| web_link(&l.href))
        .filter(|d| !link.as_deref().is_some_and(|link| same_page(link, d)));
    let description = match discussion_link {
        Some(_) => String::new(),
        None => cut(&description, DESCRIPTION_CHARS),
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

/// The picture of an entry: the widest media file that is a picture, else
/// the widest thumbnail, else an enclosed picture, else the first picture in
/// the text. An address in the text may be written from `page` on.
fn picture(e: &model::Entry, typed: bool, page: &str) -> Option<String> {
    let files = e.media.iter().flat_map(|m| &m.content).filter(|c| {
        let named = c.url.as_ref().is_some_and(|url| {
            let path = url.path().to_ascii_lowercase();
            [".jpg", ".jpeg", ".png", ".webp", ".gif"]
                .iter()
                .any(|ending| path.ends_with(ending))
        });
        match &c.content_type {
            Some(kind) => kind.ty().as_str() == "image",
            None => named,
        }
    });
    let file = files
        .max_by_key(|c| c.width)
        .and_then(|c| web_link(c.url.as_ref()?.as_str()));
    let thumbnail = || {
        let thumbnails = e.media.iter().flat_map(|m| &m.thumbnails);
        web_link(&thumbnails.max_by_key(|t| t.image.width)?.image.uri)
    };
    let enclosed = || {
        let pictures = e.links.iter().filter(|l| {
            l.rel.as_deref() == Some("enclosure")
                && l.media_type
                    .as_deref()
                    .is_some_and(|kind| kind.starts_with("image/"))
        });
        pictures.map(|l| web_link(&l.href)).next()?
    };
    let in_text = || {
        let html = |text: &str, kind: &MediaTypeBuf| {
            (!typed || markup(kind) == Markup::Html).then(|| first_picture(text))?
        };
        let written = e
            .content
            .as_ref()
            .and_then(|c| html(c.body.as_deref()?, &c.content_type))
            .or_else(|| {
                e.summary
                    .as_ref()
                    .and_then(|t| html(&t.content, &t.content_type))
            })?;
        web_link(Url::parse(page).ok()?.join(&written).ok()?.as_str())
    };
    file.or_else(thumbnail).or_else(enclosed).or_else(in_text)
}

/// The time of publication. Sites write year 1 for "no date", and a time
/// before 1970 counts as none.
fn time(e: &model::Entry) -> Option<i64> {
    let at = e.published.as_ref().or(e.updated.as_ref())?;
    Some(at.timestamp().as_second()).filter(|&t| t > 0)
}

fn markup(kind: &MediaTypeBuf) -> Markup {
    if kind.subty().as_str().contains("html") {
        Markup::Html
    } else {
        Markup::Text
    }
}

/// The link to the page itself, as opposed to comments, enclosures and the feed.
fn article_link(links: &[Link]) -> Option<String> {
    let pages = || links.iter().filter(|l| l.target.is_none());
    pages()
        .filter(|l| l.rel.as_deref().is_none_or(|rel| rel == "alternate"))
        .chain(pages())
        .find_map(|l| web_link(&l.href))
        .map(untracked)
}

/// The address of an article without the `utm_` marks by which a site counts
/// where its readers come from. Two feeds of one site that mark an article
/// differently then give it one address.
fn untracked(link: String) -> String {
    let Ok(mut url) = Url::parse(&link) else {
        return link;
    };
    let tracking = |name: &str| name.starts_with("utm_");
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

/// Feed content is untrusted: only `http` and `https` links are kept.
pub fn web_link(href: &str) -> Option<String> {
    let url = Url::parse(href.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.as_str().len() <= ADDRESS_BYTES)
        .then(|| url.into())
}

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
    fn cut_keeps_whole_characters() {
        assert_eq!(cut("привет мир", 6), "привет…");
        assert_eq!(cut("short", 10), "short");
    }

    #[test]
    fn only_web_links_are_kept() {
        assert_eq!(
            web_link(" https://example.org/a "),
            Some("https://example.org/a".into())
        );
        assert_eq!(web_link("javascript:alert(1)"), None);
        assert_eq!(web_link("/relative"), None);
        assert_eq!(
            web_link(&format!(
                "https://example.org/{}",
                "a".repeat(ADDRESS_BYTES)
            )),
            None
        );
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
                 <comments>{comments}</comments><description>About it</description></item>"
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
        let found: Vec<(Option<&str>, &str)> = feed
            .entries
            .iter()
            .map(|e| (e.discussion_link.as_deref(), e.description.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (None, "About it"),
                (None, "About it"),
                (Some("https://example.org/item?id=2"), ""),
                (None, "About it"),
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
