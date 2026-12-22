//! What every search of the interface has in common: it makes no difference between capital and
//! small letters, or between letters with and without accents.

/// Small letters and the ones that only differ from them in an accent or another mark.
const MARKED: [(char, &str); 19] = [
    ('a', "àáâãäåāăą"),
    ('c', "çćĉċč"),
    ('d', "ď"),
    ('e', "èéêëēĕėęě"),
    ('g', "ĝğġģ"),
    ('h', "ĥ"),
    ('i', "ìíîïĩīĭį"),
    ('j', "ĵ"),
    ('k', "ķ"),
    ('l', "ĺļľ"),
    ('n', "ñńņň"),
    ('o', "òóôõöōŏő"),
    ('r', "ŕŗř"),
    ('s', "śŝşšș"),
    ('t', "ţťț"),
    ('u', "ùúûüũūŭůűų"),
    ('w', "ŵ"),
    ('y', "ýÿŷ"),
    ('z', "źżž"),
];

/// The text as it is compared: `Logística` is `logistica`. Both what is searched and where it is
/// searched have to go through here.
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        // An accent of its own, after its letter: how macOS writes file names.
        if ('\u{300}'..='\u{36f}').contains(&c) && out.ends_with(|c: char| c.is_ascii_alphabetic())
        {
            continue;
        }
        let plain = MARKED.iter().find(|(_, marked)| marked.contains(c));
        out.push(if c.is_ascii() {
            c
        } else {
            plain.map_or(c, |(plain, _)| *plain)
        });
    }
    out
}

/// The letters, small and capital, that `fold` turns into this one. For the searches that
/// something else does (git, a server) with a pattern.
pub fn marked(plain: char) -> impl Iterator<Item = char> {
    let found = MARKED.iter().find(|(letter, _)| *letter == plain);
    let small = found.map_or("", |(_, marked)| *marked).chars();
    small.flat_map(|c| std::iter::once(c).chain(c.to_uppercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capitals_and_accents_make_no_difference() {
        assert_eq!(fold("Logística"), "logistica");
        assert_eq!(fold("LOGI\u{301}STICA"), "logistica");
        assert_eq!(fold("Añadió ÇA, Über l'Àvia"), "anadio ca, uber l'avia");
        assert_eq!(fold("col·lecció €"), "col·leccio €");
        // Other alphabets only lose the capitals.
        assert_eq!(fold("Йод ガ"), "йод ガ");
    }

    #[test]
    fn every_marked_letter_folds_back() {
        for (plain, _) in MARKED {
            for c in marked(plain) {
                assert_eq!(fold(&c.to_string()), plain.to_string(), "{c}");
            }
        }
        assert!(marked('o').any(|c| c == 'Ó'));
        assert_eq!(marked('b').count(), 0);
    }
}
