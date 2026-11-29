use std::collections::{BTreeSet, HashMap};
use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

#[path = "manual.rs"]
mod manual;

include!("style.rs");

fn main() -> Result<(), Box<dyn Error>> {
    style().compile();

    let root = Path::new("../manual");
    println!("cargo::rerun-if-changed={}", root.display());

    let mut files = Vec::new();
    collect(root, root, &mut files)?;
    files.sort();

    let pages = files
        .iter()
        .map(|(path, _)| path.clone())
        .collect::<BTreeSet<_>>();

    let readme = files
        .iter()
        .find(|(path, _)| path == "README.md")
        .map(|(_, source)| source.as_str())
        .ok_or("manual/README.md is missing")?;

    let mut labels = manual::page_labels(&files, &pages);

    let mut out = String::new();

    let mut titles = HashMap::new();

    writeln!(out, "pub static PAGES: &[Page] = &[")?;

    for (path, source) in &files {
        let page = manual::render(path, source, &pages);

        let (title, heading) = match (page.title, labels.remove(path)) {
            (Some(title), _) => (title, true),
            (None, Some(label)) => (label, false),
            (None, None) => (path.clone(), false),
        };

        titles.insert(path.clone(), title.clone());

        writeln!(
            out,
            "    Page {{ route: {:?}, path: {path:?}, title: {title:?}, heading: {heading:?}, html: {:?} }},",
            page.route, page.html
        )?;
    }

    writeln!(out, "];")?;

    writeln!(out, "pub static NAVIGATION: &[Group] = &[")?;

    let mut groups = manual::navigation(readme);
    manual::nest(&mut groups, &files, &pages, &titles, "More pages");

    for group in &groups {
        writeln!(out, "    Group {{ title: {:?}, items: &[", group.title)?;

        for item in &group.items {
            write_item(&mut out, item, 2)?;
        }

        writeln!(out, "    ] }},")?;
    }

    writeln!(out, "];")?;

    let out_dir = std::env::var("OUT_DIR")?;
    fs::write(Path::new(&out_dir).join("manual.rs"), out)?;
    Ok(())
}

fn write_item(out: &mut String, item: &manual::Item, depth: usize) -> std::fmt::Result {
    let indent = "    ".repeat(depth);
    writeln!(
        out,
        "{indent}Item {{ route: {:?}, label: {:?}, children: &[",
        item.route, item.label
    )?;

    for child in &item.children {
        write_item(out, child, depth + 1)?;
    }

    writeln!(out, "{indent}] }},")
}

/// Every markdown file under `dir`, by its path relative to `root`.
fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) -> Result<(), Box<dyn Error>> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        println!("cargo::rerun-if-changed={}", path.display());

        if path.is_dir() {
            collect(root, &path, out)?;
            continue;
        }

        if path.extension().is_some_and(|e| e == "md") {
            let relative = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            out.push((relative, fs::read_to_string(&path)?));
        }
    }

    Ok(())
}
