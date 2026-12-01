//! Fingerprints the shader translator, so that cached translations
//! (`src/shader_cache.rs`) last until the translator itself changes and not
//! only until the next build of anything.
//!
//! LOCAL (2026-11-30, the user: "preserve shader cache compatibility"): two
//! inputs that cannot change a translation are left out:
//! - a file of `victory-shader/src` compiled only for tests (every `mod` line
//!   naming it carries `#[cfg(test)]` or `#[cfg(all(test, ...))]`); a file
//!   whose declaration is not found that way still counts;
//! - the workspace's `Cargo.lock` beyond `victory-shader` and what it uses:
//!   only those packages' entries count, so a crate added elsewhere keeps the
//!   translations. Without a `victory-shader` entry the whole file counts.

use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// Whether the `.rs` file `path` is compiled only for tests: a `mod` line
/// naming it in the file that declares it, under a `cfg` that needs `test`.
fn test_only(path: &Path, source: &Path) -> bool {
    if path.extension().is_none_or(|x| x != "rs") {
        return false;
    }
    let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    if matches!(name, "mod" | "lib" | "main") {
        return false;
    }
    let Some(dir) = path.parent() else {
        return false;
    };
    // Where `mod name;` can be: the folder's mod.rs (lib.rs at the top), or
    // the file named after the folder beside it.
    let mut parents = vec![dir.join("mod.rs")];
    if dir == source {
        parents.push(dir.join("lib.rs"));
    } else if let Some(parent) = dir.parent()
        && let Some(stem) = dir.file_name()
    {
        parents.push(parent.join(format!("{}.rs", stem.to_string_lossy())));
    }
    let mut found = false;
    for parent in parents {
        let Ok(text) = std::fs::read_to_string(&parent) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        for (i, line) in lines.iter().enumerate() {
            let decl = line.strip_prefix("pub(crate) ").or_else(|| line.strip_prefix("pub ")).unwrap_or(line);
            if decl != format!("mod {name};") {
                continue;
            }
            found = true;
            // The attributes right above it.
            let tested = lines[..i]
                .iter()
                .rev()
                .take_while(|l| l.starts_with("#["))
                .any(|l| needs_test(l));
            if !tested {
                return false;
            }
        }
    }
    found
}

/// `#[cfg(test)]` or `#[cfg(all(test, ...))]`, nothing that could hold
/// without `test`.
fn needs_test(attribute: &str) -> bool {
    let cfg: String = attribute.chars().filter(|c| !c.is_whitespace()).collect();
    if cfg == "#[cfg(test)]" {
        return true;
    }
    cfg.starts_with("#[cfg(all(")
        && !cfg.contains("any(")
        && !cfg.contains("not(")
        && cfg["#[cfg(all(".len()..].split([',', ')']).any(|part| part == "test")
}

/// The entries of `Cargo.lock` for `victory-shader` and every package it
/// uses, in the file's order, and their names; `None` without a
/// `victory-shader` entry.
fn translator_lock(lock: &str) -> Option<(Vec<u8>, Vec<String>)> {
    let blocks: Vec<&str> = lock.split("[[package]]").skip(1).collect();
    let field = |block: &str, key: &str| {
        block.lines().find_map(|l| {
            l.trim().strip_prefix(key).and_then(|r| r.trim().strip_prefix('=')).map(|v| v.trim().trim_matches('"').to_owned())
        })
    };
    let deps = |block: &str| -> Vec<String> {
        let Some(at) = block.find("dependencies = [") else {
            return Vec::new();
        };
        let rest = &block[at + "dependencies = [".len()..];
        let list = &rest[..rest.find(']').unwrap_or(rest.len())];
        list.split(',').map(|d| d.trim().trim_matches('"').to_owned()).filter(|d| !d.is_empty()).collect()
    };
    let names: Vec<(String, String)> =
        blocks.iter().map(|b| (field(b, "name").unwrap_or_default(), field(b, "version").unwrap_or_default())).collect();
    let start = names.iter().position(|(n, _)| n == "victory-shader")?;
    let mut keep = vec![false; blocks.len()];
    let mut todo = vec![start];
    while let Some(i) = todo.pop() {
        if std::mem::replace(&mut keep[i], true) {
            continue;
        }
        for dep in deps(blocks[i]) {
            // "name", "name version" or "name version (source)".
            let mut parts = dep.split_whitespace();
            let name = parts.next().unwrap_or_default();
            let version = parts.next();
            for (j, (n, v)) in names.iter().enumerate() {
                if n == name && version.is_none_or(|want| want == v) {
                    todo.push(j);
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut kept_names = Vec::new();
    for ((block, kept), (name, _)) in blocks.iter().zip(keep).zip(&names) {
        if kept {
            out.extend(block.bytes().filter(|&b| b != 13));
            kept_names.push(name.clone());
        }
    }
    Some((out, kept_names))
}

fn main() {
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let crates = here.join("..");
    let root = crates.join("..");
    // The translator, what it is built from, and the form entries are kept in.
    let mut all = vec![
        crates.join("victory-shader/Cargo.toml"),
        here.join("src/shader_cache.rs"),
        root.join("Cargo.lock"),
        root.join("rust-toolchain.toml"),
    ];
    let source = crates.join("victory-shader/src");
    println!("cargo:rerun-if-changed={}", source.display());
    let mut translator = Vec::new();
    files(&source, &mut translator);
    let tests = translator.iter().filter(|p| test_only(p, &source)).count();
    translator.retain(|p| !test_only(p, &source));
    all.extend(translator);
    all.sort();
    let mut hash = blake3::Hasher::new();
    let mut lock_names = String::from("whole Cargo.lock");
    for path in &all {
        println!("cargo:rerun-if-changed={}", path.display());
        // Names and line endings as they are in every checkout.
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut bytes: Vec<u8> = std::fs::read(path).unwrap_or_default().into_iter().filter(|&b| b != 13).collect();
        if name == "Cargo.lock"
            && let Some((kept, names)) = translator_lock(&String::from_utf8_lossy(&bytes))
        {
            bytes = kept;
            lock_names = names.join(" ");
        }
        hash.update(name.as_bytes());
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(&bytes);
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-env=VICTORY_TRANSLATOR={}", hash.finalize().to_hex());
    // For the record only (the build script's output): what was left out and kept.
    println!("cargo:rustc-env=VICTORY_TRANSLATOR_TESTS_LEFT_OUT={tests}");
    println!("cargo:rustc-env=VICTORY_TRANSLATOR_LOCK={lock_names}");
}
