use regex::Regex;
use std::sync::LazyLock;

pub(super) fn sensitive(text: &str) -> bool {
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)
        [@\\/] | \p{Cf} | [\p{Cc}&&[^\n]]
        | \d+[.,]\s*\d{3,} | \d\s*° | \d+\s*[NSEW]\s*[,;\s]\s*\d+
        | \d{1,3}[.,]\d{1,2}\s*[,;\s]\s*[-+]?\d{1,3}[.,]\d+
        | \b[NSEW]\s*\d{1,3}\s+\d{1,2}\s+\d{1,2}\b
        | (?:\d[\s().+-]*){7}
        | \b(?:gps|latitude|longitude|pesel|password|hasło|adres|address|token|secret)\b
        | \b(?:lat|lon|lng|geo|pin|telefon|phone)\s*[:=\d]
        | \b(?:ul|al)\.\s*\pL | \b(?:ulica|aleja|street|avenue|road)\b
        | \b\d{1,5}\s+\pL+\s+(?:st|rd|ave|ln|dr)\b
        | \b(?:api[_-]?key|passwd|passcode|kod\s+dostępu)\b
        | \b\w+\.(?:jpg|jpeg|mp4|mov|arw|dng|heic|wav|gpx|sqlite|json)\b
    ",
        )
        .unwrap()
    });
    PRIVATE.is_match(text)
}

pub(super) fn private_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> bool {
    let parts: Vec<_> = lines.into_iter().collect();
    sensitive(&parts.join("\n")) || sensitive(&parts.concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_private_copy_and_split_cues() {
        for s in [
            "52.23456, 20.99992",
            "52,2345 N",
            "52.23, 21.01",
            "N 52 13 01 E 21 01 04",
            "42 Main St",
            "51° 12′ 20″ N",
            "abc@example.org",
            "+48 555 111 222",
            "ul. Długa 4",
            "/Users/test/video",
            r"C:\Users\Private",
            "GPS: 52 N",
            "hasło: test",
            "clip.MOV",
            "51.\u{200b}12345",
        ] {
            assert!(sensitive(s), "{s}");
        }
        assert!(private_lines(["52.", "12345"]));
        assert!(private_lines(["+48 555", "333 222"]));
        assert!(!sensitive(
            "Światło na śniegu od lat · Dzień 3\n#podróż #2026"
        ));
    }
}
