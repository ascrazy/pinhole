//! Names, phone numbers and websites: tidying what a sign says, and comparing it with a tag.

/// Lower case letters and digits only, without accents.
fn plain(text: &str) -> String {
    let letter = |c: char| match c {
        'ą' | 'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
        'ć' | 'č' | 'ç' => 'c',
        'ę' | 'é' | 'è' | 'ë' | 'ê' | 'ě' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ł' => 'l',
        'ń' | 'ñ' | 'ň' => 'n',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' | 'ø' => 'o',
        'ś' | 'š' => 's',
        'ú' | 'ù' | 'ü' | 'û' | 'ů' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    };
    text.to_lowercase()
        .chars()
        .map(letter)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Likeness {
    /// Only capitals, accents, spaces or punctuation differ.
    Same,
    /// One contains the other, such as "Empik" and "Papiernik by Empik".
    Part,
    /// A letter or two differ, so one of them may be misspelled.
    Spelling,
    Different,
}

pub fn likeness(sign: &str, tag: &str) -> Likeness {
    let (a, b) = (plain(sign), plain(tag));
    if a == b {
        return Likeness::Same;
    }
    if a.is_empty() || b.is_empty() {
        return Likeness::Different;
    }
    let shorter = a.len().min(b.len());
    if shorter >= 3 && (a.contains(&b) || b.contains(&a)) {
        // "Bubbella" and "Bubbellas" are closer to a misspelling than to a part.
        return if a.len().abs_diff(b.len()) <= 1 && shorter >= 6 {
            Likeness::Spelling
        } else {
            Likeness::Part
        };
    }
    if shorter >= 5 && distance(&a, &b) <= 1 + shorter / 10 {
        return Likeness::Spelling;
    }
    Likeness::Different
}

/// How many letters must be added, removed or replaced.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (corner + usize::from(x != *y))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            corner = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// "BUCZERIA WARSZAWSKA" becomes "Buczeria Warszawska". True if it was changed: capitals on a
/// sign are often only decoration, but some names really are abbreviations.
pub fn without_capitals(name: &str) -> (String, bool) {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let letters = name.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 4 || name.chars().any(char::is_lowercase) {
        return (name, false);
    }
    let mut start = true;
    let mut quiet = String::new();
    for c in name.chars() {
        if start {
            quiet.push(c);
        } else {
            quiet.extend(c.to_lowercase());
        }
        // "CUT'N'ROLL" becomes "Cut'n'roll", which is closer than "Cut'N'Roll".
        start = !(c.is_alphanumeric() || c == '\'' || c == '’');
    }
    (quiet, true)
}

/// Polish area codes. Mobile numbers are written in threes, and landlines after their area code.
const AREA_CODES: &[&str] = &[
    "12", "13", "14", "15", "16", "17", "18", "22", "23", "24", "25", "29", "32", "33", "34", "41",
    "42", "43", "44", "46", "48", "52", "54", "55", "56", "58", "59", "61", "62", "63", "65", "67",
    "68", "71", "74", "75", "76", "77", "81", "82", "83", "84", "85", "86", "87", "89", "91", "94",
    "95",
];

/// The digits that identify a number, with the country code.
fn digits(phone: &str) -> Option<String> {
    let phone = phone.trim();
    let all: String = phone.chars().filter(char::is_ascii_digit).collect();
    let foreign = phone.starts_with('+') || phone.starts_with("00");
    let all = all.trim_start_matches("00").to_owned();
    match all.len() {
        // A Polish number without its country code.
        9 if !foreign => Some(format!("48{all}")),
        8..=15 if foreign || all.starts_with("48") => Some(all),
        _ => None,
    }
}

/// In international form. None if it cannot be a complete number.
pub fn phone(sign: &str) -> Option<String> {
    let all = digits(sign)?;
    let Some(rest) = all.strip_prefix("48").filter(|rest| rest.len() == 9) else {
        return Some(format!("+{all}"));
    };
    let groups: &[usize] = if AREA_CODES.contains(&&rest[..2]) {
        &[2, 3, 2, 2]
    } else {
        &[3, 3, 3]
    };
    let mut at = 0;
    let mut written = "+48".to_owned();
    for length in groups {
        written += " ";
        written += &rest[at..at + length];
        at += length;
    }
    Some(written)
}

/// Whether one of the numbers in a tag is this one.
pub fn has_phone(tag: &str, sign: &str) -> bool {
    let wanted = digits(sign);
    wanted.is_some() && tag.split([';', ',']).any(|one| digits(one) == wanted)
}

/// `https://example.org/path` from whatever the sign says. None if it is not a web address.
pub fn website(sign: &str) -> Option<String> {
    let sign = sign.trim();
    let lower = sign.to_lowercase();
    let (scheme, rest) = match () {
        () if lower.starts_with("https://") => ("https", &sign[8..]),
        () if lower.starts_with("http://") => ("http", &sign[7..]),
        () => ("https", sign),
    };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.to_lowercase();
    let label = |part: &str| {
        !part.is_empty()
            && !part.starts_with('-')
            && !part.ends_with('-')
            && part.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    let mut parts = host.split('.');
    let top = parts.next_back()?;
    let usable = top.len() >= 2
        && top.chars().all(char::is_alphabetic)
        && host.contains('.')
        && parts.all(label)
        && !path.contains(char::is_whitespace);
    usable.then(|| format!("{scheme}://{host}{}", path.trim_end_matches('/')))
}

/// Whether a tag leads to the same address, whatever the scheme and `www.`.
pub fn same_website(tag: &str, sign: &str) -> bool {
    let bare = |address: &str| {
        let address = website(address)?;
        let (_, rest) = address.split_once("://")?;
        Some(rest.trim_start_matches("www.").to_lowercase())
    };
    let (Some(tag), Some(sign)) = (bare(tag), bare(sign)) else {
        return false;
    };
    // A sign shows the start page, and a tag may lead to the page of this very branch.
    tag == sign
        || tag
            .strip_prefix(&sign)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_compared_by_their_letters() {
        for (sign, tag, expected) in [
            ("WARZYWOŻERCY", "Warzywożercy", Likeness::Same),
            ("Nails & Face", "nails&face", Likeness::Same),
            ("Empik", "Papiernik by Empik", Likeness::Part),
            ("FRYZJER HAIRCUT EXPRESS", "Haircut Express", Likeness::Part),
            ("BUBBELLA", "Bubella", Likeness::Spelling),
            (
                "Buczeria Warszawska",
                "Boucherie de Varsovie",
                Likeness::Different,
            ),
            ("Lidl", "Aldi", Likeness::Different),
            ("", "Aldi", Likeness::Different),
        ] {
            assert_eq!(likeness(sign, tag), expected, "{sign} / {tag}");
        }
    }

    #[test]
    fn capitals_are_toned_down() {
        for (sign, expected, changed) in [
            ("BUCZERIA  WARSZAWSKA", "Buczeria Warszawska", true),
            ("CUT'N'ROLL", "Cut'n'roll", true),
            ("ŻABKA", "Żabka", true),
            ("ModoMania", "ModoMania", false),
            ("PKO", "PKO", false),
            ("H&M", "H&M", false),
        ] {
            assert_eq!(without_capitals(sign), (expected.to_owned(), changed));
        }
    }

    #[test]
    fn phone_numbers_become_international() {
        for (sign, expected) in [
            ("48 799 111 997", Some("+48 799 111 997")),
            ("tel. 22 211 34 88", Some("+48 22 211 34 88")),
            ("(22) 211-34-88", Some("+48 22 211 34 88")),
            ("+48 736811808", Some("+48 736 811 808")),
            ("0048 736 811 808", Some("+48 736 811 808")),
            ("+49 30 1234567", Some("+49301234567")),
            ("112", None),
            ("19 115", None),
        ] {
            assert_eq!(phone(sign).as_deref(), expected, "{sign}");
        }
        assert!(has_phone(
            "+48 222 113 488;+48 882 005 773;",
            "22 211 34 88"
        ));
        assert!(!has_phone("+48 222 113 489", "22 211 34 88"));
        assert!(!has_phone("unknown", "none"));
    }

    #[test]
    fn websites_are_recognised() {
        for (sign, expected) in [
            ("www.Rehafit.waw.pl", Some("https://www.rehafit.waw.pl")),
            ("wawaDRUK.pl", Some("https://wawadruk.pl")),
            ("http://example.org/Menu/", Some("http://example.org/Menu")),
            ("bakery", None),
            ("@bakery", None),
            ("example.org and more", None),
            ("javascript:alert(1)", None),
            ("user:pw@example.org", None),
            ("127.0.0.1", None),
        ] {
            assert_eq!(website(sign).as_deref(), expected, "{sign}");
        }
        assert!(same_website(
            "https://rehafit.waw.pl/",
            "www.rehafit.waw.pl"
        ));
        assert!(same_website(
            "https://www.rossmann.pl/drogerie/Rydygiera-18",
            "rossmann.pl"
        ));
        assert!(!same_website(
            "https://rossmann.pl.evil.example",
            "rossmann.pl"
        ));
        assert!(!same_website("https://boucherie.pl", "buczeria.pl"));
    }
}
