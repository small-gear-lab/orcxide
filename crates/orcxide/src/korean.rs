// The Korean particle that fits the word before it. Ported from Orca
//   src/shared/i18n/korean-particles.ts
// at commit ac959917b. Copyright (c) 2026 Lovecast Inc.
// Under the MIT license: licenses/orca-MIT.txt.

//! The translations write a particle in both its forms, as `을(를)`, where it follows a text that is put in.

use std::borrow::Cow;

/// Both forms as the translations write them, then the one after a final consonant and the one after a vowel, and
/// what has to follow.
const PARTICLES: [(&str, &str, &str, &str); 7] = [
    ("은(는)", "은", "는", ""),
    ("이(가)", "이", "가", ""),
    ("을(를)", "을", "를", ""),
    ("과(와)", "과", "와", ""),
    ("와(과)", "과", "와", ""),
    ("(으)", "으", "", "로"),
    ("(이)", "이", "", "라"),
];

/// The final consonant that is ㄹ, in the order of the syllables.
const RIEUL: u32 = 8;

/// The final consonant that `word` ends in, 0 for a vowel; none unless it ends in Hangul, which alone shows its
/// sound.
fn final_consonant(word: &str) -> Option<u32> {
    let last = u32::from(word.chars().next_back()?);
    match last {
        0xac00..=0xd7a3 => Some((last - 0xac00) % 28),
        // A name can come decomposed, as macOS hands them out: a vowel, or a consonant after it.
        0x1161..=0x1175 => Some(0),
        0x11a8..=0x11c2 => Some(last - 0x11a7),
        _ => None,
    }
}

/// `after`, which follows `value` in a translation, with the particle at its start in the form that fits.
pub fn particled<'a>(value: &str, after: &'a str) -> Cow<'a, str> {
    let Some(last) = final_consonant(value) else {
        return Cow::Borrowed(after);
    };
    // Closing quotes and tags may sit between them.
    let mut rest = after;
    loop {
        if let Some(next) = rest.strip_prefix(['"', '\'', '`', '”', '’']) {
            rest = next;
        } else if let Some(tag) = rest.strip_prefix("</")
            && let Some((name, next)) = tag.split_once('>')
            && !name.is_empty()
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        {
            rest = next;
        } else {
            break;
        }
    }
    let found = PARTICLES.iter().find_map(|&(written, closed, open, then)| {
        let next = rest.strip_prefix(written)?;
        next.starts_with(then)
            .then_some((written, closed, open, next))
    });
    let Some((written, closed, open, next)) = found else {
        return Cow::Borrowed(after);
    };
    let vowel = last == 0 || (last == RIEUL && written == "(으)");
    let before = &after[..after.len() - rest.len()];
    Cow::Owned(format!(
        "{before}{}{next}",
        if vowel { open } else { closed }
    ))
}

#[cfg(test)]
mod tests {
    use super::particled;

    #[test]
    fn a_particle_takes_the_form_that_the_word_before_it_asks_for() {
        for (value, after, said) in [
            ("사람", "은(는) 왔다", "은 왔다"),
            ("나무", "은(는)", "는"),
            ("집", "이(가)", "이"),
            ("\u{1102}\u{1161}", "을(를)", "를"),
            ("집", "”을(를) 삭제", "”을 삭제"),
            ("나무", "</b>와(과)", "</b>와"),
            ("집", "(으)로", "으로"),
            // ㄹ takes the form of a vowel before 로, and no other particle.
            ("길", "(으)로", "로"),
            ("길", "을(를)", "을"),
            ("집", "(이)라", "이라"),
            // What does not end in Hangul keeps both.
            ("main", "을(를)", "을(를)"),
            ("", "은(는)", "은(는)"),
            ("집", " 은(는)", " 은(는)"),
            ("집", "(으)면", "(으)면"),
        ] {
            assert_eq!(particled(value, after), said, "{value}{after}");
        }
    }
}
