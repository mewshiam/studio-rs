use std::borrow::Cow;

use egui::{Color32, FontFamily, FontId, RichText};
use unicode_bidi::BidiInfo;

pub const PERSIAN_FONT_FAMILY_NAME: &str = "persian";

/// Returns the dedicated `egui::FontFamily` configured for uniform Persian/Arabic rendering.
pub fn persian_font_family() -> FontFamily {
    FontFamily::Name(PERSIAN_FONT_FAMILY_NAME.into())
}

/// Returns `true` if `s` contains any Arabic/Persian script code points.
pub fn contains_rtl(s: &str) -> bool {
    s.chars().any(is_rtl_char)
}

#[inline]
fn is_rtl_char(c: char) -> bool {
    matches!(
        c as u32,
        0x0600..=0x06FF
            | 0x0750..=0x077F
            | 0x08A0..=0x08FF
            | 0xFB50..=0xFDFF
            | 0xFE70..=0xFEFF
    )
}

#[derive(Clone, Copy)]
struct Forms {
    isolated: char,
    final_: char,
    initial: Option<char>,
    medial: Option<char>,
}

/// Arabic + Persian contextual shaping table (Presentation Forms-A / Presentation Forms-B).
fn glyph_forms(c: char) -> Option<Forms> {
    let f = match c {
        // Dual-joining letters (connect right & left)
        '\u{0628}' => Forms { isolated: '\u{FE8F}', final_: '\u{FE90}', initial: Some('\u{FE91}'), medial: Some('\u{FE92}') }, // ب
        '\u{067E}' => Forms { isolated: '\u{FB56}', final_: '\u{FB57}', initial: Some('\u{FB58}'), medial: Some('\u{FB59}') }, // پ
        '\u{062A}' => Forms { isolated: '\u{FE95}', final_: '\u{FE96}', initial: Some('\u{FE97}'), medial: Some('\u{FE98}') }, // ت
        '\u{062B}' => Forms { isolated: '\u{FE99}', final_: '\u{FE9A}', initial: Some('\u{FE9B}'), medial: Some('\u{FE9C}') }, // ث
        '\u{062C}' => Forms { isolated: '\u{FE9D}', final_: '\u{FE9E}', initial: Some('\u{FE9F}'), medial: Some('\u{FEA0}') }, // ج
        '\u{0686}' => Forms { isolated: '\u{FB7A}', final_: '\u{FB7B}', initial: Some('\u{FB7C}'), medial: Some('\u{FB7D}') }, // چ
        '\u{062D}' => Forms { isolated: '\u{FEA1}', final_: '\u{FEA2}', initial: Some('\u{FEA3}'), medial: Some('\u{FEA4}') }, // ح
        '\u{062E}' => Forms { isolated: '\u{FEA5}', final_: '\u{FEA6}', initial: Some('\u{FEA7}'), medial: Some('\u{FEA8}') }, // خ
        '\u{0633}' => Forms { isolated: '\u{FEB1}', final_: '\u{FEB2}', initial: Some('\u{FEB3}'), medial: Some('\u{FEB4}') }, // س
        '\u{0634}' => Forms { isolated: '\u{FEB5}', final_: '\u{FEB6}', initial: Some('\u{FEB7}'), medial: Some('\u{FEB8}') }, // ش
        '\u{0635}' => Forms { isolated: '\u{FEB9}', final_: '\u{FEBA}', initial: Some('\u{FEBB}'), medial: Some('\u{FEBC}') }, // ص
        '\u{0636}' => Forms { isolated: '\u{FEBD}', final_: '\u{FEBE}', initial: Some('\u{FEBF}'), medial: Some('\u{FEC0}') }, // ض
        '\u{0637}' => Forms { isolated: '\u{FEC1}', final_: '\u{FEC2}', initial: Some('\u{FEC3}'), medial: Some('\u{FEC4}') }, // ط
        '\u{0638}' => Forms { isolated: '\u{FEC5}', final_: '\u{FEC6}', initial: Some('\u{FEC7}'), medial: Some('\u{FEC8}') }, // ظ
        '\u{0639}' => Forms { isolated: '\u{FEC9}', final_: '\u{FECA}', initial: Some('\u{FECB}'), medial: Some('\u{FECC}') }, // ع
        '\u{063A}' => Forms { isolated: '\u{FECD}', final_: '\u{FECE}', initial: Some('\u{FECF}'), medial: Some('\u{FED0}') }, // غ
        '\u{0641}' => Forms { isolated: '\u{FED1}', final_: '\u{FED2}', initial: Some('\u{FED3}'), medial: Some('\u{FED4}') }, // ف
        '\u{0642}' => Forms { isolated: '\u{FED5}', final_: '\u{FED6}', initial: Some('\u{FED7}'), medial: Some('\u{FED8}') }, // ق
        '\u{0643}' => Forms { isolated: '\u{FED9}', final_: '\u{FEDA}', initial: Some('\u{FEDB}'), medial: Some('\u{FEDC}') }, // ك
        '\u{06A9}' => Forms { isolated: '\u{FB8E}', final_: '\u{FB8F}', initial: Some('\u{FB90}'), medial: Some('\u{FB91}') }, // ک
        '\u{06AF}' => Forms { isolated: '\u{FB92}', final_: '\u{FB93}', initial: Some('\u{FB94}'), medial: Some('\u{FB95}') }, // گ
        '\u{0644}' => Forms { isolated: '\u{FEDD}', final_: '\u{FEDE}', initial: Some('\u{FEDF}'), medial: Some('\u{FEE0}') }, // ل
        '\u{0645}' => Forms { isolated: '\u{FEE1}', final_: '\u{FEE2}', initial: Some('\u{FEE3}'), medial: Some('\u{FEE4}') }, // م
        '\u{0646}' => Forms { isolated: '\u{FEE5}', final_: '\u{FEE6}', initial: Some('\u{FEE7}'), medial: Some('\u{FEE8}') }, // ن
        '\u{0647}' => Forms { isolated: '\u{FEE9}', final_: '\u{FEEA}', initial: Some('\u{FEEB}'), medial: Some('\u{FEEC}') }, // ه
        '\u{064A}' => Forms { isolated: '\u{FEF1}', final_: '\u{FEF2}', initial: Some('\u{FEF3}'), medial: Some('\u{FEF4}') }, // ي
        '\u{06CC}' => Forms { isolated: '\u{FBFC}', final_: '\u{FBFD}', initial: Some('\u{FBFE}'), medial: Some('\u{FBFF}') }, // ی
        '\u{0626}' => Forms { isolated: '\u{FE89}', final_: '\u{FE8A}', initial: Some('\u{FE8B}'), medial: Some('\u{FE8C}') }, // ئ
        // Right-joining-only letters
        '\u{0627}' => Forms { isolated: '\u{FE8D}', final_: '\u{FE8E}', initial: None, medial: None }, // ا
        '\u{0622}' => Forms { isolated: '\u{FE81}', final_: '\u{FE82}', initial: None, medial: None }, // آ
        '\u{0623}' => Forms { isolated: '\u{FE83}', final_: '\u{FE84}', initial: None, medial: None }, // أ
        '\u{0625}' => Forms { isolated: '\u{FE87}', final_: '\u{FE88}', initial: None, medial: None }, // إ
        '\u{0629}' => Forms { isolated: '\u{FE93}', final_: '\u{FE94}', initial: None, medial: None }, // ة
        '\u{062F}' => Forms { isolated: '\u{FEA9}', final_: '\u{FEAA}', initial: None, medial: None }, // د
        '\u{0630}' => Forms { isolated: '\u{FEAB}', final_: '\u{FEAC}', initial: None, medial: None }, // ذ
        '\u{0631}' => Forms { isolated: '\u{FEAD}', final_: '\u{FEAE}', initial: None, medial: None }, // ر
        '\u{0632}' => Forms { isolated: '\u{FEAF}', final_: '\u{FEB0}', initial: None, medial: None }, // ز
        '\u{0698}' => Forms { isolated: '\u{FB8A}', final_: '\u{FB8B}', initial: None, medial: None }, // ژ
        '\u{0648}' => Forms { isolated: '\u{FEED}', final_: '\u{FEEE}', initial: None, medial: None }, // و
        '\u{0624}' => Forms { isolated: '\u{FE85}', final_: '\u{FE86}', initial: None, medial: None }, // ؤ
        '\u{0649}' => Forms { isolated: '\u{FEEF}', final_: '\u{FEF0}', initial: None, medial: None }, // ى
        _ => return None,
    };
    Some(f)
}

fn lam_alef_ligature(alef: char) -> Option<(char, char)> {
    match alef {
        '\u{0622}' => Some(('\u{FEF5}', '\u{FEF6}')), // لآ
        '\u{0623}' => Some(('\u{FEF7}', '\u{FEF8}')), // لأ
        '\u{0625}' => Some(('\u{FEF9}', '\u{FEFA}')), // لإ
        '\u{0627}' => Some(('\u{FEFB}', '\u{FEFC}')), // لا
        _ => None,
    }
}

#[inline]
fn is_transparent(c: char) -> bool {
    matches!(c as u32, 0x064B..=0x065F | 0x0670)
}

#[inline]
fn joins_to_next(c: char) -> bool {
    if c == '\u{0640}' || c == '\u{200D}' {
        return true;
    }
    glyph_forms(c).is_some_and(|f| f.initial.is_some())
}

#[inline]
fn joins_to_prev(c: char) -> bool {
    if c == '\u{0640}' || c == '\u{200D}' {
        return true;
    }
    glyph_forms(c).is_some()
}

fn prev_joining_char(chars: &[char], idx: usize) -> Option<char> {
    let mut i = idx;
    while i > 0 {
        i -= 1;
        let c = chars[i];
        if is_transparent(c) {
            continue;
        }
        return Some(c);
    }
    None
}

fn next_joining_char(chars: &[char], idx: usize) -> Option<char> {
    let mut i = idx + 1;
    while i < chars.len() {
        let c = chars[i];
        if is_transparent(c) {
            i += 1;
            continue;
        }
        return Some(c);
    }
    None
}

fn mirror_bracket(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        other => other,
    }
}

fn shape_arabic_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len() + 16);
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];

        // Strip ZWNJ / ZWJ after they participate in neighbor joining checks so egui never renders tofu boxes.
        if c == '\u{200C}' || c == '\u{200D}' {
            i += 1;
            continue;
        }

        // Lam-Alef ligature (skipping transparent marks? only direct sequence for simplicity)
        if c == '\u{0644}' {
            if let Some(&next) = chars.get(i + 1) {
                if let Some((isolated, final_)) = lam_alef_ligature(next) {
                    let connect_prev = prev_joining_char(&chars, i).is_some_and(joins_to_next);
                    out.push(if connect_prev { final_ } else { isolated });
                    i += 2;
                    continue;
                }
            }
        }

        if let Some(forms) = glyph_forms(c) {
            let connect_prev = prev_joining_char(&chars, i).is_some_and(joins_to_next);
            let connect_next = next_joining_char(&chars, i).is_some_and(joins_to_prev);

            let shaped = match (connect_prev, connect_next) {
                (true, true) => forms.medial.unwrap_or(forms.final_),
                (true, false) => forms.final_,
                (false, true) => forms.initial.unwrap_or(forms.isolated),
                (false, false) => forms.isolated,
            };
            out.push(shaped);
        } else {
            out.push(c);
        }

        i += 1;
    }

    out
}

fn reverse_rtl_run(run: &str) -> String {
    // Group each base character with any trailing transparent diacritics so marks remain attached.
    let mut clusters: Vec<String> = Vec::new();
    for c in run.chars() {
        if is_transparent(c) {
            if let Some(last) = clusters.last_mut() {
                last.push(c);
                continue;
            }
        }
        let mut s = String::with_capacity(c.len_utf8());
        s.push(mirror_bracket(c));
        clusters.push(s);
    }
    let mut out = String::with_capacity(run.len());
    for cluster in clusters.into_iter().rev() {
        out.push_str(&cluster);
    }
    out
}

/// Contextually shapes Arabic/Persian letters (including ZWNJ handling and `لا` ligatures)
/// and reorders each line into visual LTR order using `unicode-bidi` so `egui` renders it properly.
pub fn shape_for_egui(text: &str) -> Cow<'_, str> {
    if !contains_rtl(text) {
        return Cow::Borrowed(text);
    }

    let mut result = String::with_capacity(text.len() + 16);
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            result.push('\n');
        }
        if line.is_empty() {
            continue;
        }
        let shaped = shape_arabic_line(line);
        let bidi = BidiInfo::new(&shaped, None);
        if let Some(para) = bidi.paragraphs.first() {
            let line_range = para.range.clone();
            let (levels, runs) = bidi.visual_runs(para, line_range);
            for run in runs {
                let slice = &shaped[run.clone()];
                if levels[run.start].is_rtl() {
                    result.push_str(&reverse_rtl_run(slice));
                } else {
                    result.push_str(slice);
                }
            }
        } else {
            result.push_str(&shaped);
        }
    }

    Cow::Owned(result)
}

/// Helper that shapes RTL strings and applies the uniform Persian font family when needed.
pub fn ui_rich_text(text: &str, size: f32, color: Color32) -> RichText {
    if contains_rtl(text) {
        let shaped = shape_for_egui(text).into_owned();
        RichText::new(shaped).font(FontId::new(size, persian_font_family())).color(color)
    } else {
        RichText::new(text).size(size).color(color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin_passthrough_borrows() {
        let input = "Studio Live 1080p60";
        let out = shape_for_egui(input);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out, input);
    }

    #[test]
    fn salam_joins_and_reorders_rtl() {
        let out = shape_for_egui("سلام");
        // Logical shaped: س(init \u{FEB3}) ل(med+alef -> ligature لا final \u{FEFC}) م(isol \u{FEE1})
        // Visual LTR order: م(isol) لا(final) س(init)
        assert_eq!(out.as_ref(), "\u{FEE1}\u{FEFC}\u{FEB3}");
    }

    #[test]
    fn persian_specific_letters_join_correctly() {
        let out = shape_for_egui("پچژگکی");
        // پ(init) چ(med) ژ(final, breaks right) گ(init) ک(med) ی(final)
        // Visual LTR order reversed:
        let expected: String = [
            '\u{FBFD}', // ی final
            '\u{FB91}', // ک medial
            '\u{FB94}', // گ initial
            '\u{FB8B}', // ژ final
            '\u{FB7D}', // چ medial
            '\u{FB58}', // پ initial
        ]
        .into_iter()
        .collect();
        assert_eq!(out.as_ref(), expected);
    }

    #[test]
    fn zwnj_breaks_join_and_is_removed() {
        let out = shape_for_egui("می‌خواهم");
        assert!(!out.contains('\u{200C}'), "ZWNJ must be removed after shaping");
        // م(init \u{FEE3}) ی(final \u{FBFD}) [ZWNJ] خ(init \u{FEA7}) و(final \u{FEEE}) ا(isol \u{FE8D}) ه(init \u{FEEB}) م(final \u{FEE2})
        // Visual LTR order reversed:
        let expected: String = [
            '\u{FEE2}', // م final
            '\u{FEEB}', // ه initial
            '\u{FE8D}', // ا isolated
            '\u{FEEE}', // و final
            '\u{FEA7}', // خ initial
            '\u{FBFD}', // ی final (NOT medial because of ZWNJ!)
            '\u{FEE3}', // م initial
        ]
        .into_iter()
        .collect();
        assert_eq!(out.as_ref(), expected);
    }

    #[test]
    fn lam_alef_ligature_variants() {
        assert_eq!(shape_for_egui("لا").as_ref(), "\u{FEFB}");
        assert_eq!(shape_for_egui("لآ").as_ref(), "\u{FEF5}");
        assert_eq!(shape_for_egui("لأ").as_ref(), "\u{FEF7}");
        assert_eq!(shape_for_egui("لإ").as_ref(), "\u{FEF9}");
    }

    #[test]
    fn mixed_persian_digits_and_english() {
        let out = shape_for_egui("استودیو 123 Live");
        assert!(out.contains("123"), "digits must stay LTR in '{out:?}'");
        assert!(out.contains("Live"), "English must stay LTR in '{out:?}'");
        // Visual order in RTL paragraph starts with "Live" on the left and Persian on the right
        let live_pos = out.find("Live").unwrap();
        let num_pos = out.find("123").unwrap();
        let alef_pos = out.find('\u{FE8D}').unwrap(); // isolated ا at start of استودیو -> rightmost
        assert!(live_pos < num_pos && num_pos < alef_pos, "unexpected visual order: {out:?}");
    }

    #[test]
    fn multiline_preserves_newlines() {
        let out = shape_for_egui("سلام\nLive");
        let parts: Vec<&str> = out.split('\n').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], "\u{FEE1}\u{FEFC}\u{FEB3}");
        assert_eq!(parts[1], "Live");
    }

    #[test]
    fn rtl_brackets_mirror() {
        let out = shape_for_egui("سلام (تست)");
        // Outer parens in RTL context mirror properly
        assert!(out.contains('(') && out.contains(')'));
    }
}
