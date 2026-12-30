//! Installed fonts for user text beyond the bundled catalog glyphs.
//! egui's system provider enumerates faces on a background thread and
//! shares mapped bytes on demand. Choose a regional face where possible
//! and align its baseline with Inter.
//!
//! egui lays text out left to right by runs of one font and has no bidirectional algorithm, so text
//! of a right-to-left script is shaped right within a word, and its words stay in the order typed.

use super::INTER;
use super::baseline::{baseline_offset, shifted};
use eframe::egui;
use egui_system_font_provider::SystemFontProvider;
use std::sync::{Arc, LazyLock};

/// One for the whole run: it lists the installed fonts, on a thread of its own, the first time.
static PROVIDER: LazyLock<Arc<SystemBaseline>> =
    LazyLock::new(|| Arc::new(SystemBaseline(SystemFontProvider::new())));

/// The provider to install after `han_fallback`'s: `Context::set_font_providers`.
pub(super) fn provider() -> Arc<dyn egui::FontProvider> {
    PROVIDER.clone()
}

struct SystemBaseline(SystemFontProvider);

impl egui::FontProvider for SystemBaseline {
    fn font_for(&self, request: &egui::FallbackRequest<'_>) -> Option<egui::FontInsert> {
        let mut found = self.0.font_for(request)?;
        super::han_fallback::select_face(&mut found, request.cluster.chars().next()?);
        let offset = baseline_offset(found.data.bytes(), found.data.index, INTER);
        found.data = shifted(found.data, offset.unwrap_or_default());
        Some(found)
    }
}

/// On a Mac, which ships a font for each of the scripts tried.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_context_draws_other_scripts_only_with_the_system_s_fonts() {
        let draws = |text: &str, with_provider: bool| {
            let ctx = egui::Context::default();
            super::super::install_fonts(&ctx);
            if !with_provider {
                ctx.set_font_providers(Vec::new());
            }
            let mut output = ctx.run_ui(Default::default(), |_| {});
            output.textures_delta.clear();
            let font = egui::FontId::proportional(14.0);
            ctx.fonts_mut(|fonts| fonts.has_glyphs(&font, text))
        };
        for text in ["السعر", "قیمت", "מחיר", "ราคา", "விலை", "দাম"]
        {
            assert!(!draws(text, false), "{text} without the provider");
            assert!(draws(text, true), "{text} with the provider");
        }
    }
}
