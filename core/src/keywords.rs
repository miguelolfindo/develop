//! A photo's own keywords: adding them, taking them off, and putting together what was done to
//! them on different devices.
//!
//! The edit file's `keywords` line has them. Beside it, a `keyword` line for each word that was
//! added or taken off says when, so a word taken off on one device isn't brought back by another
//! that still had it, and the newest change to each word counts. Apps from before these lines
//! (0.6.6 and earlier) keep them as they are. A `keyword` line counts only while the `keywords`
//! line agrees with it: such an app may have changed that since.

use crate::dvlp::clean_words;
use crate::phone::EditFile;

const LINE: &str = "keyword\t";

/// A keyword added (`on`) or taken off, and when (seconds since 1970).
#[derive(Clone, Debug, PartialEq)]
struct Change {
    word: String,
    time: u64,
    on: bool,
}

impl Change {
    fn read(line: &str) -> Option<Change> {
        let mut f = line.strip_prefix(LINE)?.splitn(3, '\t');
        let (time, on, word) = (f.next()?.trim().parse().ok()?, f.next()?, f.next()?);
        let word = clean_words([word.to_owned()]).pop()?;
        Some(Change { word, time, on: match on { "on" => true, "off" => false, _ => return None } })
    }

    fn line(&self) -> String {
        format!("{LINE}{}\t{}\t{}", self.time, if self.on { "on" } else { "off" }, self.word)
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn has(words: &[String], word: &str) -> bool {
    words.iter().any(|w| same(w, word))
}

/// The newest change to a word, among the lines of an edit file.
fn newest(lines: &[String], word: &str) -> Option<Change> {
    lines.iter().filter_map(|l| Change::read(l)).filter(|c| same(&c.word, word)).max_by_key(|c| c.time)
}

/// When a word became what it is (on the photo or not), if known.
fn since(words: &[String], lines: &[String], word: &str) -> Option<u64> {
    newest(lines, word).filter(|c| c.on == has(words, word)).map(|c| c.time)
}

/// Whether these lines of an edit file say anything about a photo's keywords.
pub fn any_change(lines: &[String]) -> bool {
    lines.iter().any(|l| Change::read(l).is_some())
}

/// Someone changed a photo's keywords from `before` to `after` just now: note it among the edit
/// file's lines (`Sidecar::other`, `EditFile::other`).
pub fn note_change(lines: &mut Vec<String>, before: &[String], after: &[String]) {
    let off = before.iter().filter(|w| !has(after, w)).map(|w| (w, false));
    let on = after.iter().filter(|w| !has(before, w)).map(|w| (w, true));
    for (word, on) in off.chain(on) {
        // Later than the change they saw in any case, also when a clock was wrong.
        let time = crate::clock::now().max(newest(lines, word).map_or(0, |c| c.time.saturating_add(1)));
        lines.retain(|l| !Change::read(l).is_some_and(|c| same(&c.word, word)));
        lines.push(Change { word: word.clone(), time, on }.line());
    }
}

/// The keywords of a photo changed in two places, each given as its keywords and its file's
/// lines, and the `keyword` lines to write for them. The newest change to each word counts. When
/// it isn't known which that is: what changed since `base` (the keywords both began with), or
/// without it, a word stays unless one side says it was taken off.
pub fn merged(ours: (&[String], &[String]), theirs: (&[String], &[String]), base: Option<&[String]>) -> (Vec<String>, Vec<String>) {
    let noted = ours.1.iter().chain(theirs.1).filter_map(|l| Change::read(l)).map(|c| c.word);
    let mut all: Vec<String> = Vec::new();
    for word in ours.0.iter().chain(theirs.0).cloned().chain(noted) {
        if !has(&all, &word) {
            all.push(word);
        }
    }
    let (mut words, mut lines) = (Vec::new(), Vec::new());
    for word in all {
        let sides = [ours, theirs].map(|(w, l)| (has(w, &word), since(w, l, &word)));
        let time_of = |on: bool| sides.iter().filter(|s| s.0 == on).filter_map(|s| s.1).max();
        let on = if sides[0].0 == sides[1].0 {
            sides[0].0
        } else {
            match (time_of(true), time_of(false), base) {
                (Some(on), Some(off), _) => on >= off,
                (_, _, Some(base)) => !has(base, &word),
                (_, off, None) => off.is_none(),
            }
        };
        if let Some(time) = time_of(on) {
            lines.push(Change { word: word.clone(), time, on }.line());
        }
        if on {
            words.push(word);
        }
    }
    (clean_words(words), lines)
}

/// An edit file's lines without those `merged` writes anew.
pub fn without_changes(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().filter(|l| Change::read(l).is_none()).collect()
}

/// The keywords in what someone typed: commas (or line breaks) part them. Spaces around them and
/// repeats go; capitals stay as typed.
pub fn typed_keywords(typed: &str) -> Vec<String> {
    clean_words(typed.split([',', '\n']).map(str::to_owned))
}

/// Add the keywords someone typed or tapped to a photo's edit file (commas for several). One it
/// has already, in whatever capitals, isn't added again.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn add_keywords(mut file: EditFile, typed: String) -> EditFile {
    let before = file.keywords.clone();
    for word in typed_keywords(&typed) {
        if !has(&file.keywords, &word) {
            file.keywords.push(word);
        }
    }
    note_change(&mut file.other, &before, &file.keywords);
    file
}

/// Take a keyword off a photo's edit file, for good on every device. For a photo on the server,
/// give the file to `ServerCopy.edited` as after any edit: that also keeps the word from coming
/// back as an automatic one.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn take_off_keyword(mut file: EditFile, word: String) -> EditFile {
    let before = file.keywords.clone();
    file.keywords.retain(|w| !same(w, &word));
    note_change(&mut file.other, &before, &file.keywords);
    file
}

/// A change to keywords made on many photos at once: every word in `take` goes, and `put` comes
/// where the first of them was. Renaming a word, joining some into one, or (without `put`)
/// removing one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WordChange {
    pub take: Vec<String>,
    pub put: Option<String>,
}

impl WordChange {
    /// One word less, or another in its place. None when what was typed is no word, or the same.
    pub fn new(take: Vec<String>, typed: Option<&str>) -> Option<WordChange> {
        let put = match typed {
            Some(typed) => Some(one_word(typed)?),
            None => None,
        };
        let same_word = put.is_some() && take.iter().all(|t| Some(t) == put.as_ref());
        (!take.is_empty() && !same_word).then_some(WordChange { take, put })
    }

    /// The keywords of a photo that has `have` after this change. None when it has none of the
    /// words, or they are as wanted already.
    pub fn applied(&self, have: &[String]) -> Option<Vec<String>> {
        if !have.iter().any(|w| has(&self.take, w)) {
            return None;
        }
        let mut put = self.put.as_ref();
        // (The new word is written as it was typed, also where the photo had it already.)
        let taken = |w: &String| has(&self.take, w) || self.put.as_ref().is_some_and(|p| same(p, w));
        let words: Vec<String> = have.iter().filter_map(|w| if taken(w) { put.take().cloned() } else { Some(w.clone()) }).collect();
        (words != have).then_some(words)
    }

    /// The words this takes away for good, not only to write them another way.
    pub fn gone(&self) -> impl Iterator<Item = &String> {
        self.take.iter().filter(|t| !self.put.as_ref().is_some_and(|p| same(p, t)))
    }
}

/// The one keyword in what someone typed (a comma would part it in two). None without any.
pub fn one_word(typed: &str) -> Option<String> {
    clean_words([typed.replace(',', " ").split_whitespace().collect::<Vec<_>>().join(" ")]).pop()
}

/// The text of a photo's edit file (`text`; "" for a photo without one) with these keywords. All
/// else it says stays as it is.
pub fn with_keywords(text: &str, words: &[String]) -> String {
    use crate::dvlp::{parse_sidecar, SIDECAR_HEADER};
    let before = parse_sidecar(text).keywords;
    let mut lines: Vec<String> = text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("keywords\t")).map(str::to_owned).collect();
    if lines.is_empty() {
        lines.push(SIDECAR_HEADER.to_owned());
    }
    if !words.is_empty() {
        lines.push(format!("keywords\t{}", words.join("\t")));
    }
    note_change(&mut lines, &before, words);
    lines.join("\n") + "\n"
}

/// What Develop server lists in the `features` of `GET /v1/hello` when a keyword taken off on a
/// phone stays off.
pub const FEATURE: &str = "keywords_off";

/// Why keywords can't be taken off a photo on the server, to show below them in place of their
/// ×; none when they can. `features`: as the server last listed them. (Adding always works, and
/// so does taking keywords off the phone's own photos.)
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn keywords_stay_on(features: Vec<String>) -> Option<String> {
    (!features.iter().any(|f| f == FEATURE)).then(|| "To take keywords off here, update Develop server.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dvlp::{holds_phone_edit, is_edit_file, parse_sidecar, with_phone_edit, SIDECAR_HEADER};
    use crate::phone::{merge_offline_edit, read_edits, starting_edits, write_edits};

    fn file(lines: &str) -> String {
        format!("{SIDECAR_HEADER}\n{lines}")
    }

    fn words(text: &str) -> Vec<String> {
        parse_sidecar(text).keywords
    }

    fn off(text: &str, word: &str) -> String {
        write_edits(take_off_keyword(read_edits(text.into()).unwrap(), word.into())).unwrap()
    }

    fn on(text: &str, typed: &str) -> String {
        write_edits(add_keywords(read_edits(text.into()).unwrap(), typed.into())).unwrap()
    }

    #[test]
    fn a_word_changed_everywhere() {
        let w = |all: &[&str]| all.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let change = |take: &[&str], put: Option<&str>| WordChange::new(w(take), put).unwrap();
        let rename = change(&["xmas"], Some(" Christmas "));
        assert_eq!(rename.applied(&w(&["snow", "XMAS", "sea"])), Some(w(&["snow", "Christmas", "sea"])), "in its place");
        assert_eq!(rename.applied(&w(&["christmas", "snow", "xmas"])), Some(w(&["Christmas", "snow"])), "once, as typed");
        assert_eq!(rename.applied(&w(&["snow", "Christmas"])), None, "photos without the old word are left alone");
        assert_eq!(change(&["xmas", "noel"], Some("Christmas")).applied(&w(&["noel", "xmas"])), Some(w(&["Christmas"])));
        assert_eq!(change(&["xmas"], None).applied(&w(&["xmas"])), Some(vec![]));
        let capitals = change(&["xmas"], Some("Xmas"));
        assert_eq!(capitals.applied(&w(&["xmas"])), Some(w(&["Xmas"])));
        assert_eq!((capitals.gone().count(), rename.gone().count()), (0, 1));
        assert!(WordChange::new(w(&["xmas"]), Some("xmas")).is_none() && WordChange::new(w(&["xmas"]), Some(" , ")).is_none());
        assert_eq!(one_word("Christmas, 2026").as_deref(), Some("Christmas 2026"));

        // In the file, only the keywords change, and the old word doesn't come back from a phone.
        let old = file("rating\t3\nkeywords\txmas\tsnow\npeople\tAnna\nsomething new\t1\n");
        let new = with_keywords(&old, &rename.applied(&words(&old)).unwrap());
        assert_eq!(words(&new), ["Christmas", "snow"]);
        for line in ["rating\t3\n", "people\tAnna\n", "something new\t1\n"] {
            assert!(new.contains(line), "{new}");
        }
        let phone = parse_sidecar(&old);
        let (all, _) = merged((&words(&new), &parse_sidecar(&new).other), (&phone.keywords, &phone.other), None);
        assert_eq!(all, ["Christmas", "snow"]);
        let first = with_keywords("", &w(&["sea"]));
        assert!(is_edit_file(&first) && words(&first) == ["sea"]);
    }

    #[test]
    fn typing_and_taking_off() {
        assert_eq!(typed_keywords(" Beach,red car,, beach\nSea "), ["Beach", "red car", "Sea"]);
        let text = on(&file("keywords\tsea\n"), "SEA, Dog, café");
        assert_eq!(words(&text), ["sea", "Dog", "café"]);
        assert_eq!(text.matches("keyword\t").count(), 2, "nothing to note for the one it had");
        let text = off(&text, "CAFÉ");
        assert_eq!(words(&text), ["sea", "Dog"]);
        assert_eq!(text.matches("café").count(), 1);
        // The only thing it said: still something to send.
        assert!(is_edit_file(&off(&file("keywords\tsea\n"), "sea")));
        assert!(!is_edit_file(&file("")));
        assert!(keywords_stay_on(vec!["search".into()]).is_some());
        assert_eq!(keywords_stay_on(vec![FEATURE.into()]), None);
    }

    #[test]
    fn a_keyword_taken_off_on_a_phone_stays_off() {
        // With the same edit of the photo, with none, and with another edit.
        let (plain, other) = (starting_edits(5200.0, false), starting_edits(4000.0, false));
        for (ours, theirs) in [(plain.clone(), plain.clone()), (file(""), file("")), (plain, other)] {
            let (ours, theirs) = (ours + "keywords\tsea\tdog\n", theirs + "keywords\tsea\tdog\n");
            let phone = off(&theirs, "sea");
            let taken = with_phone_edit(&ours, &phone, "Phone", 10, "PC").unwrap();
            assert_eq!(words(&taken), ["dog"]);
            assert!(holds_phone_edit(&taken, &phone, "Phone", 10));
            // Another phone that still had it sends its edit.
            assert_eq!(words(&with_phone_edit(&taken, &on(&theirs, "boat"), "Tablet", 20, "PC").unwrap()), ["dog", "boat"]);
            // Added again on the computer: that is newer than the phone's edit, seen again or not.
            let again = on(&taken, "Sea");
            assert_eq!(words(&again), ["dog", "Sea"]);
            assert!(holds_phone_edit(&again, &phone, "Phone", 10));
            if let Some(t) = with_phone_edit(&again, &phone, "Phone", 30, "PC") {
                assert_eq!(words(&t), ["dog", "Sea"]);
            }
        }
    }

    #[test]
    fn taken_off_on_the_computer_stays_off_when_a_phone_still_has_it() {
        let phone = file("rating\t3\nkeywords\tsea\tdog\n");
        let ours = off(&file("keywords\tsea\tdog\n"), "sea");
        assert_eq!(words(&with_phone_edit(&ours, &phone, "Phone", 10, "PC").unwrap()), ["dog"]);
        // Nobody says it was taken off: both sides' words, as before.
        assert_eq!(words(&with_phone_edit(&file("keywords\tdog\n"), &phone, "Phone", 10, "PC").unwrap()), ["dog", "sea"]);
    }

    #[test]
    fn a_line_the_keywords_dont_agree_with_does_not_count() {
        // An older app put the word back and left the line.
        let ours = file("keywords\tsea\nkeyword\t100\toff\tsea\n");
        assert_eq!(words(&ours), ["sea"]);
        assert_eq!(words(&with_phone_edit(&ours, &file("rating\t2\n"), "Phone", 10, "PC").unwrap()), ["sea"]);
        // Lines from two apps for one word: the newest. Damaged ones are kept and count for nothing.
        let ours = file("keyword\t100\ton\tsea\nkeyword\t300\toff\tsea\nkeyword\tsoon\toff\tdog\nkeywords\tdog\n");
        let taken = with_phone_edit(&ours, &file("keywords\tsea\nkeyword\t200\ton\tsea\n"), "Phone", 10, "PC").unwrap();
        assert_eq!(words(&taken), ["dog"]);
        assert!(taken.contains("keyword\tsoon") && !taken.contains("keyword\t100") && taken.contains("keyword\t300"));
    }

    #[test]
    fn changed_without_a_connection() {
        let merge = |base: &str, mine: &str, there: &str| {
            let once = merge_offline_edit(Some(base.into()), mine.into(), there.into(), "Phone".into(), 50).unwrap().text;
            let twice = merge_offline_edit(Some(base.into()), mine.into(), once.clone(), "Phone".into(), 60).unwrap().text;
            assert_eq!(words(&once), words(&twice), "again changes nothing");
            once
        };
        let base = file("rating\t1\nkeywords\tsea\tdog\n");
        let mine = off(&base, "sea");
        let sent = merge(&base, &mine, &on(&base, "boat"));
        assert_eq!(words(&sent), ["dog", "boat"]);
        // The computer still has it when the merged edit arrives there.
        assert_eq!(words(&with_phone_edit(&base, &sent, "Phone", 70, "PC").unwrap()), ["dog", "boat"]);
        // Taken off and put back elsewhere after it was taken off here, and the other way round.
        let later = |text: &str| text.replace("keywords\tdog\n", "keywords\tdog\tsea\n").lines().map(|l| if l.starts_with(LINE) { format!("{LINE}{}\ton\tsea\n", u64::MAX / 2) } else { format!("{l}\n") }).collect::<String>();
        assert_eq!(words(&merge(&base, &mine, &later(&mine))), ["dog", "sea"]);
        let early = file("rating\t1\nkeywords\tdog\tsea\nkeyword\t5\ton\tsea\n");
        assert_eq!(words(&merge(&base, &mine, &early)), ["dog"]);
        // By an app that doesn't write when: as before.
        assert_eq!(words(&merge(&base, &file("rating\t1\nkeywords\tdog\tkite\n"), &on(&base, "boat"))), ["dog", "boat", "kite"]);
    }
}
