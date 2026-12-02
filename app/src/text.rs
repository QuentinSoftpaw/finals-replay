//! Text normalisation and fuzzy matching tuned for OCR noise.

/// Uppercase, keep only A-Z/0-9, and fold common OCR confusions in names.
pub fn norm_alnum(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_uppercase())
        .collect()
}

/// Further fold characters OCR commonly confuses (O/0, I/1/L, S/5, B/8, Z/2).
pub fn fold_confusables(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '0' | 'Q' | 'D' => 'O',
            '1' | 'I' | 'L' | '|' | '!' => 'I',
            '5' => 'S',
            '8' => 'B',
            '2' => 'Z',
            '6' => 'G',
            _ => c,
        })
        .collect()
}

pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Similarity in 0..1 between two names after normalisation.
/// Most characters a club tag has.
const TAG_MAX: usize = 5;

pub fn name_similarity(a: &str, b: &str) -> f32 {
    let a = fold_confusables(&norm_alnum(strip_tag(a)));
    let b = fold_confusables(&norm_alnum(strip_tag(b)));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let sim = |a: &str, b: &str| 1.0 - levenshtein(a, b) as f32 / a.chars().count().max(b.chars().count()) as f32;
    let mut best = sim(&a, &b);
    // OCR often appends junk after a name (a misread "#1234" tag, an icon):
    // also compare against the start of the longer string.
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    if short.len() >= 4 && long.len() > short.len() + 1 {
        for extra in 0..=1 {
            let n = (short.chars().count() + extra).min(long.chars().count());
            let prefix: String = long.chars().take(n).collect();
            best = best.max(sim(short, &prefix) - 0.03);
        }
    }
    // A club tag glued on in front ("ÖÖRASPHX", "[BLL]RASPHX"): compare
    // against the end of the longer string too. Only a tag's worth: more
    // in front is another name run into this one ("SahS01 Shanky").
    let extra = long.chars().count().saturating_sub(short.chars().count());
    if short.chars().count() >= 5 && (2..=TAG_MAX).contains(&extra) {
        let n = short.chars().count();
        let suffix: String = long.chars().skip(long.chars().count() - n).collect();
        best = best.max(sim(short, &suffix) - 0.05);
    }
    best
}

/// Hue (degrees), saturation and value of an RGB colour.
pub fn hsv(c: [u8; 3]) -> (f32, f32, f32) {
    let r = c[0] as f32 / 255.0;
    let g = c[1] as f32 / 255.0;
    let b = c[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-6 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max < 1e-6 { 0.0 } else { d / max };
    (h, s, max)
}

/// Two text colours that are clearly the same team colour.
pub fn same_team_colour(a: [u8; 3], b: [u8; 3]) -> bool {
    let (ha, sa, va) = hsv(a);
    let (hb, sb, vb) = hsv(b);
    if sa < 0.3 || sb < 0.3 || va < 0.35 || vb < 0.35 {
        return false;
    }
    let dh = (ha - hb).abs();
    dh.min(360.0 - dh) < 22.0
}

/// Remove an Embark-style "#1234" discriminator.
pub fn strip_tag(s: &str) -> &str {
    match s.find('#') {
        Some(i) => &s[..i],
        None => s,
    }
}

/// Remove a "#1234" tag including OCR misreads of the "#": "Ä5084",
/// "TT2982", "T*21", "t!373", "Ü2982".
/// A world-HUD distance marker like "23m".
/// Capital I and lowercase l look the same in the game's caps font, so OCR
/// reads "FISHAREEFFlClENT": in a word otherwise all capitals, l is I.
pub fn caps_l_to_i(word: &str) -> String {
    let caps = word.chars().filter(|c| c.is_uppercase()).count();
    let other_lower = word.chars().any(|c| c.is_lowercase() && c != 'l');
    if caps >= 2 && !other_lower && word.contains('l') {
        word.replace('l', "I")
    } else {
        word.to_string()
    }
}

pub fn is_distance(s: &str) -> bool {
    // "29m", and "30M." with punctuation read around it.
    let s = s.trim_matches(|c: char| !c.is_alphanumeric());
    s.strip_suffix(['m', 'M']).map(|d| !d.is_empty() && d.chars().all(|c| c.is_ascii_digit())).unwrap_or(false)
}

pub fn strip_tag_fuzzy(s: &str) -> String {
    let s = strip_tag(s).trim();
    let chars: Vec<char> = s.chars().collect();
    // A non-ASCII letter (Ä, Å, Ü...) glued to the name followed by a
    // digit-like run is a misread "#1234" even when the digits are misread too
    // ("WAVSÅIS71", "DARINGRLGÜ111I").
    if let Some(i) = chars.iter().position(|c| matches!(c, 'Ä' | 'Å' | 'Ü' | 'Ö' | 'ä' | 'å' | 'ü' | 'ö' | '€')) {
        let tail: String = chars[i + 1..].iter().collect();
        let digitish = tail.chars().filter(|c| c.is_ascii_digit() || matches!(c, 'I' | 'l' | '|' | 'S' | 'O' | 'o' | 'B' | 'Z' | '?' | '!')).count();
        if i >= 3 && !tail.is_empty() && tail.chars().count() <= 6 && digitish * 2 >= tail.chars().count() {
            return chars[..i].iter().collect::<String>().trim().to_string();
        }
        if i >= 3 && tail.is_empty() {
            return chars[..i].iter().collect::<String>().trim().to_string();
        }
    }
    // Find a trailing run of 2-4 digits (optionally followed by junk).
    let mut end = chars.len();
    while end > 0 && !chars[end - 1].is_ascii_digit() && !chars[end - 1].is_alphabetic() {
        end -= 1;
    }
    let mut d = end;
    while d > 0 && chars[d - 1].is_ascii_digit() {
        d -= 1;
    }
    let digits = end - d;
    if !(2..=4).contains(&digits) || d == 0 {
        return s.to_string();
    }
    // What precedes the digits must look like a misread "#".
    let mut k = d;
    let mut marker = 0;
    while k > 0 && marker < 2 && matches!(chars[k - 1], 'Ä' | 'Ü' | 'Ö' | 'ä' | 'ü' | 'ö' | '€' | '*' | '!' | 'T' | 't' | '#' | '%' | '&' | '$' | '\'' | '"' | '\u{fffd}') {
        k -= 1;
        marker += 1;
    }
    // "#" is also misread as "W" ("CHICKENPARMW8678"): only trust that with a
    // full four-digit tag.
    if marker == 0 && digits == 4 && d >= 4 && chars[d - 1] == 'W' {
        return chars[..d - 1].iter().collect::<String>().trim().to_string();
    }
    // A two-letter name ("OHT*1330" is OH#1330) only before a whole tag
    // with a symbol for its "#".
    let symbol = chars[k..d].iter().any(|c| !c.is_alphabetic());
    if marker == 0 || k < 2 || (k < 3 && !(symbol && digits == 4)) {
        return s.to_string();
    }
    // A "#" read as a letter only with the whole four-digit tag: "t777" at
    // the end of "Anput777" is the name, a dropped digit there is rarer than
    // a name ending in a letter and numbers.
    let letters_only = chars[k..d].iter().all(|c| matches!(c, 'T' | 't'));
    if letters_only && digits < 4 {
        return s.to_string();
    }
    chars[..k].iter().collect::<String>().trim().to_string()
}

/// Best similarity of `name` against any contiguous run of 1..=3 words in `words`.
/// Returns (similarity, start_index, end_index_exclusive).
pub fn best_name_match(name: &str, words: &[&str]) -> (f32, usize, usize) {
    let mut best = (0.0f32, 0usize, 0usize);
    for i in 0..words.len() {
        let mut joined = String::new();
        for j in i..(i + 3).min(words.len()) {
            joined.push_str(words[j]);
            let s = name_similarity(name, &joined);
            if s > best.0 {
                best = (s, i, j + 1);
            }
        }
    }
    best
}

/// Parse an integer from OCR text like "12", "$12,500", "1 2", "O" (as 0).
pub fn parse_int(s: &str) -> Option<i64> {
    let t: String = s
        .chars()
        .filter(|c| !matches!(c, ',' | '.' | '$' | ' ' | '\''))
        .map(|c| match c {
            'O' | 'o' | 'D' => '0',
            'l' | 'I' | '|' => '1',
            'S' => '5',
            'B' => '8',
            _ => c,
        })
        .collect();
    if t.is_empty() || t.len() > 9 || !t.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}

/// Parse a scoreboard cell: like `parse_int`, but a lone o/O/D/Q is 0 and a lone
/// l/I/|/i is 1 (Windows OCR reads isolated zeros as the letter o).
pub fn parse_cell(s: &str) -> Option<i64> {
    let t = s.trim();
    match t {
        "o" | "O" | "D" | "Q" | "0" => return Some(0),
        "l" | "I" | "|" | "i" | "1" => return Some(1),
        _ => {}
    }
    if looks_numeric(t) { parse_int(t) } else { None }
}

/// True if a token looks numeric (allowing the OCR confusions parse_int accepts),
/// with at least one real digit, to avoid treating words like "SOLO" as numbers.
pub fn looks_numeric(s: &str) -> bool {
    s.chars().any(|c| c.is_ascii_digit()) && parse_int(s).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_handles_ocr_noise() {
        assert!(name_similarity("Ranger#1234", "RANGER") > 0.99);
        assert!(name_similarity("SkillIssue", "Ski11Issue") > 0.99);
        assert!(name_similarity("Ranger", "Ronger") >= 0.8);
        assert!(name_similarity("Ranger", "Bobert") < 0.4);
        // Real OCR of "EL-CASCADERO#2196" on the scoreboard
        assert!(name_similarity("El-Cascadero", "EL-CASCADEROt*21") > 0.9);
        assert!(name_similarity("El-Cascadero", "El-Caseadero") > 0.85);
        assert!(name_similarity("El-Cascadero", "SkilledAtlas") < 0.4);
        assert!(same_team_colour([30, 150, 220], [40, 160, 230]));
        assert_eq!(strip_tag_fuzzy("BIGHOLEÄ5084"), "BIGHOLE");
        assert_eq!(strip_tag_fuzzy("LUCKY_7TT2982"), "LUCKY_7");
        assert_eq!(strip_tag_fuzzy("EL-CASCADEROt*21"), "EL-CASCADERO");
        assert_eq!(strip_tag_fuzzy("GREATJOUDLNLT!373"), "GREATJOUDLNL");
        assert_eq!(strip_tag_fuzzy("MRH4YÜ2331"), "MRH4Y");
        assert_eq!(strip_tag_fuzzy("Lucky_7"), "Lucky_7");
        assert_eq!(strip_tag_fuzzy("Player22"), "Player22");
        assert_eq!(strip_tag_fuzzy("WAVSÅIS71"), "WAVS");
        assert_eq!(strip_tag_fuzzy("DARINGRLGÜ111I"), "DARINGRLG");
        assert_eq!(strip_tag_fuzzy("APERTURE_MOONÄ"), "APERTURE_MOON");
        assert!(!same_team_colour([30, 150, 220], [230, 60, 160]));
    }

    #[test]
    fn best_match_spans_split_words() {
        let words = ["xX", "Sniper", "Xx", "[icon]", "Ranger"];
        let (s, i, j) = best_name_match("xXSniperXx", &words);
        assert!(s > 0.99);
        assert_eq!((i, j), (0, 3));
    }

    #[test]
    fn parse_int_variants() {
        assert_eq!(parse_int("$12,500"), Some(12500));
        assert_eq!(parse_int("O"), Some(0));
        assert_eq!(parse_int("1O"), Some(10));
        assert_eq!(parse_int("ELIMS"), None);
        assert!(!looks_numeric("SOLO"));
        assert!(looks_numeric("12"));
        assert_eq!(parse_cell("o"), Some(0));
        assert_eq!(parse_cell("l"), Some(1));
        assert_eq!(parse_cell("1,234"), Some(1234));
        assert_eq!(parse_cell("Ranger"), None);
    }
}

#[cfg(test)]
mod tag_w_tests {
    use super::strip_tag_fuzzy;
    #[test]
    fn w_misread_tag() {
        assert_eq!(strip_tag_fuzzy("CHICKENPARMW8678"), "CHICKENPARM");
        assert_eq!(strip_tag_fuzzy("THEK4BOOMW1189"), "THEK4BOOM");
        assert_eq!(strip_tag_fuzzy("SNOW12"), "SNOW12");
        // Fangwai ranked, 2026-12-01: the name is Anput777.
        assert_eq!(strip_tag_fuzzy("Anput777"), "Anput777");
        assert_eq!(strip_tag_fuzzy("ANPUT777"), "ANPUT777");
        assert_eq!(strip_tag_fuzzy("FRODOT2128"), "FRODO");
        // Galaxy ranked, 2026-12-02: a two-letter name and its tag.
        assert_eq!(strip_tag_fuzzy("OHT*1330"), "OH");
        assert_eq!(strip_tag_fuzzy("OHT133"), "OHT133");
        assert_eq!(strip_tag_fuzzy("OH\u{fffd}1330"), "OH");
        assert!(super::is_distance("23m") && !super::is_distance("iiä") && !super::is_distance("m") && !super::is_distance("Tom"));
        // A lowercase l inside a capitals word is a capital I (same glyph).
        assert_eq!(super::caps_l_to_i("FISHAREEFFlClENT"), "FISHAREEFFICIENT");
        assert_eq!(super::caps_l_to_i("DEVIOUSVlSlON"), "DEVIOUSVISION");
        assert_eq!(super::caps_l_to_i("El-Cascadero"), "El-Cascadero");
        assert_eq!(super::caps_l_to_i("Lippy"), "Lippy");
        // Punctuation read around a marker ("30M. LIPPY").
        assert!(super::is_distance("30M.") && super::is_distance("(29m)"));
    }
}

/// A letter OCR reads in place of a digit ('B' for 8, 'O' for 0...).
pub fn digit_like(c: char) -> Option<char> {
    Some(match c {
        'O' | 'o' | 'D' | 'Q' => '0',
        'I' | 'l' | '|' | 'i' => '1',
        'Z' | 'z' => '2',
        'S' | 's' => '5',
        'G' => '6',
        'B' => '8',
        _ => return None,
    })
}

// ---------------------------------------------------------------- casing
// Display only: names are always matched case-insensitively. The board
// shows every name in capitals; real names are usually mixed case.

/// Letters compared for casing: I and L fold together (the same stroke to
/// OCR in some fonts), everything else as is.
fn casing_key(s: &str) -> String {
    norm_alnum(s).chars().map(|c| if c == 'I' { 'L' } else { c }).collect()
}

/// The display casing of a name (`chosen`, its spelling already settled)
/// from mixed-case reads of it: `(read, weight)`, the weight being how far
/// that kind of read is trusted (killfeed above death screen above chat).
/// A read counts only when its letters are the name's letters; its letters
/// go in, the name's own separators stay ("Me-la pelas" gives Me-la-pelas
/// for ME-LA-PELAS). Most reads win; a tie goes to the more trusted kind.
/// With no such read, a name in capitals shows in title case.
pub fn display_casing(chosen: &str, reads: &[(String, f32)]) -> String {
    let key = casing_key(chosen);
    let mut votes: Vec<(String, usize, f32)> = Vec::new();
    for (r, w) in reads {
        if !r.chars().any(|c| c.is_lowercase()) || casing_key(r) != key {
            continue;
        }
        let letters: String = r.chars().filter(|c| c.is_alphanumeric()).collect();
        match votes.iter_mut().find(|v| v.0 == letters) {
            Some(v) => { v.1 += 1; v.2 = v.2.max(*w); }
            None => votes.push((letters, 1, *w)),
        }
    }
    if let Some((letters, _, _)) = votes.iter().max_by(|a, b| a.1.cmp(&b.1).then(a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))) {
        let mut it = letters.chars();
        let mut out = String::with_capacity(chosen.len());
        let mut start = true;
        for c in chosen.chars() {
            if !c.is_alphanumeric() {
                out.push(c);
                start = true;
                continue;
            }
            let r = it.next().unwrap_or(c);
            // Where the two disagree on I or l, the same stroke: a capital I
            // starts a word ("ImMakingOrphans", not lmMakingOrphans), a
            // lowercase l sits inside one ("playedby", not pIayedby).
            out.push(if c.eq_ignore_ascii_case(&r) { r } else if start { 'I' } else { 'l' });
            start = false;
        }
        return out;
    }
    title_case_name(chosen)
}

/// A name in capitals, shown in title case: the first letter of each part
/// (after a space, -, _ or .) up, the rest down; a letter after a digit
/// stays down ("JRESIDENT185" is Jresident185). A name with any lowercase
/// is left as read. A short run of letters that reads as letters rather
/// than a word ("CFIJ", "DCML77") stays in capitals.
pub fn title_case_name(s: &str) -> String {
    if s.chars().any(|c| c.is_lowercase()) || !s.chars().any(|c| c.is_alphabetic()) || letter_sequence(s) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if c.is_alphabetic() {
            if start { out.extend(c.to_uppercase()) } else { out.extend(c.to_lowercase()) }
            start = false;
        } else {
            out.push(c);
            start = matches!(c, ' ' | '-' | '_' | '.');
        }
    }
    out
}

/// Four letters or fewer that can't be said as a word: no vowel, or a
/// start or end no English word has ("CFIJ", "DCML", "XQ"). "COLD", "STAN",
/// "OH" and "OWL" read as words.
pub fn letter_sequence(s: &str) -> bool {
    let letters: Vec<char> = s.chars().filter(|c| c.is_alphabetic()).flat_map(|c| c.to_uppercase()).collect();
    if letters.is_empty() || letters.len() > 4 {
        return false;
    }
    let vowel = |c: &char| matches!(c, 'A' | 'E' | 'I' | 'O' | 'U' | 'Y');
    if !letters.iter().any(vowel) {
        return true;
    }
    let first_v = letters.iter().position(vowel).unwrap();
    let last_v = letters.iter().rposition(vowel).unwrap();
    let onset: String = letters[..first_v].iter().collect();
    let coda: String = letters[last_v + 1..].iter().collect();
    const ONSETS: [&str; 30] = ["BL", "BR", "CH", "CL", "CR", "DR", "DW", "FL", "FR", "GL", "GR", "KN", "KR", "PH", "PL", "PR", "SC", "SH", "SK", "SL", "SM", "SN", "SP", "ST", "SW", "TH", "TR", "TW", "WH", "WR"];
    const CODAS: [&str; 38] = ["CH", "CK", "WL", "WN", "RL", "RF", "CT", "FF", "FT", "GH", "LD", "LF", "LK", "LL", "LM", "LP", "LT", "MB", "MP", "ND", "NG", "NK", "NT", "PT", "RB", "RD", "RK", "RM", "RN", "RT", "SH", "SK", "SP", "SS", "ST", "TH", "XT", "ZZ"];
    let ok_onset = onset.len() <= 1 || ONSETS.contains(&onset.as_str());
    let ok_coda = coda.len() <= 1 || CODAS.contains(&coda.as_str()) || (coda.len() == 2 && coda.ends_with('S'));
    let inner_run = letters[first_v..=last_v].split(|c| vowel(c)).any(|r| r.len() > 2);
    !(ok_onset && ok_coda) || inner_run
}

#[cfg(test)]
mod casing_tests {
    use super::{display_casing, letter_sequence, title_case_name};
    fn reads(r: &[(&str, f32)]) -> Vec<(String, f32)> { r.iter().map(|(s, w)| (s.to_string(), *w)).collect() }

    /// Board reads only: title case.
    #[test]
    fn all_caps_only_is_title_case() {
        assert_eq!(display_casing("PRONTOSOUP", &[]), "Prontosoup");
        assert_eq!(display_casing("LIL_KANINE", &reads(&[("LIL_KANINE", 1.0)])), "Lil_Kanine");
        assert_eq!(title_case_name("ME-LA-PELAS"), "Me-La-Pelas");
        assert_eq!(title_case_name("SHOCKING RIGS"), "Shocking Rigs");
    }

    /// A mixed-case read gives its exact casing, over the board's
    /// separators: "Me-la-pelas" stays as read, never Me-La-Pelas.
    #[test]
    fn mixed_case_read_wins() {
        assert_eq!(display_casing("ME-LA-PELAS", &reads(&[("Me-la-pelas", 1.0)])), "Me-la-pelas");
        assert_eq!(display_casing("ME-LA-PELAS", &reads(&[("Me-la pelas", 1.0)])), "Me-la-pelas");
        assert_eq!(display_casing("XXXDEMON170XXX", &reads(&[("Xxxdemon170xxX", 1.0)])), "Xxxdemon170xxX");
        // I and l are the same stroke: the read's letter wins.
        assert_eq!(display_casing("PIAYEDBY.NICK", &reads(&[("playedby.nick", 1.0)])), "playedby.nick");
        // A misread l starting the name doesn't undo the capital I.
        assert_eq!(display_casing("ImMakingOrphans", &reads(&[("lmMakingOrphans", 1.0)])), "ImMakingOrphans");
        assert_eq!(display_casing("IMMAKINGORPHANS", &reads(&[("lmMakingOrphans", 1.0)])), "ImMakingOrphans");
        // A read of some other name gives nothing.
        assert_eq!(display_casing("GOOP", &reads(&[("Goober", 1.0)])), "Goop");
    }

    /// Most reads win; a tie goes to the more trusted kind of read.
    #[test]
    fn conflicting_casings() {
        assert_eq!(display_casing("XEPLOCK", &reads(&[("xepLock", 1.0), ("xepLock", 1.0), ("XepLock", 0.5)])), "xepLock");
        assert_eq!(display_casing("XEPLOCK", &reads(&[("XepLock", 0.5), ("xepLock", 1.0)])), "xepLock");
        assert_eq!(display_casing("XEPLOCK", &reads(&[("XepLock", 0.8), ("Xeplock", 0.5)])), "XepLock");
    }

    /// Separators and digits: a part starts after - _ . or a space, never
    /// after a digit; a name with no letters is left alone.
    #[test]
    fn separators_and_digits() {
        assert_eq!(title_case_name("JRESIDENT185"), "Jresident185");
        assert_eq!(title_case_name("_ME-LA-PELAS"), "_Me-La-Pelas");
        assert_eq!(title_case_name("OKII_BOYW"), "Okii_Boyw");
        assert_eq!(title_case_name("PLAYEDBY.NICK"), "Playedby.Nick");
        assert_eq!(title_case_name("2SMUVNO"), "2smuvno");
        assert_eq!(title_case_name("464"), "464");
        assert_eq!(title_case_name("El-Cascadero"), "El-Cascadero");
    }

    /// Short reads with no casing that are letters, not a word, stay capitals.
    #[test]
    fn short_letter_runs_stay_capitals() {
        for s in ["CFIJ", "DCML77", "XQ", "BB", "LRG", "TTV"] {
            assert!(letter_sequence(s), "{s}");
            assert_eq!(display_casing(s, &[]), s);
        }
        for (s, t) in [("COLD", "Cold"), ("STAN", "Stan"), ("OH", "Oh"), ("OWL", "Owl"), ("GOOP", "Goop"), ("BEAR", "Bear"), ("ZEAL", "Zeal")] {
            assert!(!letter_sequence(s), "{s}");
            assert_eq!(display_casing(s, &[]), t);
        }
    }
}
