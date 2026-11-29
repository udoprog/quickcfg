// Renders the manual's markdown into the site's pages. Shared by build.rs and
// tests/manual.rs.

use std::collections::{BTreeSet, HashMap};

use pulldown_cmark::{CowStr, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};

/// Where files outside the manual are linked to.
pub const BLOB: &str = "https://github.com/udoprog/quickcfg/blob/main/";

/// The repository directory copied into the site (index.html's `copy-dir`).
pub const IMAGES: &str = "gfx/";

pub struct Page {
    /// The site route, `#/manual/` followed by this.
    pub route: String,
    /// The first top-level heading, if the page has one.
    pub title: Option<String>,
    pub html: String,
}

pub struct Group {
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub route: String,
    pub label: String,
    /// The pages this one links to which are listed under it.
    pub children: Vec<Item>,
}

impl Item {
    pub fn new(route: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            route: route.into(),
            label: label.into(),
            children: Vec::new(),
        }
    }
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
}

/// The route of a manual file: `README.md` is its directory's index.
pub fn route(path: &str) -> String {
    let path = path.strip_suffix(".md").unwrap_or(path);

    match path.strip_suffix("README") {
        Some(dir) => dir.to_owned(),
        None => path.to_owned(),
    }
}

/// `path` (relative to the directory of `from`, both relative to the
/// repository root) with `.` and `..` resolved; `None` above the root.
pub fn resolve(from: &str, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();

    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }

    let mut out = parts.join("/");

    if path.ends_with('/') && !out.is_empty() {
        out.push('/');
    }

    Some(out)
}

/// The site address of a link in the manual page `page` (relative to
/// `manual/`), given every page there is.
pub fn link(page: &str, dest: &str, pages: &BTreeSet<String>) -> String {
    if dest.contains("://") || dest.starts_with("mailto:") {
        return dest.to_owned();
    }

    let (path, fragment) = match dest.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (dest, None),
    };

    let fragment = fragment.map(|f| format!("#{f}")).unwrap_or_default();

    if path.is_empty() {
        return format!("#/manual/{}{fragment}", route(page));
    }

    let Some(file) = resolve(&format!("manual/{page}"), path) else {
        return dest.to_owned();
    };

    let in_manual = match file.as_str() {
        "manual" => Some(""),
        file => file.strip_prefix("manual/"),
    };

    if let Some(target) = in_manual {
        let index = match target.trim_end_matches('/') {
            "" => String::from("README.md"),
            dir => format!("{dir}/README.md"),
        };

        for candidate in [target, index.as_str()] {
            if pages.contains(candidate) {
                return format!("#/manual/{}{fragment}", route(candidate));
            }
        }
    }

    if file.starts_with(IMAGES) {
        return file;
    }

    format!("{BLOB}{file}{fragment}")
}

/// GitHub's anchor for a heading's text.
pub fn slug(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// A manual page as HTML, with its title (the first top-level heading), links
/// pointing into the site and headings carrying GitHub's anchors.
pub fn render(page: &str, source: &str, pages: &BTreeSet<String>) -> Page {
    let mut events: Vec<Event> = Parser::new_ext(source, options()).collect();
    let mut title = None;
    let mut seen = HashMap::<String, usize>::new();

    for at in 0..events.len() {
        match &events[at] {
            Event::Start(Tag::Heading { level, .. }) => {
                let level = *level;
                let text = text_until_end(&events[at + 1..]);

                if level == HeadingLevel::H1 && title.is_none() {
                    title = Some(text.clone());
                }

                let base = slug(&text);
                let count = seen.entry(base.clone()).or_default();

                let id = match *count {
                    0 => base,
                    n => format!("{base}-{n}"),
                };

                *count += 1;

                if let Event::Start(Tag::Heading { id: slot, .. }) = &mut events[at] {
                    *slot = Some(CowStr::from(id));
                }
            }
            Event::Start(Tag::Link { .. } | Tag::Image { .. }) => {
                if let Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) =
                    &mut events[at]
                {
                    *dest_url = CowStr::from(link(page, dest_url, pages));
                }
            }
            _ => {}
        }
    }

    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, events.into_iter());

    Page {
        route: route(page),
        title,
        html,
    }
}

fn text_until_end(events: &[Event]) -> String {
    let mut text = String::new();

    for event in events {
        match event {
            Event::End(TagEnd::Heading(..)) => break,
            Event::Text(t) | Event::Code(t) => text.push_str(t),
            _ => {}
        }
    }

    text
}

/// The text of each link in `page` to another whole page, by the path of
/// the page it links to.
pub fn labels(page: &str, source: &str, pages: &BTreeSet<String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut current = None::<(String, String)>;

    for event in Parser::new_ext(source, options()) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                let target = resolve(&format!("manual/{page}"), &dest_url)
                    .and_then(|file| file.strip_prefix("manual/").map(str::to_owned))
                    .filter(|target| !dest_url.contains('#') && pages.contains(target));

                current = target.map(|target| (target, String::new()));
            }
            Event::End(TagEnd::Link) => out.extend(current.take()),
            Event::Text(text) | Event::Code(text) => {
                if let Some((_, label)) = &mut current {
                    label.push_str(&text);
                }
            }
            _ => {}
        }
    }

    out
}

/// The manual's navigation: the chapters `README.md` links to, under its
/// second-level headings.
pub fn navigation(source: &str) -> Vec<Group> {
    let mut groups = Vec::<Group>::new();
    let mut heading = None::<String>;
    let mut label = None::<Item>;

    for event in Parser::new_ext(source, options()) {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H2,
                ..
            }) => {
                heading = Some(String::new());
            }
            Event::End(TagEnd::Heading(HeadingLevel::H2)) => {
                if let Some(title) = heading.take() {
                    groups.push(Group {
                        title,
                        items: Vec::new(),
                    });
                }
            }
            Event::Start(Tag::Link {
                link_type: LinkType::Inline | LinkType::Reference | LinkType::Shortcut,
                dest_url,
                ..
            }) if !dest_url.contains("://") && dest_url.ends_with(".md") => {
                label = Some(Item::new(route(&dest_url), ""));
            }
            Event::End(TagEnd::Link) => {
                if let (Some(item), Some(group)) = (label.take(), groups.last_mut()) {
                    group.items.push(item);
                }
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some(title) = &mut heading {
                    title.push_str(&text);
                }

                if let Some(item) = &mut label {
                    item.label.push_str(&text);
                }
            }
            _ => {}
        }
    }

    groups
}

/// The label of each page some page links to: the text of a link from its
/// parent (the page named for its directory) when there is one, else of the
/// first link to it.
pub fn page_labels(
    files: &[(String, String)],
    pages: &BTreeSet<String>,
) -> HashMap<String, String> {
    let mut found = HashMap::<String, (bool, String)>::new();

    for (path, source) in files {
        let index = path.strip_suffix(".md").unwrap_or(path);

        for (target, label) in labels(path, source, pages) {
            let parent = target.rsplit_once('/').is_some_and(|(dir, _)| dir == index);

            match found.get(&target) {
                Some((true, _)) => {}
                Some((false, _)) if !parent => {}
                _ => {
                    found.insert(target, (parent, label));
                }
            }
        }
    }

    found
        .into_iter()
        .map(|(target, (_, label))| (target, label))
        .collect()
}

/// The page a route names.
fn page_of(route: &str, pages: &BTreeSet<String>) -> Option<String> {
    [format!("{route}.md"), format!("{route}README.md")]
        .into_iter()
        .find(|path| pages.contains(path))
}

/// The page named for the directory `path` is in, if there is one.
fn directory_page(path: &str, pages: &BTreeSet<String>) -> Option<String> {
    let (dir, _) = path.rsplit_once('/')?;
    [format!("{dir}.md"), format!("{dir}/README.md")]
        .into_iter()
        .find(|page| page != path && pages.contains(page))
}

/// Puts every page of the manual into `groups`: each page a listed page
/// links to goes under it, in the order it links them, breadth first. A page
/// waits for the page named for its directory to claim it, so
/// `reference/config/*.md` go under `reference/config.md`. Whatever is still
/// left goes into a trailing group titled `rest`.
pub fn nest(
    groups: &mut Vec<Group>,
    files: &[(String, String)],
    pages: &BTreeSet<String>,
    titles: &HashMap<String, String>,
    rest: &str,
) {
    let links = files
        .iter()
        .map(|(path, source)| (path.as_str(), labels(path, source, pages)))
        .collect::<HashMap<_, _>>();
    let names = page_labels(files, pages);

    let mut placed = BTreeSet::from([String::from("README.md")]);

    for group in groups.iter() {
        for item in &group.items {
            placed.extend(page_of(&item.route, pages));
        }
    }

    for group in groups.iter_mut() {
        for item in &mut group.items {
            grow(item, &links, &names, pages, &mut placed, true);
        }
    }

    let mut extra = Vec::new();

    for path in pages {
        if placed.insert(path.clone()) {
            let label = titles.get(path).cloned().unwrap_or_else(|| path.clone());
            let mut item = Item::new(route(path), label);
            grow(&mut item, &links, &names, pages, &mut placed, false);
            extra.push(item);
        }
    }

    if !extra.is_empty() {
        groups.push(Group {
            title: rest.to_owned(),
            items: extra,
        });
    }
}

/// Lists under `item` what it links to, breadth first through its subtree.
fn grow(
    item: &mut Item,
    links: &HashMap<&str, Vec<(String, String)>>,
    names: &HashMap<String, String>,
    pages: &BTreeSet<String>,
    placed: &mut BTreeSet<String>,
    strict: bool,
) {
    let mut level = vec![item];

    while !level.is_empty() {
        let mut next = Vec::new();

        for item in level {
            let Some(path) = page_of(&item.route, pages) else {
                continue;
            };

            for (target, _) in links.get(path.as_str()).into_iter().flatten() {
                let claimed =
                    !strict || directory_page(target, pages).is_none_or(|parent| parent == path);

                if claimed && placed.insert(target.clone()) {
                    let label = names.get(target).cloned().unwrap_or_else(|| target.clone());
                    item.children.push(Item::new(route(target), label));
                }
            }

            next.extend(item.children.iter_mut());
        }

        level = next;
    }
}
