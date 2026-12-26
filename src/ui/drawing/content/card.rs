//! The card a Post drawing paints on the chart: native shapes and text, no web view. It shows what
//! the link proves (the service, an X handle, an id, the post's time) and, only once the user asked
//! for a preview, what that returned. Nothing else
//! is ever shown: no avatar, counts or text are made up to fill the card.

use crate::i18n::tr;
use crate::model::annotation::link_card::{LinkCard, SERVICE};
use eframe::egui::{self, Painter, Rect};
#[cfg(test)]
use eframe::egui::{Color32, vec2};
/// The words of a card, before they are laid out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CardText {
    pub service: &'static str,
    /// The handle of the post.
    pub headline: String,
    pub title: String,
    pub excerpt: String,
    pub footer: String,
}

impl CardText {
    pub fn of(card: &LinkCard) -> Self {
        let link = &card.link;
        let meta = card.meta.as_ref();
        let fetched_title = meta
            .map(|meta| meta.title.clone())
            .filter(|t| !t.is_empty());
        let title = fetched_title.unwrap_or_else(|| tr!("Post {id}", id = link.id));
        let mut footer = Vec::new();
        match meta {
            _ if card.local_text.is_some() => footer.push(tr!("Local copy").to_owned()),
            // With the author's picture the handle is already beside it.
            Some(meta) if meta.avatar.is_some() => {}
            Some(meta) => {
                if !meta.author.is_empty() {
                    footer.push(meta.author.clone());
                }
            }
            None => footer.push(tr!("Preview not fetched").to_owned()),
        }
        if let Some(time) = link.time_ms() {
            footer.push(crate::ui::drawing::content::reader::timestamp(time));
        }
        Self {
            service: SERVICE,
            headline: link.headline(),
            title,
            excerpt: card.body().to_owned(),
            footer: footer.join(" · "),
        }
    }
}

/// Draft and snapshot fallbacks use the same reader at the start of its text.
pub fn paint(
    painter: &Painter,
    rect: Rect,
    card: &LinkCard,
    opacity: f32,
    avatar: Option<egui::TextureId>,
) {
    super::reader::paint(
        painter,
        rect,
        card,
        opacity,
        avatar,
        0.0,
        Default::default(),
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::annotation::link_card::{Link, LinkMeta};

    fn post() -> LinkCard {
        LinkCard::new(Link::parse("https://x.com/degenview/status/1750000000000000000").unwrap())
    }

    #[test]
    fn a_card_with_no_preview_says_only_what_its_link_proves() {
        let words = CardText::of(&post());
        assert_eq!(words.service, "X");
        assert_eq!(words.headline, "@degenview");
        assert_eq!(words.title, "Post 1750000000000000000");
        assert!(words.excerpt.is_empty(), "no text is made up");
        assert!(
            words.footer.starts_with("Preview not fetched · "),
            "{words:?}"
        );
        // A post numbered before snowflake ids has no time to show.
        let old = CardText::of(&LinkCard::new(
            Link::parse("https://x.com/jack/status/20").unwrap(),
        ));
        assert_eq!(old.footer, "Preview not fetched");
    }

    #[test]
    fn a_fetched_preview_replaces_the_link_derived_words_and_nothing_else() {
        let mut card = post();
        card.meta = Some(LinkMeta {
            title: "A title".into(),
            author: "Some Author".into(),
            excerpt: "The post's words".into(),
            fetched_at_ms: 1,
            ..Default::default()
        });
        let words = CardText::of(&card);
        assert_eq!(words.title, "A title");
        assert_eq!(words.excerpt, "The post's words");
        assert!(words.footer.starts_with("Some Author · "), "{words:?}");
    }

    #[test]
    fn a_card_with_an_author_picture_paints_it_inside_its_rectangle_loaded_or_not() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_offscreen(&ctx);
        let mut card = post();
        card.meta = Some(LinkMeta {
            title: "A long author name that has to be cut".into(),
            author: "@degenview".into(),
            excerpt: "The post's words, a good few of them so that they wrap and are cut.".into(),
            avatar: Some("a".repeat(64)),
            ..LinkMeta::default()
        });
        let texture = ctx.load_texture(
            "avatar-test",
            egui::ColorImage::filled([4, 4], Color32::RED),
            egui::TextureOptions::LINEAR,
        );
        for avatar in [None, Some(texture.id())] {
            for size in [[180.0, 96.0], [300.0, 132.0], [640.0, 480.0]] {
                let rect = Rect::from_min_size(egui::pos2(20.0, 20.0), vec2(size[0], size[1]));
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(800.0, 600.0),
                        )),
                        ..Default::default()
                    },
                    |ui| paint(&ui.painter_at(rect), rect, &card, 1.0, avatar),
                );
                output.textures_delta.clear();
                let textured = output.shapes.iter().any(|clipped| {
                    matches!(&clipped.shape, egui::Shape::Rect(r) if r.fill_texture_id() == texture.id())
                });
                assert_eq!(textured, avatar.is_some(), "{size:?}");
                for clipped in &output.shapes {
                    assert!(
                        rect.expand(1.0).contains_rect(clipped.clip_rect),
                        "{size:?}"
                    );
                }
            }
        }
    }
}
