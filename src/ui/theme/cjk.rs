//! The small Noto faces that let a translated frame draw without waiting
//! for installed font discovery. Only the six language-name characters are
//! in the initial chain. The other two faces are borrowed on first use.
//! For their sources, licence and regeneration see assets/fonts/README.md.

use super::baseline::{baseline_offset, shifted};
use eframe::egui;

/// The regional form of Han characters a face draws. One character is shaped differently in each,
/// and a language names the form it wants, not only a file.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Region {
    /// Mainland China, Singapore: Chinese's default script in CLDR.
    Simplified,
    /// Taiwan, Hong Kong, Macau.
    Traditional,
    Japanese,
    Korean,
}

pub(super) static SIMPLIFIED: &[u8] = include_bytes!("../../../assets/fonts/NotoSansCJKSC-ui.otf");
pub(super) static TRADITIONAL: &[u8] = include_bytes!("../../../assets/fonts/NotoSansCJKTC-ui.otf");

/// The character must actually exist. In particular a Han character outside
/// the catalogs must get a chance to use the full, mapped system collection.
pub(super) fn subset(region: Region, c: char, reference: &[u8]) -> Option<egui::FontData> {
    let bytes = match region {
        Region::Simplified => SIMPLIFIED,
        Region::Traditional => TRADITIONAL,
        Region::Japanese | Region::Korean => return None,
    };
    ttf_parser::Face::parse(bytes, 0).ok()?.glyph_index(c)?;
    let offset = baseline_offset(bytes, 0, reference)?;
    Some(shifted(egui::FontData::from_static(bytes), offset))
}

/// Some platform fallbacks return the first face of a Noto collection
/// for every locale. Select only a matching region in that collection.
/// Collections without such labels keep the system's choice.
pub(super) fn regional_face(bytes: &[u8], c: char, region: Region) -> Option<u32> {
    let suffix = match region {
        Region::Simplified => " SC",
        Region::Traditional => " TC",
        Region::Japanese => " JP",
        Region::Korean => " KR",
    };
    // A corrupt face count must not turn one request into an unbounded scan.
    let count = ttf_parser::fonts_in_collection(bytes)?.min(64);
    (0..count).find(|&index| {
        let Ok(face) = ttf_parser::Face::parse(bytes, index) else {
            return false;
        };
        face.names().into_iter().any(|name| {
            name.name_id == ttf_parser::name_id::FAMILY
                && name
                    .to_string()
                    .is_some_and(|family| family.ends_with(suffix))
        }) && face.glyph_index(c).is_some()
    })
}

/// Noto Sans SC cut down to the Han characters of the languages' own names (`assets/fonts`, SIL OFL
/// 1.1; how to regenerate it is in `assets/fonts/README.md`). It is available before either catalog face is needed.
const LANGUAGE_NAMES: &[u8] = include_bytes!("../../../assets/fonts/NotoSansSC-language-names.otf");

/// The bundled font for the languages' own names, on the reference baseline.
pub(super) fn language_names_font(reference: &[u8]) -> egui::FontData {
    let offset = baseline_offset(LANGUAGE_NAMES, 0, reference).unwrap_or_default();
    shifted(egui::FontData::from_static(LANGUAGE_NAMES), offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTER: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");

    #[test]
    fn each_catalog_has_the_correct_regional_face_and_falls_through_for_missing_characters() {
        for (region, bytes) in [
            (Region::Simplified, SIMPLIFIED),
            (Region::Traditional, TRADITIONAL),
        ] {
            let face = subset(region, '价', INTER).unwrap();
            assert!(std::ptr::eq(face.bytes(), bytes));
            assert!(subset(region, '𠀀', INTER).is_none());
        }
        assert!(subset(Region::Japanese, '一', INTER).is_none());
        assert!(regional_face(b"bad", '价', Region::Simplified).is_none());
    }

    #[test]
    fn a_collection_uses_the_regional_face_only_if_it_has_the_character() {
        // The same two faces as a collection, with file-relative offsets.
        let mut ttc = b"ttcf\x00\x01\x00\x00\x00\x00\x00\x02".to_vec();
        for start in [20, 20 + SIMPLIFIED.len()] {
            ttc.extend((start as u32).to_be_bytes());
        }
        for font in [SIMPLIFIED, TRADITIONAL] {
            let start = ttc.len();
            ttc.extend(font);
            let count = u16::from_be_bytes(font[4..6].try_into().unwrap());
            for n in 0..usize::from(count) {
                let off = 20 + 16 * n;
                let base = u32::from_be_bytes(font[off..off + 4].try_into().unwrap());
                ttc[start + off..start + off + 4]
                    .copy_from_slice(&(base + start as u32).to_be_bytes());
            }
        }
        assert_eq!(regional_face(&ttc, '价', Region::Simplified), Some(0));
        assert_eq!(regional_face(&ttc, '价', Region::Traditional), Some(1));
        assert_eq!(regional_face(&ttc, '价', Region::Japanese), None);
        assert_eq!(regional_face(&ttc, '𠀀', Region::Traditional), None);
    }

    #[test]
    fn the_language_names_font_has_the_tables_its_baseline_is_read_from() {
        assert!(baseline_offset(LANGUAGE_NAMES, 0, INTER).is_some());
    }

    /// The Hiragino collection on a Mac: its half-em line gap puts the characters 0.23 em too high
    /// until they are moved.
    #[cfg(target_os = "macos")]
    #[test]
    fn hiragino_sits_lower_than_its_own_metrics_place_it() {
        let Ok(bytes) = std::fs::read("/System/Library/Fonts/Hiragino Sans GB.ttc") else {
            return;
        };
        let shift = baseline_offset(&bytes, 0, INTER).expect("the collection has face 0");
        assert!((0.2..0.27).contains(&shift), "{shift}");
    }
}
