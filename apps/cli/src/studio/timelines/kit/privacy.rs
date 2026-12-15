use regex::Regex;
use std::sync::LazyLock;

pub(super) fn sensitive(text: &str) -> bool {
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)
        [@\\] | \p{Cf} | [\p{Cc}&&[^\n]]
        | \d\s*°\s*(?:\d|[NSEW]\b) | \d+\s*(?-i:[NSEW])\s*[,;\s]\s*\d+
        | \d{1,3}[.,]\d+\s*[,;\s]\s*[-+]?\d{1,3}[.,]\d+
        | \b[NSEW]\s*\d{1,3}\s+\d{1,2}\s+\d{1,2}\b
        | \b[23456789CFGHJMPQRVWX]{2,8}\+[23456789CFGHJMPQRVWX]{2,}\b
        | \b\d{2}-\d{3}\s+\pL{2,}
        | \b(?:gps|latitude|longitude|pesel|password|hasło|adres|address|token)\b
        | \bsecret\s*[:=]
        | \b(?:lat|lon|lng|geo|pin|telefon|phone)\s*[:=\d]
        | \b(?:ul|al)\.\s*\pL | \b(?:ulica|aleja|plac|przy)\s+\pL+(?:\s+\pL+){0,2}\s+\d
        | \b(?-i:\p{Lu}\p{Ll}+(?:ska|cka|owa|ego|iej|uga|na)|\p{Lu}\p{Ll}+\s+\p{Lu}\p{Ll}+)\s+\d{1,3}\b
        | \b\d{1,5}\s+\pL+(?:\s+\pL+){0,2}\s+(?:st|rd|ave|ln|dr|street|road|avenue)\b
        | \b(?:street|road|avenue)\s+\d+\b
        | \b(?:api[_-]?key|passwd|passcode|kod\s+dostępu)\b
        | \b\w+\.(?:jpg|jpeg|mp4|mov|arw|dng|heic|wav|gpx|sqlite|json)\b
    ",
        )
        .unwrap()
    });
    static MEASURE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:km/h|m/s|mi/h)\b|\b\d{1,3},\d{3}\s+(?:m|km|ft)\b").unwrap()
    });
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:(?:0?[1-9]|[12]\d|3[01])[.-](?:0?[1-9]|1[0-2])[.-](?:19|20)\d{2}|(?:19|20)\d{2}-\d{2}-\d{2})\b").unwrap()
    });
    static NUMBERS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/|\d+[.,]\s*\d{3,}|(?:\d[\s().+-]*){7}").unwrap());
    // Test coordinate pairs before exempting dates and explicit measurements.
    PRIVATE.is_match(text)
        || NUMBERS.is_match(&DATE.replace_all(&MEASURE.replace_all(text, "unit"), "date"))
}

pub(super) fn ambiguous(text: &str) -> bool {
    static HINT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\b(?:street|road|avenue|secret|ulica|aleja)\b|°|\b\d{2}-\d{3}\b|\d[.,]\d{3}",
        )
        .unwrap()
    });
    HINT.is_match(text)
}

pub(super) fn private_lines<'a>(mut lines: impl Iterator<Item = &'a str>) -> bool {
    lines.any(sensitive)
}

pub(super) fn private_cues<'a>(lines: impl Iterator<Item = &'a str>) -> bool {
    let parts: Vec<_> = lines.collect();
    private_lines(parts.iter().copied())
        || sensitive(&parts.join("\n"))
        || sensitive(&parts.concat())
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
            "Długa 4",
            "Mieszkamy przy Długiej 4, 00-238 Warszawa",
            "00-238 Warszawa",
            "Hotel Bristol, Krakowskie Przedmieście 42",
            "Meet at GC22+22 Kraków",
            "849VCWC8+R9",
            "42 Main Street",
            "/Users/test/video",
            r"C:\Users\Private",
            "GPS: 52 N",
            "hasło: test",
            "clip.MOV",
            "51.\u{200b}12345",
        ] {
            assert!(sensitive(s), "{s}");
        }
        assert!(private_cues(["52.", "12345"].into_iter()));
        assert!(private_cues(["52.1", "2345"].into_iter()));
        assert!(private_cues(["+48 555", "333 222"].into_iter()));
        assert!(!sensitive(
            "Światło na śniegu od lat · Dzień 3\n#podróż #2026"
        ));
    }

    #[test]
    fn ordinary_travel_text_is_reviewable() {
        for text in [
            "Road trip along the coast",
            "Street food in Hanoi",
            "The secret beach",
            "It was 30° at noon",
            "We climbed 1,200 m",
            "120 km/h",
            "Lato 14.06.2025",
            "Road Trip 2025",
            "Dzień 2 w 3 miastach",
            "2026-12-15",
        ] {
            assert!(!sensitive(text), "{text}");
        }
        assert!(!private_lines(["Wakacje 2025", "2026"].into_iter()));
        assert!(ambiguous("Street food in Hanoi"));
        assert!(ambiguous("Lato 14.06.2025"));
    }
}
