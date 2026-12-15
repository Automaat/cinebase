use regex::Regex;
use std::sync::LazyLock;

pub(super) fn sensitive(text: &str) -> bool {
    // Scan a separate view. Never rewrite approved text, including joined emoji.
    static INVISIBLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{Default_Ignorable_Code_Point}\p{Cf}\p{Mn}]+").unwrap());
    let visible = INVISIBLE.replace_all(text, "");
    let text = visible.as_ref();
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix)
        [@\\] | [\p{Cc}&&[^\n]]
        | \d\s*°\s*(?:\d|[NSEW]\b) | \d+\s*(?-i:[NSEW])\s*[,;\s]\s*\d+
        | \d{1,3}[.,]\d+\s*[,;\s]\s*[-+]?\d{1,3}[.,]\d+
        | \b[NSEW]\s*\d{1,3}\s+\d{1,2}\s+\d{1,2}\b
        | \b[23456789CFGHJMPQRVWX]{2,8}\+[23456789CFGHJMPQRVWX]{2,}\b
        | \b\d{2}-\d{3}\s+\pL{2,}
        | \b(?:gps|latitude|longitude|pesel|password|hasło|adres|address|token)\b
        | \bsecret\s*[:=]
        | \b(?:lat|lon|lng|geo|pin|telefon|phone)\s*[:=\d]
        | \b(?:ul|al)\.\s*\pL | \b(?:ulica|aleja|plac)\s+\pL+(?:\s+\pL+){0,2}\s+\d
        | \b(?:przy\s+(?-i:\p{Lu})\pL+|\pL+(?:ska|cka|owa|ego|iej|uga)|\pL+\s+Przedmieście)\s+\d{1,3}\b
        | \b\d{1,5}\s+\pL+(?:\s+\pL+){0,2}\s+(?:st|rd|ave|ln|dr|street|road|avenue)\b
        | \b(?:street|road|avenue)\s+\d+\b
        | \b(?:api[_-]?key|passwd|passcode|kod\s+dostępu)\b
        | \b\w+\.(?:jpg|jpeg|mp4|mov|arw|dng|heic|wav|gpx|sqlite|json)\b
    ",
        )
        .unwrap()
    });
    static MEASURE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:\b|\d)(?:km/h|m/s|mi/h)\b|\b\d{1,3},\d{3}\s+(?:m|km|ft)\b|\b\d{1,4}/\d{1,5}\b|\bf/\d{1,2}(?:[.,]\d{1,2})?\b",
        )
        .unwrap()
    });
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:(?:0?[1-9]|[12]\d|3[01])[.-](?:0?[1-9]|1[0-2])[.-](?:19|20)\d{2}|(?:19|20)\d{2}-\d{2}-\d{2})\b").unwrap()
    });
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/|\d+[.,]\s*\d{3,}").unwrap());
    static PHONE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\+?(?:\d[\s().+-]*){6,}\d").unwrap());
    // Test coordinate pairs before exempting dates and explicit measurements.
    if PRIVATE.is_match(text) {
        return true;
    }
    let units = MEASURE.replace_all(text, "unit");
    let scan = DATE.replace_all(&units, "date");
    NUMBERS.is_match(&scan)
        || PHONE.find_iter(&scan).any(|run| {
            let parts: Vec<_> = run.as_str().split_whitespace().collect();
            !matches!(parts.last(), Some(&"0" | &"1"))
                || parts.iter().any(|s| {
                    s.len() > 2 || s.starts_with('+') || (s.len() > 1 && s.starts_with('0'))
                })
                || !sequence(&parts)
        })
}

pub(super) fn ambiguous(text: &str) -> bool {
    static HINT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)\b(?:street|road|avenue|secret|ulica|aleja|przy)\b|°|\b\d{2}-\d{3}\b|\d[.,]\d{3}|(?-i:\p{Lu}\p{Ll}+)\s+\d{1,3}\b",
        )
        .unwrap()
    });
    HINT.is_match(text)
}

pub(super) fn private_lines<'a>(mut lines: impl Iterator<Item = &'a str>) -> bool {
    lines.any(sensitive)
}

// Compare all pairs on the same frame, including nonadjacent map labels.
pub(super) fn private_frame(labels: &[impl AsRef<str>]) -> bool {
    labels.iter().enumerate().any(|(i, label)| {
        let a = label.as_ref().trim();
        sensitive(a)
            || (!a.is_empty()
                && labels[i + 1..].iter().any(|other| {
                    let b = other.as_ref().trim();
                    !b.is_empty() && private_cues([a, b].into_iter())
                }))
    })
}

fn sequence(cards: &[&str]) -> bool {
    let numbers = || cards.iter().map(|s| s.parse::<u32>().unwrap_or(u32::MAX));
    (cards.len() >= 2 && numbers().all(|n| (1900..=2100).contains(&n)))
        || (cards.len() >= 3
            && numbers()
                .zip(numbers().skip(1))
                .all(|(a, b)| a <= 60 && a.checked_sub(1) == Some(b)))
}

pub(super) fn private_cues<'a>(lines: impl Iterator<Item = &'a str>) -> bool {
    let mut parts: Vec<_> = lines.collect();
    if private_lines(parts.iter().copied()) {
        return true;
    }
    // A year sequence or a countdown separates adjacent fragments of speech.
    for run in parts.split_mut(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit())) {
        if sequence(run) {
            run.fill("|");
        }
    }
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
    fn scan_visible_groups_and_invisible_numeric_separators() {
        assert!(private_frame(&["52.23", "21.01"]));
        assert!(private_frame(&["Trasa", "52.23", "Port", "21.01"]));
        assert!(!private_frame(&["Lofoten Day 3", "Part 1/2"]));
        for mark in ['\u{034f}', '\u{fe0f}', '\u{0301}', '\u{200d}'] {
            assert!(sensitive(&format!("52.2{mark}345, 21.0{mark}123")));
            assert!(sensitive(&format!("+48 5{mark}55 1{mark}11 222")));
        }
        assert!(!private_cues(
            ["Start", "7", "6", "5", "4", "3", "2", "1", "Koniec"].into_iter()
        ));
        assert!(!private_cues(["2019", "2020"].into_iter()));
        assert!(private_cues(
            ["5", "5", "5", "1", "2", "3", "4"].into_iter()
        ));
    }

    #[test]
    fn allow_photography_and_inline_counts_without_hiding_private_values() {
        for safe in [
            "Migawka 1/250 s",
            "f/2.8",
            "f/2.8 i 1/60",
            "Sezon 2025/26",
            "10 9 8 7 6 5 4 3 2 1 0",
            "Za chwilę 7 6 5 4 3 2 1 start",
        ] {
            assert!(!sensitive(safe), "{safe}");
            for private in ["+48 555 111 222", "52.2345, 21.0123", "/Users/test/video"] {
                assert!(sensitive(&format!("{safe} · {private}")));
            }
        }
        assert!(sensitive("9 8 7 6 5 4 3 1"));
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
            "Lofoten Day 3",
            "Road Trip 2",
            "Vienna 2",
            "Dzień przy plaży 3",
            "Part 1/2",
            "Open 24/7",
            "120km/h",
            "Rodzinny wyjazd 👨‍👩‍👧 #lofoten",
            "Zakochani ❤️‍🔥",
            "Lofoten 🏳️‍🌈",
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
