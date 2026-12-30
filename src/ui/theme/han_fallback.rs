//! A first-use fallback for interface text in either form of Chinese.
//! It borrows a small subset from the executable without enumerating or
//! opening fonts. Other text goes to the mapped system provider, which
//! also uses the region chosen here for multilingual collections.

use super::INTER;
use super::cjk::{self, Region};
use eframe::egui;
use std::sync::{Arc, OnceLock};

pub(super) fn provider() -> Arc<dyn egui::FontProvider> {
    Arc::new(HanFallback(preferred_region()))
}

fn preferred_region() -> Region {
    region_of_tag(crate::i18n::current().tag()).unwrap_or_else(system_region)
}

struct HanFallback(Region);

impl egui::FontProvider for HanFallback {
    fn font_for(&self, request: &egui::FallbackRequest<'_>) -> Option<egui::FontInsert> {
        let c = request.cluster.chars().next()?;
        if Script::of(c)? != Script::Han {
            return None;
        }
        let data = cjk::subset(self.0, c, INTER)?;
        Some(egui::FontInsert::new(
            &format!("cjk-ui:{:?}", self.0),
            data,
            vec![egui::InsertFontFamily {
                family: request.family.clone(),
                priority: egui::FontPriority::Lowest,
            }],
        ))
    }
}

/// Use a regional sibling face only when it can draw this character.
pub(super) fn select_face(found: &mut egui::FontInsert, c: char) {
    let Some(script) = Script::of(c) else { return };
    let region = script.preferred(preferred_region());
    if let Some(index) = cjk::regional_face(found.data.bytes(), c, region)
        && index != found.data.index
    {
        found.name.push_str(&format!(":{index}"));
        found.data.index = index;
    }
}

/// What kind of CJK text a character belongs to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Script {
    Han,
    Kana,
    Hangul,
}

impl Script {
    /// The script of `c`, `None` for a character that is not CJK (the provider is asked about Arabic
    /// and Thai too, and has no face for them).
    fn of(c: char) -> Option<Script> {
        match u32::from(c) {
            // Jamo, compatibility jamo, extended jamo, syllables, halfwidth jamo.
            0x1100..=0x11FF
            | 0x3130..=0x318F
            | 0xA960..=0xA97F
            | 0xAC00..=0xD7FF
            | 0xFFA0..=0xFFDC => Some(Script::Hangul),
            // Hiragana, Katakana, Katakana Phonetic Extensions, halfwidth katakana, Kana Supplement.
            0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F | 0x1B000..=0x1B16F => {
                Some(Script::Kana)
            }
            // Radicals, CJK symbols and punctuation, Bopomofo, strokes, enclosed and compatibility
            // forms, the unified ideographs and their extensions, fullwidth forms.
            0x2E80..=0x303F
            | 0x3100..=0x312F
            | 0x3190..=0x31EF
            | 0x3200..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x323AF => Some(Script::Han),
            _ => None,
        }
    }

    /// Kana and Hangul select their own regional face in a collection.
    fn preferred(self, system: Region) -> Region {
        match self {
            Script::Han => system,
            Script::Kana => Region::Japanese,
            Script::Hangul => Region::Korean,
        }
    }
}

/// The region the system's languages write Han in: the first that is Chinese, Japanese or Korean.
/// Simplified when none is: CLDR's default script for Chinese, and the one most Han text is in.
fn region_of_languages<S: AsRef<str>>(languages: &[S]) -> Region {
    languages
        .iter()
        .find_map(|tag| region_of_tag(tag.as_ref()))
        .unwrap_or(Region::Simplified)
}

/// The region a BCP 47 tag writes Han in, `None` for a language that does not use it. Chinese is
/// Traditional for a `Hant` script, or without a script for Taiwan, Hong Kong and Macau.
fn region_of_tag(tag: &str) -> Option<Region> {
    let mut parts = tag.split(['-', '_']);
    let language = parts.next()?.to_ascii_lowercase();
    let (mut script, mut country) = (None, None);
    for part in parts {
        if part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            script = Some(part.to_ascii_lowercase());
        } else if part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            country = Some(part.to_ascii_uppercase());
        }
    }
    let traditional = match script.as_deref() {
        Some("hant") => true,
        Some("hans") => false,
        _ => matches!(country.as_deref(), Some("TW" | "HK" | "MO")),
    };
    match language.as_str() {
        "ja" => Some(Region::Japanese),
        "ko" => Some(Region::Korean),
        "zh" | "cmn" | "wuu" => Some(if traditional {
            Region::Traditional
        } else {
            Region::Simplified
        }),
        // Cantonese is written in Traditional characters unless a script says otherwise.
        "yue" => Some(if script.as_deref() == Some("hans") {
            Region::Simplified
        } else {
            Region::Traditional
        }),
        _ => None,
    }
}

/// The system's region, asked of the system once.
fn system_region() -> Region {
    static REGION: OnceLock<Region> = OnceLock::new();
    *REGION.get_or_init(|| region_of_languages(&crate::service::system::language::preferred()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cjk_characters_ask_for_a_face() {
        for han in ['均', '线', '測', '々', '、', '︰', '　', '𠀀', '１'] {
            assert_eq!(Script::of(han), Some(Script::Han), "{han}");
        }
        for kana in ['あ', 'ア', 'ｱ', 'ー', 'ㇰ'] {
            assert_eq!(Script::of(kana), Some(Script::Kana), "{kana}");
        }
        for hangul in ['한', 'ㅎ', 'ᄒ', 'ﾡ'] {
            assert_eq!(Script::of(hangul), Some(Script::Hangul), "{hangul}");
        }
        for other in ['a', 'é', 'я', 'ع', 'ก', 'अ', '▲', '€', '\n'] {
            assert_eq!(Script::of(other), None, "{other}");
        }
    }

    #[test]
    fn kana_and_hangul_prefer_their_own_region_whatever_the_system() {
        for system in [
            Region::Simplified,
            Region::Traditional,
            Region::Japanese,
            Region::Korean,
        ] {
            assert_eq!(Script::Han.preferred(system), system);
            assert_eq!(Script::Kana.preferred(system), Region::Japanese);
            assert_eq!(Script::Hangul.preferred(system), Region::Korean);
        }
    }

    #[test]
    fn the_first_east_asian_language_of_the_system_decides_the_form() {
        let region = |tags: &[&str]| region_of_languages(tags);
        assert_eq!(region(&["en-US", "ja-JP", "zh-TW"]), Region::Japanese);
        assert_eq!(region(&["de-DE", "ko-KR"]), Region::Korean);
        assert_eq!(region(&["zh-Hant-TW"]), Region::Traditional);
        assert_eq!(region(&["zh_TW"]), Region::Traditional);
        assert_eq!(region(&["zh-HK"]), Region::Traditional);
        assert_eq!(region(&["zh-MO"]), Region::Traditional);
        assert_eq!(region(&["zh-Hant"]), Region::Traditional);
        assert_eq!(region(&["zh-Hans-HK"]), Region::Simplified);
        assert_eq!(region(&["zh-Hant-CN"]), Region::Traditional);
        assert_eq!(region(&["zh-CN"]), Region::Simplified);
        assert_eq!(region(&["zh"]), Region::Simplified);
        assert_eq!(region(&["yue-HK"]), Region::Traditional);
        assert_eq!(region(&["yue-Hans-CN"]), Region::Simplified);
        // None of them uses Han: the default.
        assert_eq!(region(&["en-US", "es-419"]), Region::Simplified);
        assert_eq!(region(&[]), Region::Simplified);
        assert_eq!(region(&["", "-"]), Region::Simplified);
    }

    /// The Japanese face's Han and kana and the Korean face's Hangul on a Mac, through egui: a
    /// context with no CJK font of its own draws them once the provider is installed, and does not
    /// without it.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_context_draws_han_kana_and_hangul_only_once_the_provider_is_installed() {
        if !std::path::Path::new("/System/Library/Fonts/AppleSDGothicNeo.ttc").exists() {
            return;
        }
        let draws = |text: &str, with_provider: bool| {
            let ctx = egui::Context::default();
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("inter".into(), super::super::bundled_ui_font());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "inter".into());
            ctx.set_fonts(fonts);
            ctx.set_font_providers(if with_provider {
                vec![provider(), super::super::system_fallback::provider()]
            } else {
                Vec::new()
            });
            let mut output = ctx.run_ui(Default::default(), |_| {});
            output.textures_delta.clear();
            let font = egui::FontId::proportional(14.0);
            ctx.fonts_mut(|fonts| fonts.has_glyphs(&font, text))
        };
        for text in ["均線測試", "均线测试", "ひらがなカタカナ", "한국어"] {
            assert!(!draws(text, false), "{text} without the provider");
            assert!(draws(text, true), "{text} with the provider");
        }
        assert!(!draws("𒀀", true), "a character no face has stays a box");
    }

    /// An English desk with Simplified as the preferred Han region.
    /// On Linux measure resident pages in this process, not the file length.
    #[test]
    #[ignore = "offline desk benchmark, run alone with --nocapture"]
    fn light_bench_fonts() {
        use std::time::Instant;
        #[cfg(target_os = "linux")]
        fn rss() -> usize {
            std::fs::read_to_string("/proc/self/status")
                .unwrap()
                .lines()
                .find(|line| line.starts_with("VmRSS:"))
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap()
        }
        use egui::FontProvider as _;
        let request = egui::FallbackRequest {
            cluster: "价",
            family: &egui::FontFamily::Proportional,
        };
        let provider = HanFallback(Region::Simplified);
        #[cfg(target_os = "linux")]
        let before = rss();
        let start = Instant::now();
        let font = provider.font_for(&request).unwrap();
        let elapsed = start.elapsed();
        let face = ttf_parser::Face::parse(font.data.bytes(), font.data.index).unwrap();
        for c in "价格時間成交量最新均线测试".chars() {
            assert!(face.glyph_index(c).is_some(), "{c}");
        }
        eprintln!(
            "CJK: {} bytes in file, first face {elapsed:?}",
            font.data.bytes().len()
        );
        #[cfg(target_os = "linux")]
        eprintln!(
            "CJK: {} KiB resident increase",
            rss().saturating_sub(before)
        );
        std::hint::black_box(font);
    }
}
