use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

const LIMIT: usize = 20_000;
const SHOWN: usize = 50;

pub fn list(cwd: &Path) -> Vec<String> {
    WalkBuilder::new(cwd)
        .build()
        .flatten()
        .filter(|entry| entry.depth() > 0)
        .take(LIMIT)
        .filter_map(|entry| {
            let relative = entry.path().strip_prefix(cwd).ok()?.to_string_lossy().replace('\\', "/");
            let folder = entry.file_type().is_some_and(|kind| kind.is_dir());
            Some(if folder { format!("{relative}/") } else { relative })
        })
        .collect()
}

pub fn matching(files: &[String], query: &str) -> Vec<String> {
    let query = query.to_lowercase();
    let mut found: Vec<(usize, &String)> = files
        .iter()
        .filter_map(|path| {
            let lower = path.to_lowercase();
            let name = lower.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
            let rank = if name.starts_with(&query) {
                0
            } else if lower.starts_with(&query) {
                1
            } else if lower.contains(&query) {
                2
            } else {
                return None;
            };
            Some((rank, path))
        })
        .collect();
    found.sort_by_key(|(rank, path)| (*rank, path.len()));
    found.into_iter().take(SHOWN).map(|(_, path)| path.clone()).collect()
}

pub fn mentioned(text: &str, cwd: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for token in text.split_whitespace().filter_map(|word| word.strip_prefix('@')) {
        let path = cwd.join(token.trim_end_matches(['.', ',', ';', ':', ')', '?', '!']));
        if path.is_file() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}
