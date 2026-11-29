use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

#[path = "../manual.rs"]
mod manual;

use std::collections::HashMap;

use manual::{Item, labels, link, navigation, nest, render, route, slug};

fn pages() -> BTreeSet<String> {
    [
        "README.md",
        "fixing.md",
        "reference/config.md",
        "reference/config/badges.md",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

#[test]
fn routes() {
    assert_eq!(route("README.md"), "");
    assert_eq!(route("fixing.md"), "fixing");
    assert_eq!(
        route("reference/config/badges.md"),
        "reference/config/badges"
    );
}

#[test]
fn links() {
    let pages = pages();
    assert_eq!(link("README.md", "fixing.md", &pages), "#/manual/fixing");
    assert_eq!(
        link("README.md", "fixing.md#save", &pages),
        "#/manual/fixing#save"
    );
    assert_eq!(link("fixing.md", "#save", &pages), "#/manual/fixing#save");
    assert_eq!(
        link("reference/config/badges.md", "../../fixing.md", &pages),
        "#/manual/fixing"
    );
    assert_eq!(
        link("reference/config.md", "./config/badges.md#x", &pages),
        "#/manual/reference/config/badges#x"
    );
    assert_eq!(link("fixing.md", "./", &pages), "#/manual/");
    assert_eq!(
        link("fixing.md", "../gfx/example1.gif", &pages),
        "gfx/example1.gif"
    );
    assert_eq!(
        link("README.md", "../README.md", &pages),
        "https://github.com/udoprog/quickcfg/blob/main/README.md"
    );
    assert_eq!(
        link("README.md", "https://example.com/a.md", &pages),
        "https://example.com/a.md"
    );
}

#[test]
fn slugs() {
    assert_eq!(
        slug("`lib_badges` and `readme_badges`"),
        "lib_badges-and-readme_badges"
    );
    assert_eq!(
        slug("Your own defaults: the global configuration"),
        "your-own-defaults-the-global-configuration"
    );
    assert_eq!(slug("`[[badges]]`"), "badges");
}

#[test]
fn headings_get_anchors_and_title() {
    let page = render("fixing.md", "# Fix it\n\n## Save\n\n## Save\n", &pages());
    assert_eq!(page.title.as_deref(), Some("Fix it"));
    assert!(page.html.contains("<h2 id=\"save\">"), "{}", page.html);
    assert!(page.html.contains("<h2 id=\"save-1\">"), "{}", page.html);
}

#[test]
fn navigation_follows_the_contents() {
    let groups = navigation(
        "# Manual\n\n## Start\n\n1. [Fixing](fixing.md): fix.\n\n## Ref\n\n* [The `Kick.toml` reference](reference/config.md)\n* [Elsewhere](https://example.com/x.md)\n",
    );
    let groups = groups
        .iter()
        .map(|g| (g.title.as_str(), g.items.clone()))
        .collect::<Vec<_>>();

    assert_eq!(
        groups,
        [
            ("Start", vec![Item::new("fixing", "Fixing")]),
            (
                "Ref",
                vec![Item::new("reference/config", "The Kick.toml reference")]
            ),
        ]
    );
}

#[test]
fn labels_name_whole_pages() {
    let found = labels(
        "reference/config.md",
        "* [Managing `[badges]`](./config/badges.md)\n* [Section](./config/badges.md#x)\n* [Missing](./config/none.md)\n",
        &pages(),
    );
    assert_eq!(
        found,
        [(
            "reference/config/badges.md".to_owned(),
            "Managing [badges]".to_owned()
        )]
    );
}

#[test]
fn linked_pages_nest_under_their_parent() {
    let files = [
        (
            "README.md",
            "## Start\n\n* [Fixing](fixing.md)\n* [Config](reference/config.md)\n",
        ),
        (
            "fixing.md",
            "# Fix\n\nSee [badges](reference/config/badges.md) and [lost](lost.md).\n",
        ),
        (
            "reference/config.md",
            "* [Managing `[badges]`](./config/badges.md)\n",
        ),
        ("reference/config/badges.md", "Badges.\n"),
        ("lost.md", "# Lost\n"),
        ("orphan.md", "# Orphan\n"),
    ]
    .map(|(path, source)| (path.to_owned(), source.to_owned()));

    let pages = files
        .iter()
        .map(|(p, _)| p.clone())
        .collect::<BTreeSet<_>>();
    let titles = HashMap::from([("orphan.md".to_owned(), "Orphan".to_owned())]);
    let mut groups = navigation(&files[0].1);
    nest(&mut groups, &files, &pages, &titles, "More");

    let mut fixing = Item::new("fixing", "Fixing");
    fixing.children.push(Item::new("lost", "lost"));
    let mut config = Item::new("reference/config", "Config");
    config
        .children
        .push(Item::new("reference/config/badges", "Managing [badges]"));

    let groups = groups
        .iter()
        .map(|g| (g.title.as_str(), g.items.clone()))
        .collect::<Vec<_>>();

    assert_eq!(
        groups,
        [
            ("Start", vec![fixing, config]),
            ("More", vec![Item::new("orphan", "Orphan")]),
        ]
    );
}

/// The real manual's navigation lists every page.
#[test]
fn every_manual_page_is_in_the_navigation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../manual");
    let mut files = Vec::new();
    collect(&root, &root, &mut files);
    files.sort();

    let pages = files
        .iter()
        .map(|(p, _)| p.clone())
        .collect::<BTreeSet<_>>();
    let titles = files
        .iter()
        .map(|(path, source)| {
            let title = render(path, source, &pages).title.unwrap_or(path.clone());
            (path.clone(), title)
        })
        .collect::<HashMap<_, _>>();

    let readme = &files.iter().find(|(p, _)| p == "README.md").unwrap().1;
    let mut groups = navigation(readme);
    nest(&mut groups, &files, &pages, &titles, "More pages");

    fn walk<'a>(items: &'a [Item], out: &mut Vec<&'a Item>) {
        for item in items {
            out.push(item);
            walk(&item.children, out);
        }
    }

    let mut listed = Vec::new();

    for group in &groups {
        walk(&group.items, &mut listed);
    }

    let mut routes = listed.iter().map(|i| i.route.as_str()).collect::<Vec<_>>();
    routes.push("");
    routes.sort();
    let mut expected = pages.iter().map(|p| route(p)).collect::<Vec<_>>();
    expected.sort();
    assert_eq!(routes, expected);
}

/// Every link between the manual's pages names a page there is, and a
/// heading on it.
#[test]
fn manual_links_resolve() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../manual");
    let mut files = Vec::new();
    collect(&root, &root, &mut files);

    let pages = files
        .iter()
        .map(|(p, _)| p.clone())
        .collect::<BTreeSet<_>>();
    let rendered = files
        .iter()
        .map(|(path, source)| render(path, source, &pages))
        .collect::<Vec<_>>();

    let mut broken = Vec::new();

    for page in &rendered {
        for href in page.html.split("href=\"").skip(1) {
            let Some(href) = href.split('"').next() else {
                continue;
            };

            let Some(target) = href.strip_prefix("#/manual/") else {
                continue;
            };

            let (target, anchor) = match target.split_once('#') {
                Some((target, anchor)) => (target, Some(anchor)),
                None => (target, None),
            };

            let Some(found) = rendered.iter().find(|p| p.route == target) else {
                broken.push(format!("{}: {href}: no such page", page.route));
                continue;
            };

            if let Some(anchor) = anchor
                && !found.html.contains(&format!(" id=\"{anchor}\""))
            {
                broken.push(format!("{}: {href}: no such heading", page.route));
            }
        }
    }

    assert!(broken.is_empty(), "broken links:\n{}", broken.join("\n"));
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();

        if path.is_dir() {
            collect(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "md") {
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((relative, fs::read_to_string(&path).unwrap()));
        }
    }
}
