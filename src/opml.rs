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
    let mut in_opml = false;
    // How deep the reading is among outlines, and the folder at the top
    // that it is in.
    let mut depth = 0;
    let mut top = 0;
    loop {
        let (element, opens) = match reader.read_event().map_err(|_| NOT_OPML)? {
            Event::Start(element) => (element, true),
            Event::Empty(element) => (element, false),
            Event::End(closing) if closing.local_name().as_ref() == "outline" => {
                depth -= 1;
                if depth == 0 {
                    top = 0;
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let name = element.local_name().into_inner();
        // The first element is the root, and it has to be <opml>.
        if !in_opml {
            if name != "opml" {
                return Err(NOT_OPML.into());
            }
            in_opml = true;
            continue;
        }
        if name != "outline" {
            continue;
        }
        let text = || filled(&element, "text").or_else(|| filled(&element, "title"));
        if let Some(feed_url) = value(&element, "xmlUrl") {
            folders[top].sources.push(Source {
                title: text().unwrap_or_default(),
                feed_url,
                site_url: filled(&element, "htmlUrl"),
                tags: tags(&element),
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
    // A file without elements has no root.
    if !in_opml {
        return Err(NOT_OPML.into());
    }
    Ok(folders)
}

/// The value of an attribute, trimmed, when the element has it. One with a
/// sign that the file had to escape and did not, such as the "&" of an
/// address, counts as it is written.
fn value(element: &BytesStart, key: &str) -> Option<String> {
    let Ok(Some(attribute)) = element.try_get_attribute(key) else {
        return None;
    };
    let value = match attribute.normalized_value(XmlVersion::Implicit1_0) {
        Ok(normalized) => normalized,
        Err(_) => attribute.value,
    };
    Some(value.trim().to_string())
}

/// The same, when it is not empty.
fn filled(element: &BytesStart, key: &str) -> Option<String> {
    value(element, key).filter(|v| !v.is_empty())
}

/// The tags of a source. OPML lists them in its category attribute, apart
/// by commas, and a category may be a path such as "/Tech/News".
fn tags(outline: &BytesStart) -> Vec<String> {
    let mut tags = Vec::new();
    for tag in value(outline, "category").unwrap_or_default().split(',') {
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
        match &folder.name {
            None => {
                for source in &folder.sources {
                    write_source(&mut file, "    ", source);
                }
            }
            Some(name) if folder.sources.is_empty() => {
                let name = escape(name);
                file += &format!("    <outline text=\"{name}\" title=\"{name}\"/>\n");
            }
            Some(name) => {
                let name = escape(name);
                file += &format!("    <outline text=\"{name}\" title=\"{name}\">\n");
                for source in &folder.sources {
                    write_source(&mut file, "      ", source);
                }
                file += "    </outline>\n";
            }
        }
    }
    file + "  </body>\n</opml>\n"
}

fn write_source(file: &mut String, indent: &str, source: &Source) {
    let title = escape(&source.title);
    let feed_url = escape(&source.feed_url);
    *file += &format!(
        "{indent}<outline type=\"rss\" text=\"{title}\" title=\"{title}\" xmlUrl=\"{feed_url}\""
    );
    if let Some(site_url) = &source.site_url {
        *file += &format!(" htmlUrl=\"{}\"", escape(site_url));
    }
    if !source.tags.is_empty() {
        *file += &format!(" category=\"{}\"", escape(source.tags.join(",")));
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
