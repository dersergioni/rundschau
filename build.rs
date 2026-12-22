//! Compiles the TypeScript of the page and lists the files of the page for
//! `src/api/page.rs`, which builds them into the server. Names the version and
//! the commit of the program for the page and for the server.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

fn main() {
    // The files of the page. `commit` adds those that git tracks.
    println!("cargo:rerun-if-changed=web/src");
    println!("cargo:rerun-if-changed=web/static");
    println!("cargo:rerun-if-changed=web/tsconfig.json");

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let scripts = out.join("web");
    // The compiler leaves the output of a source file that is gone.
    let _ = fs::remove_dir_all(&scripts);
    let compiled = Command::new("npx")
        .args(["--no-install", "tsc", "--outDir"])
        .arg(&scripts)
        .current_dir("web")
        .status()
        .expect("npx is needed to compile the page");
    assert!(
        compiled.success(),
        "the page does not compile; run `npm install` in web/ if TypeScript is missing"
    );

    let mut files = Vec::new();
    collect(&scripts, &scripts, &mut files);
    // `include_bytes!` takes a path relative to the file that holds it, so
    // the listing below names each file by its absolute path. The paths
    // under OUT_DIR are absolute already.
    let fixed = fs::canonicalize("web/static").unwrap();
    collect(&fixed, &fixed, &mut files);
    files.sort();

    // The page names the build where its index.html leaves a place for it.
    let (text, paragraph) = build();
    println!("cargo:rustc-env=RUNDSCHAU_BUILD={text}");
    let page = fs::read_to_string("web/static/index.html").unwrap();
    assert!(
        page.contains(BUILD_PLACE),
        "web/static/index.html has no place for the version"
    );
    let index = out.join("index.html");
    fs::write(&index, page.replace(BUILD_PLACE, &paragraph)).unwrap();
    for (served_at, file) in &mut files {
        if served_at == "/index.html" {
            *file = index.clone();
        }
    }

    // The version changes with any file. Browsers ask with it whether their copy still holds.
    let mut version = DefaultHasher::new();
    let mut list = String::new();
    for (served_at, file) in &files {
        served_at.hash(&mut version);
        fs::read(file).unwrap().hash(&mut version);
        list += &format!("    ({served_at:?}, include_bytes!({file:?})),\n");
    }
    let listing = format!(
        "pub const VERSION: &str = \"{:016x}\";\npub const FILES: &[(&str, &[u8])] = &[\n{list}];\n",
        version.finish()
    );
    fs::write(out.join("page.rs"), listing).unwrap();
}

/// Where the page names the build.
const BUILD_PLACE: &str = "<p class=\"build\"></p>";

/// The version and the commit of the program: as text for the server, such as
/// "0.1.0 · 4431714", and as the paragraph of the page, with the commit linked
/// to its page in the repository.
fn build() -> (String, String) {
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut text = version.clone();
    // The page puts the word into the language of the interface.
    let mut html = format!("<span>Version</span> {version}");
    if let Some(Commit { hash, changed }) = commit() {
        let short = &hash[..7];
        let repository = env::var("CARGO_PKG_REPOSITORY").unwrap();
        text += &format!(" · {short}");
        html += &format!(
            " · <a href=\"{repository}/commit/{hash}\" target=\"_blank\" rel=\"noopener noreferrer\">{short}</a>"
        );
        if changed {
            text += "+";
            html += "<span title=\"Built with uncommitted changes\">+</span>";
        }
    }
    (text, format!("<p class=\"build\">{html}</p>"))
}

/// The commit that the program is built from, and whether the tracked files
/// differ from it.
struct Commit {
    hash: String,
    changed: bool,
}

/// The commit of the checkout, or nothing when the code is not one. A new
/// commit and every change of a tracked file run this script again, so the
/// build names what it is built from.
fn commit() -> Option<Commit> {
    let hash = git(&["rev-parse", "HEAD"])?;
    let tracked = git(&["ls-files", "-z"])?;
    for path in tracked.split('\0') {
        if !path.is_empty() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    for name in ["HEAD", "index", "logs/HEAD"] {
        let path = git(&["rev-parse", "--git-path", name])?;
        println!("cargo:rerun-if-changed={path}");
    }
    let changes = git(&["status", "--porcelain", "--untracked-files=no"])?;
    Some(Commit {
        hash,
        changed: !changes.is_empty(),
    })
}

/// What git prints for the arguments, without the spaces around it, or
/// nothing when git is missing or fails.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    Some(text.trim().to_string())
}

/// Adds the files under `dir`, each with the path that the server gives it.
fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, files);
        } else {
            let served_at = path.strip_prefix(root).unwrap().to_str().unwrap();
            files.push((format!("/{served_at}"), path));
        }
    }
}
