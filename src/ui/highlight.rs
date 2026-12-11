use std::path::Path;

use super::style::{Role, Style};
use super::text::Span;

const KEYWORDS: &[&str] = &[
    "abstract", "and", "as", "async", "await", "break", "case", "catch", "continue", "default", "defer", "del", "do",
    "elif", "else", "except", "export", "extends", "extern", "finally", "for", "from", "go", "if", "implements", "import",
    "in", "is", "lambda", "loop", "match", "mod", "mut", "new", "not", "or", "package", "pass", "private", "protected", "pub",
    "public", "raise", "ref", "return", "static", "super", "switch", "throw", "throws", "try", "typeof", "use", "val",
    "void", "where", "while", "with", "yield",
];

const STORAGE: &[&str] = &[
    "const", "let", "var", "function", "class", "type", "interface", "enum", "namespace", "module", "def", "fn", "func",
    "struct", "trait", "impl",
];

const LITERALS: &[&str] = &["true", "false", "null", "nil", "None", "True", "False", "undefined", "NaN"];

const KEYED: &[&str] = &["json", "jsonc", "json5"];

const CODE: &[&str] = &[
    "bash", "c", "cc", "cjs", "cpp", "cs", "css", "dart", "ex", "exs", "go", "gradle", "h", "hpp", "hs", "java", "js", "json",
    "jsonc", "json5", "jsx", "kt", "kts", "lua", "mjs", "php", "pl", "ps1", "psm1", "py", "r", "rb", "rs", "scala", "scss",
    "sh", "sql", "swift", "toml", "ts", "tsx", "yaml", "yml", "zsh",
];

pub fn code_language(path: &Path) -> Option<String> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    CODE.contains(&extension.as_str()).then_some(extension)
}

const TYPES: &[&str] = &[
    "bool", "boolean", "byte", "bytes", "char", "dict", "double", "f32", "f64", "float", "i8", "i16", "i32", "i64", "i128",
    "int", "isize", "list", "long", "number", "object", "set", "short", "str", "string", "tuple", "u8", "u16", "u32", "u64",
    "u128", "usize",
];

const HASH_COMMENTS: &[&str] = &[
    "bash", "conf", "dockerfile", "elixir", "ini", "makefile", "perl", "powershell", "ps1", "py", "python", "r", "rb",
    "ruby", "sh", "shell", "toml", "yaml", "yml", "zsh",
];

const DASH_COMMENTS: &[&str] = &["haskell", "hs", "lua", "sql"];

const STRING_PREFIXES: &str = "bfru";

pub fn highlight(line: &str, language: Option<&str>) -> Vec<Span> {
    let language = language.map(str::to_ascii_lowercase);
    let comment = match language.as_deref() {
        Some(name) if HASH_COMMENTS.contains(&name) => "#",
        Some(name) if DASH_COMMENTS.contains(&name) => "--",
        _ => "//",
    };
    let keyed = language.as_deref().is_some_and(|name| KEYED.contains(&name));
    let characters: Vec<(usize, char)> = line.char_indices().collect();
    let offset = |index: usize| characters.get(index).map_or(line.len(), |(position, _)| *position);
    let mut spans: Vec<Span> = Vec::new();
    let mut index = 0;
    while index < characters.len() {
        let (start, character) = characters[index];
        if line[start..].starts_with(comment) {
            push(&mut spans, &line[start..], Role::Comment);
            break;
        }
        if is_quote(character) {
            let end = string_end(&characters, index);
            let key = keyed && characters[end..].iter().find(|(_, next)| !next.is_whitespace()).is_some_and(|(_, next)| *next == ':');
            push(&mut spans, &line[start..offset(end)], if key { Role::Attr } else { Role::String });
            index = end;
            continue;
        }
        if !is_word(character) {
            push(&mut spans, &line[start..offset(index + 1)], Role::Code);
            index += 1;
            continue;
        }
        let mut end = index;
        while characters.get(end).is_some_and(|(_, next)| is_word(*next)) {
            end += 1;
        }
        let word = &line[start..offset(end)];
        if characters.get(end).is_some_and(|(_, next)| is_quote(*next))
            && word.len() <= 2
            && word.chars().all(|letter| STRING_PREFIXES.contains(letter.to_ascii_lowercase()))
        {
            let finish = string_end(&characters, end);
            let literal = &line[start..offset(finish)];
            let formatted = word.to_ascii_lowercase().contains('f');
            let (plain, interpolated) = match literal.find('{').filter(|_| formatted) {
                Some(brace) => literal.split_at(brace),
                None => (literal, ""),
            };
            push(&mut spans, plain, Role::String);
            push(&mut spans, interpolated, Role::Code);
            index = finish;
            continue;
        }
        let called = characters[end..].iter().find(|(_, next)| *next != ' ').is_some_and(|(_, next)| *next == '(');
        let role = if LITERALS.contains(&word) || word.starts_with(|letter: char| letter.is_ascii_digit()) {
            Role::Literal
        } else if STORAGE.contains(&word) {
            Role::Storage
        } else if KEYWORDS.contains(&word) {
            Role::Keyword
        } else if TYPES.contains(&word) || word.starts_with(char::is_uppercase) {
            Role::Type
        } else if called {
            Role::Function
        } else {
            Role::Code
        };
        push(&mut spans, word, role);
        index = end;
    }
    spans
}

fn is_quote(character: char) -> bool {
    matches!(character, '"' | '\'' | '`')
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn string_end(characters: &[(usize, char)], open: usize) -> usize {
    let quote = characters[open].1;
    let mut index = open + 1;
    while index < characters.len() && characters[index].1 != quote {
        index += if characters[index].1 == '\\' { 2 } else { 1 };
    }
    (index + 1).min(characters.len())
}

fn push(spans: &mut Vec<Span>, text: &str, role: Role) {
    let style = Style::new().fg(role);
    match spans.last_mut() {
        Some(last) if last.style == style => last.text.push_str(text),
        _ => spans.push(Span::new(text, style)),
    }
}
