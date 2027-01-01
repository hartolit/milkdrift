pub fn key(text: &str) -> String {
    text.trim().to_ascii_lowercase()
}

pub fn find<'a>(entries: &'a [(&str, &str)], query: &str) -> Option<&'a str> {
    entries
        .iter()
        .find(|(name, _)| key(name) == query)
        .map(|(_, value)| *value)
}
