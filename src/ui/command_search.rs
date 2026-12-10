use std::cmp::Ordering;

use fuse_rust::Fuse;

const THRESHOLD: f64 = 0.3;
const DISTANCE: i32 = 100;
const PATTERN_LIMIT: i32 = 32;
const NAME_WEIGHT: f64 = 3.0;
const DISPLAY_WEIGHT: f64 = 2.0;
const PART_WEIGHT: f64 = 2.0;
const ALIAS_WEIGHT: f64 = 2.0;
const DISPLAY_PART_WEIGHT: f64 = 1.0;
const DESCRIPTION_WEIGHT: f64 = 0.5;
const TOTAL_WEIGHT: f64 = NAME_WEIGHT + DISPLAY_WEIGHT + PART_WEIGHT + ALIAS_WEIGHT + DISPLAY_PART_WEIGHT + DESCRIPTION_WEIGHT;
const SCORE_GAP: f64 = 0.1;
const SEPARATORS: [char; 3] = [':', '_', '-'];

pub struct Found {
    pub index: usize,
    score: f64,
    prefix: Option<usize>,
    exact: bool,
}

fn fuse() -> Fuse {
    Fuse { location: 0, distance: DISTANCE, threshold: THRESHOLD, max_pattern_length: PATTERN_LIMIT, is_case_sensitive: false, tokenize: false }
}

fn parts(name: &str) -> Vec<String> {
    let parts: Vec<String> = name.split(SEPARATORS).filter(|part| !part.is_empty()).map(str::to_owned).collect();
    if parts.len() > 1 { parts } else { Vec::new() }
}

fn field_norm(value: &str) -> f64 {
    let tokens = value.split(' ').filter(|token| !token.is_empty()).count().max(1) as f64;
    (1000.0 / tokens.sqrt()).round() / 1000.0
}

fn words(description: &str) -> Vec<String> {
    description
        .split(' ')
        .map(|word| word.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect::<String>())
        .filter(|word| !word.is_empty())
        .collect()
}

fn score(fuse: &Fuse, query: &str, name: &str, description: &str) -> Option<f64> {
    let pattern = fuse.create_pattern(query);
    let fields = [(name.to_owned(), NAME_WEIGHT), (name.to_owned(), DISPLAY_WEIGHT)]
        .into_iter()
        .chain(parts(name).into_iter().map(|part| (part, PART_WEIGHT)))
        .chain(words(description).into_iter().map(|word| (word, DESCRIPTION_WEIGHT)));
    let mut total = 1.0;
    let mut matched = false;
    for (value, weight) in fields {
        if let Some(result) = fuse.search(pattern.as_ref(), &value).filter(|result| result.score <= THRESHOLD) {
            matched = true;
            let base = if result.score == 0.0 { f64::EPSILON } else { result.score };
            total *= base.powf(weight / TOTAL_WEIGHT * field_norm(&value));
        }
    }
    matched.then_some(total)
}

pub fn search<'a>(query: &str, commands: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..commands.count()).collect();
    }
    let fuse = fuse();
    let mut found: Vec<Found> = commands
        .enumerate()
        .filter_map(|(index, (name, description))| {
            let lower = name.to_lowercase();
            score(&fuse, &query, &lower, description).map(|score| Found {
                index,
                score,
                prefix: lower.starts_with(&query).then_some(lower.len()),
                exact: lower == query,
            })
        })
        .collect();
    found.sort_by(|left, right| left.score.total_cmp(&right.score));
    found.sort_by(rank);
    found.into_iter().map(|found| found.index).collect()
}

fn rank(left: &Found, right: &Found) -> Ordering {
    right.exact.cmp(&left.exact).then_with(|| match (left.prefix, right.prefix) {
        (Some(one), Some(other)) => one.cmp(&other),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) if (left.score - right.score).abs() > SCORE_GAP => left.score.total_cmp(&right.score),
        (None, None) => Ordering::Equal,
    })
}
