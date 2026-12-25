//! Searching photos: by their people, keywords and file name, and by date, camera, lens and more.
//! The same rules for every app and Develop server, so a search finds the same photos everywhere.

/// One part of a search: a name or keyword picked from the suggestions (written in quotes),
/// or a word typed.
#[derive(Debug, PartialEq)]
pub enum Term {
    /// Must be one of the photo's people or keywords, whole (ignoring case).
    Exact(String),
    /// Must start a word of one of its people or keywords, or be part of its file name (written
    /// `plain`).
    Word(String),
}

/// Text as typed words are compared: small letters, without accents, so "jose" finds José and
/// "soren" finds Søren. A name picked from the suggestions keeps its accents (José and Jose can be
/// two people).
pub fn plain(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    use unicode_normalization::UnicodeNormalization;
    let mut out = String::with_capacity(text.len());
    // Taken apart, "é" is an e and an accent; put together again, what is left is as it was.
    for c in text.to_lowercase().nfd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).nfc() {
        match c {
            'ø' => out.push('o'),
            'ł' => out.push('l'),
            'đ' | 'ð' => out.push('d'),
            'ı' => out.push('i'),
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'þ' => out.push_str("th"),
            c => out.push(c),
        }
    }
    out
}

/// The parts of a search: "quoted names" and words.
pub fn terms(query: &str) -> Vec<Term> {
    let mut out = Vec::new();
    for (i, part) in query.split('"').enumerate() {
        if i % 2 == 1 {
            let phrase = part.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
            if !phrase.is_empty() {
                out.push(Term::Exact(phrase));
            }
        } else {
            out.extend(part.split_whitespace().map(|w| Term::Word(plain(w))));
        }
    }
    out
}

/// Whether a photo with this file name and these people and keywords has every part of a
/// search. A typed word matches from the start of a word ("tal" finds Talia, "talia" does not
/// find Natalia or Italian); a picked name matches only that name.
pub fn has_all(terms: &[Term], file_name: &str, tags: &[&String]) -> bool {
    if terms.is_empty() {
        return false;
    }
    let name = plain(file_name);
    terms.iter().all(|t| match t {
        Term::Exact(phrase) => tags.iter().any(|tag| tag.to_lowercase().split_whitespace().eq(phrase.split(' '))),
        Term::Word(w) => name.contains(w.as_str()) || tags.iter().any(|tag| has_word(tag, w)),
    })
}

/// Whether a word of `tag` starts with `word` (written `plain`).
pub fn has_word(tag: &str, word: &str) -> bool {
    plain(tag).split(|c: char| c.is_whitespace() || c == '-').any(|part| part.starts_with(word))
}

/// The fields of a search, each empty when it isn't used. A photo must fit all that are.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct Asked {
    /// As typed: see `terms`.
    pub words: String,
    /// The photo has all of these.
    pub people: Vec<String>,
    /// The photo has all of these.
    pub keywords: Vec<String>,
    /// Any of these.
    pub cameras: Vec<String>,
    /// Any of these.
    pub lenses: Vec<String>,
    /// Days ("2026-12-24"), both included.
    pub from: Option<String>,
    pub to: Option<String>,
    /// At least this many.
    pub stars: u8,
    pub raw: Option<bool>,
    pub edited: Option<bool>,
    /// Only this folder and those inside it (whoever searches picks the folders).
    pub folder: String,
    pub oldest_first: bool,
}

/// What a photo is matched by. `taken` starts with the day, "2026:12:24".
pub struct About<'a> {
    pub name: &'a str,
    pub people: &'a [String],
    pub keywords: &'a [String],
    /// Words found by looking at it: they count like its keywords.
    pub automatic: &'a [crate::library::Automatic],
    pub camera: &'a str,
    pub lens: &'a str,
    pub taken: &'a str,
    pub rating: u8,
    pub edited: bool,
    pub raw: bool,
}

/// `Asked`, made ready to match many photos.
pub struct Wanted {
    terms: Vec<Term>,
    people: Vec<String>,
    keywords: Vec<String>,
    cameras: Vec<String>,
    lenses: Vec<String>,
    from: Option<String>,
    to: Option<String>,
    stars: u8,
    raw: Option<bool>,
    edited: Option<bool>,
}

impl Asked {
    /// None when nothing is asked (a folder alone is not a search).
    pub fn wanted(&self) -> Option<Wanted> {
        let low = |v: &[String]| v.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        let day = |d: &Option<String>| d.as_ref().map(|d| d.trim().replace('-', ":")).filter(|d| !d.is_empty());
        let w = Wanted {
            terms: terms(&self.words),
            people: low(&self.people),
            keywords: low(&self.keywords),
            cameras: low(&self.cameras),
            lenses: low(&self.lenses),
            from: day(&self.from),
            to: day(&self.to),
            stars: self.stars,
            raw: self.raw,
            edited: self.edited,
        };
        let lists = w.people.len() + w.keywords.len() + w.cameras.len() + w.lenses.len() + w.terms.len();
        (lists > 0 || w.from.is_some() || w.to.is_some() || w.stars > 0 || w.raw.is_some() || w.edited.is_some()).then_some(w)
    }
}

impl Wanted {
    pub fn fits(&self, p: &About) -> bool {
        let has = |all: &[String], want: &String| all.iter().any(|a| a.to_lowercase() == *want);
        let day = p.taken.get(..10).unwrap_or("");
        p.rating >= self.stars
            && self.raw.map_or(true, |raw| raw == p.raw)
            && self.edited.map_or(true, |edited| edited == p.edited)
            && self.from.as_ref().map_or(true, |from| day >= from.as_str())
            && self.to.as_ref().map_or(true, |to| !day.is_empty() && day <= to.as_str())
            && (self.cameras.is_empty() || self.cameras.contains(&p.camera.to_lowercase()))
            && (self.lenses.is_empty() || self.lenses.contains(&p.lens.to_lowercase()))
            && self.people.iter().all(|w| has(p.people, w))
            && self.keywords.iter().all(|w| has(p.keywords, w) || p.automatic.iter().any(|a| a.word.to_lowercase() == *w))
            && (self.terms.is_empty() || has_all(&self.terms, p.name, &p.people.iter().chain(p.keywords).chain(p.automatic.iter().map(|a| &a.word)).collect::<Vec<_>>()))
    }
}

/// Compare names the way people read them: "IMG_9" before "IMG_10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (si, sj) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let strip = |s: &[u8]| {
                let zeros = s.iter().take_while(|&&c| c == b'0').count();
                s[zeros.min(s.len().saturating_sub(1))..].to_vec()
            };
            let (x, y) = (strip(&a[si..i]), strip(&b[sj..j]));
            let order = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
            if order != Ordering::Equal {
                return order;
            }
        } else {
            let order = a[i].to_ascii_lowercase().cmp(&b[j].to_ascii_lowercase());
            if order != Ordering::Equal {
                return order;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_need_not_be_typed() {
        let (jose, soren) = ("José Muñoz".to_owned(), "Søren Straße".to_owned());
        let has = |q: &str| has_all(&terms(q), "Fête.jpg", &[&jose, &soren]);
        for q in ["jose", "JOSÉ", "munoz soren", "strasse", "fete", "\"José Muñoz\"", "\"josé muñoz\"", "jose\u{301}"] {
            assert!(has(q), "{q}");
        }
        assert!(!has("\"jose munoz\""), "a picked name is that name");
        // Marks that make another letter in other scripts stay.
        assert_eq!(plain("ガ한Й"), "ガ한й".replace('й', "и"));
        assert_ne!(plain("ガ"), plain("カ"));
    }

    #[test]
    fn words_and_picked_names() {
        let (ana, beach) = ("Ana Maria".to_owned(), "Beach day".to_owned());
        let tags = [&ana, &beach];
        for (search, found) in [("ana", true), ("mar bea", true), ("\"ana maria\"", true), ("\"ana\"", false), ("each", false), ("dsc12", true), ("ana hill", false), (" ", false)] {
            assert_eq!(has_all(&terms(search), "DSC123.ARW", &tags), found, "{search}");
        }
    }
}
