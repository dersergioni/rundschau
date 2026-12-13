//! OPML, the file in which feed readers pass on their sources.

use quick_xml::escape::escape;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

const NOT_OPML: &str = "the file is not OPML";

/// A folder with its sources. The sources outside folders are in a folder
/// without a name.
pub struct Folder {
    pub name: Option<String>,
    pub sources: Vec<Source>,
}

/// A source as a file lists it.
pub struct Source {
    pub title: String,
    pub feed_url: String,
    pub site_url: Option<String>,
    pub tags: Vec<String>,
}

/// The folders of a file in its order, the first of them without a name.
/// The readers have no folders in folders, so a source counts in the folder
/// that holds it at the top of the file.
pub fn read(text: &str) -> Result<Vec<Folder>, String> {
    let mut reader = Reader::from_str(text);
    let mut folders = vec![Folder {
        name: None,
        sources: Vec::new(),
    }];
    let mut root = None;
    // How deep the reading is among outlines, and the folder at the top
    // that it is in.
    let mut depth = 0;
    let mut top = 0;
    loop {
        let (e, opens) = match reader.read_event().map_err(|_| NOT_OPML)? {
            Event::Start(e) => (e, true),
            Event::Empty(e) => (e, false),
            Event::End(e) if e.local_name().as_ref() == "outline" => {
                depth -= 1;
                if depth == 0 {
                    top = 0;
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let name = e.local_name();
        let name = name.as_ref();
        if *root.get_or_insert(name == "opml") && name == "outline" {
            let text = || filled(&e, "text").or_else(|| filled(&e, "title"));
            if let Some(feed_url) = value(&e, "xmlUrl") {
                folders[top].sources.push(Source {
                    title: text().unwrap_or_default(),
                    feed_url,
                    site_url: filled(&e, "htmlUrl"),
                    tags: tags(&e),
                });
            } else if depth == 0 {
                folders.push(Folder {
                    name: text(),
                    sources: Vec::new(),
                });
                if opens {
                    top = folders.len() - 1;
                }
            }
            if opens {
                depth += 1;
            }
        }
    }
    match root {
        Some(true) => Ok(folders),
        _ => Err(NOT_OPML.into()),
    }
}

/// The value of an attribute, trimmed, when the element has it. One with a
/// sign that the file had to escape and did not, such as the "&" of an
/// address, counts as it is written.
fn value(e: &BytesStart, key: &str) -> Option<String> {
    let attribute = e.try_get_attribute(key).ok()??;
    let value = attribute.normalized_value(XmlVersion::Implicit1_0);
    let value = value.as_deref().unwrap_or(&attribute.value);
    Some(value.trim().to_string())
}

/// The same, when it is not empty.
fn filled(e: &BytesStart, key: &str) -> Option<String> {
    value(e, key).filter(|v| !v.is_empty())
}

/// The tags of a source. OPML lists them in its category attribute, apart
/// by commas, and a category may be a path such as "/Tech/News".
fn tags(e: &BytesStart) -> Vec<String> {
    let mut tags = Vec::new();
    for tag in value(e, "category").unwrap_or_default().split(',') {
        let tag = tag.trim().trim_matches('/').trim();
        if !tag.is_empty() && !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_string());
        }
    }
    tags
}

/// The file of the folders. A folder without a name gives its sources to
/// the top of the file.
pub fn write(folders: &[Folder]) -> String {
    let mut file = String::from(concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<opml version=\"2.0\">\n",
        "  <head><title>rundschau</title></head>\n",
        "  <body>\n",
    ));
    for folder in folders {
        let Some(name) = &folder.name else {
            folder
                .sources
                .iter()
                .for_each(|s| source(&mut file, "    ", s));
            continue;
        };
        let name = escape(name.as_str());
        if folder.sources.is_empty() {
            file += &format!("    <outline text=\"{name}\" title=\"{name}\"/>\n");
            continue;
        }
        file += &format!("    <outline text=\"{name}\" title=\"{name}\">\n");
        folder
            .sources
            .iter()
            .for_each(|s| source(&mut file, "      ", s));
        file += "    </outline>\n";
    }
    file + "  </body>\n</opml>\n"
}

fn source(file: &mut String, indent: &str, s: &Source) {
    let title = escape(s.title.as_str());
    let feed_url = escape(s.feed_url.as_str());
    *file += &format!(
        "{indent}<outline type=\"rss\" text=\"{title}\" title=\"{title}\" xmlUrl=\"{feed_url}\""
    );
    if let Some(site_url) = &s.site_url {
        *file += &format!(" htmlUrl=\"{}\"", escape(site_url.as_str()));
    }
    if !s.tags.is_empty() {
        *file += &format!(" category=\"{}\"", escape(s.tags.join(",").as_str()));
    }
    *file += "/>\n";
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder by its name, with the titles and addresses of its sources.
    type Listed<'a> = (Option<&'a str>, Vec<(&'a str, &'a str)>);

    fn listed(folders: &[Folder]) -> Vec<Listed<'_>> {
        let mut all = Vec::new();
        for f in folders {
            let sources = f.sources.iter();
            let sources = sources.map(|s| (s.title.as_str(), s.feed_url.as_str()));
            all.push((f.name.as_deref(), sources.collect()));
        }
        all
    }

    #[test]
    fn a_file_of_another_program_gives_its_folders_and_sources() {
        let file = r#"<?xml version="1.0" encoding="UTF-8"?>
            <opml version="1.0">
              <head><title>Subscriptions</title></head>
              <body>
                <outline text="Loose" type="rss" xmlUrl=" https://a.example/feed " htmlUrl="https://a.example/" category="/Tech/News, Video,,Video"/>
                <outline title="Tech &amp; Science">
                  <outline title="Only a title" xmlUrl="https://b.example/rss"/>
                  <outline text="Deeper">
                    <outline text="Nested" xmlUrl="https://c.example/atom.xml"/>
                  </outline>
                </outline>
                <outline text="Empty"/>
                <outline text="After" xmlUrl="https://d.example/feed"/>
                <outline text="No address" xmlUrl=""/>
              </body>
            </opml>"#;
        let folders = read(file).unwrap();
        assert_eq!(
            listed(&folders),
            [
                (
                    None,
                    vec![
                        ("Loose", "https://a.example/feed"),
                        ("After", "https://d.example/feed"),
                        ("No address", ""),
                    ]
                ),
                (
                    Some("Tech & Science"),
                    vec![
                        ("Only a title", "https://b.example/rss"),
                        ("Nested", "https://c.example/atom.xml"),
                    ]
                ),
                (Some("Empty"), vec![]),
            ]
        );
        assert_eq!(
            folders[0].sources[0].site_url.as_deref(),
            Some("https://a.example/")
        );
        assert_eq!(folders[0].sources[0].tags, ["Tech/News", "Video"]);
        assert!(folders[0].sources[1].tags.is_empty());
    }

    #[test]
    fn a_sign_that_the_file_does_not_escape_costs_no_source() {
        let file = r#"<opml version="1.0"><body>
            <outline text="Caf&eacute;" xmlUrl="https://a.example/rss?x=1&y=2"/>
            </body></opml>"#;
        assert_eq!(
            listed(&read(file).unwrap()),
            [(None, vec![("Caf&eacute;", "https://a.example/rss?x=1&y=2")])]
        );
    }

    #[test]
    fn a_file_that_is_not_opml_is_refused() {
        for file in ["", "not xml", "<html><body></body></html>", "<opml></html>"] {
            assert_eq!(read(file).err().as_deref(), Some(NOT_OPML), "{file}");
        }
    }

    #[test]
    fn a_written_file_reads_as_it_was() {
        let source = |title: &str, feed_url: &str, site_url: Option<&str>| Source {
            title: title.into(),
            feed_url: feed_url.into(),
            site_url: site_url.map(Into::into),
            tags: Vec::new(),
        };
        let mut tagged = source("Tagged", "https://c.example/feed", None);
        tagged.tags = vec!["Video".into(), "Fish & Chips".into()];
        let folders = [
            Folder {
                name: None,
                sources: vec![source("Loose", "https://a.example/feed", None), tagged],
            },
            Folder {
                name: Some("\"Quoted\" <& more>".into()),
                sources: vec![source(
                    "Fish & Chips",
                    "https://b.example/rss?a=1&b=2",
                    Some("https://b.example/"),
                )],
            },
            Folder {
                name: Some("Empty".into()),
                sources: vec![],
            },
        ];
        let file = write(&folders);
        assert!(
            file.contains("xmlUrl=\"https://b.example/rss?a=1&amp;b=2\""),
            "{file}"
        );
        let again = read(&file).unwrap();
        assert_eq!(listed(&again), listed(&folders));
        assert_eq!(
            again[1].sources[0].site_url.as_deref(),
            Some("https://b.example/")
        );
        assert_eq!(again[0].sources[1].tags, ["Video", "Fish & Chips"]);
    }
}
