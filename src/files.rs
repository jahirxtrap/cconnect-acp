use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

const LIMIT: usize = 20_000;
const SHOWN: usize = 50;
const IMAGE_TYPES: [(&str, &str); 5] =
    [("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp")];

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
    for token in tokens(text) {
        let mention = token.strip_prefix('@');
        let trimmed = mention.unwrap_or(token).trim_end_matches(['.', ',', ';', ':', ')', '?', '!']);
        let path = Path::new(trimmed);
        let path = if path.is_absolute() { path.to_path_buf() } else if mention.is_some() { cwd.join(path) } else { continue };
        if path.is_file() && !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

pub fn pasted(text: &str, cwd: &Path) -> Option<PathBuf> {
    let trimmed = text.trim();
    let bare = trimmed.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).unwrap_or(trimmed);
    (!bare.is_empty() && !bare.contains('\n')).then(|| cwd.join(bare)).filter(|path| path.is_file())
}

pub fn image_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    IMAGE_TYPES.iter().find(|(known, _)| *known == extension).map(|(_, mime)| *mime)
}

fn tokens(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for (index, piece) in text.split('"').enumerate() {
        if index % 2 == 1 {
            found.push(piece);
        } else {
            found.extend(piece.split_whitespace());
        }
    }
    found
}
