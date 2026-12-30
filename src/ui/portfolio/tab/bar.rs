//! The Portfolio tab's bar, on the shared flat bar (`ui::kit::bar`) so it is as tall and looks
//! like the chart's toolbar: the portfolio and currency pull-downs on the left; the privacy
//! toggle, the Import or Export menu and Add Transaction on the right (the last two only once
//! there is a portfolio to add to).

use super::{
    CreateState, ManageState, PORTFOLIO_CURRENCIES, PendingExport, PortfolioHost, PortfolioSection,
    PortfolioTab, add_transaction_picker, cmc_destination, currency_choice, has_portfolio_scope,
    import_export_actions, portfolio,
};
use crate::i18n::tr;
use crate::model::portfolio::PortfolioLedgerSnapshot;
use crate::ui::icons::Icon;
use crate::ui::kit::bar::{self, Button, Item};
use crate::ui::kit::header_controls;
use crate::ui::{kit, theme};
use eframe::egui::{self, Response, Ui};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BarAction {
    AddTransaction,
    TogglePrivacy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BarMenu {
    Portfolio,
    Currency,
    ImportExport,
}

type BarItem = Item<BarAction, BarMenu>;
type BarButton = Button<BarAction, BarMenu>;

/// What the bar shows, from the tab's state: names and flags only, so the items own no borrow of
/// the tab and the popups can change it.
struct BarState {
    portfolio: String,
    currency: &'static str,
    /// The valuation is being rebuilt in the new currency; it cannot be changed again until it lands.
    converting: bool,
    privacy: bool,
    /// There is a portfolio to add transactions to, import into or export from.
    has_scope: bool,
}

fn items(state: &BarState) -> (Vec<BarItem>, Vec<BarItem>) {
    let mut portfolio = BarButton::new("portfolio", tr!("Choose portfolio"))
        .icon(Icon::Briefcase)
        .label(state.portfolio.as_str())
        .with_menu(BarMenu::Portfolio)
        .chevron();
    portfolio.weight = kit::SEMIBOLD;
    let mut currency = BarButton::new("currency", tr!("Reporting currency"))
        .icon(Icon::Banknote)
        .label(state.currency)
        .enabled(!state.converting)
        .busy(state.converting)
        .with_menu(BarMenu::Currency)
        .chevron();
    currency.keep_label = true;
    let left = vec![Item::Button(portfolio), Item::Button(currency)];

    let mut right = Vec::new();
    if state.has_scope {
        right.push(Item::Button(
            BarButton::new("import-export", tr!("Import or Export"))
                .icon(Icon::Download)
                .label(tr!("Import"))
                .with_menu(BarMenu::ImportExport),
        ));
        right.push(Item::Button(
            BarButton::new("add-transaction", tr!("Add a transaction"))
                .icon(Icon::Plus)
                .label(tr!("Add Transaction"))
                .on_click(BarAction::AddTransaction),
        ));
    }
    right.push(Item::Button(
        BarButton::new(
            "privacy",
            if state.privacy {
                tr!("Reveal portfolio values")
            } else {
                tr!("Hide portfolio values")
            },
        )
        .icon(if state.privacy {
            Icon::EyeSlash
        } else {
            Icon::Eye
        })
        .active(state.privacy)
        .on_click(BarAction::TogglePrivacy),
    ));
    (left, right)
}

// Draw the main action in the same strip as the bar's flat controls. When
// space is tight the bar supplies the compact icon version of every action.
fn controls(
    ui: &mut Ui,
    state: &BarState,
    selected: &mut PortfolioSection,
    id: u64,
    mut popup: impl FnMut(&mut Ui, BarMenu, &Response),
) -> (Vec<BarAction>, bool) {
    let area = ui.max_rect();
    let (left, right) = items(state);
    let add = tr!("Add Transaction");
    let add_width = kit::neutral_button_width(ui, add, 132.);
    let wide = state.has_scope && area.width() >= 420. + add_width;
    let eye = 52.;
    let mut middle = area;
    let mut main = area;
    if wide {
        main.max.x -= eye + add_width;
    }
    let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(main));
    let mut actions = bar::show(
        &mut bar_ui,
        &left,
        if wide { &right[..1] } else { &right },
        |ui, menu, response, _| {
            match menu {
                BarMenu::Portfolio => {
                    middle.min.x = response.rect.right() + if state.converting { 96. } else { 0. }
                }
                BarMenu::Currency => middle.min.x = response.rect.right(),
                BarMenu::ImportExport => middle.max.x = response.rect.left(),
            }
            popup(ui, menu, response);
        },
    );
    if wide {
        let mut add_ui = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
            egui::pos2(main.right(), area.center().y - 16.),
            egui::vec2(add_width, 32.),
        )));
        if crate::ui::accessibility::label(
            kit::neutral_button(&mut add_ui, add, true, true, false, add_width),
            tr!("Add a transaction"),
        )
        .clicked()
        {
            actions.push(BarAction::AddTransaction);
        }
        let mut eye_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("privacy-control")
                .max_rect(area.with_min_x(area.right() - eye)),
        );
        actions.extend(bar::show(
            &mut eye_ui,
            &right[right.len() - 1..],
            &[],
            |_, _, _, _| {},
        ));
    }
    let inline = wide && sections(ui, middle.shrink2(egui::vec2(12., 0.)), selected, id, true);
    ui.painter().hline(
        area.x_range(),
        area.bottom() - 0.5,
        egui::Stroke::new(1., theme::separator()),
    );
    (actions, inline)
}

/// The same four targets in one bar or a second row. Labels set the widths,
/// including in a translated interface. With less room the icons carry them.
pub(super) fn sections(
    ui: &mut Ui,
    area: egui::Rect,
    selected: &mut PortfolioSection,
    id: u64,
    inline: bool,
) -> bool {
    let titles = PortfolioSection::ALL.map(|section| {
        kit::galley(
            ui,
            section.label(),
            kit::size::CALLOUT,
            kit::SEMIBOLD,
            egui::Color32::PLACEHOLDER,
            f32::INFINITY,
        )
    });
    let words: f32 = titles.iter().map(|t| t.size().x).sum();
    if inline && area.width() < words + 80. {
        return false;
    }
    let icons_only = words + 48. > area.width();
    let gap = ((area.width() - words) / 4.).min(48.);
    let mut x = area.left()
        + if inline {
            ((area.width() - words - 4. * gap) * 0.35).clamp(0., 68.)
        } else {
            0.
        };
    for (section, title) in PortfolioSection::ALL.into_iter().zip(titles) {
        let width = if icons_only {
            area.width() / 4.
        } else {
            title.size().x + gap
        };
        let rect = area.with_min_x(x).with_max_x(x + width);
        x += width;
        let is_current = section == *selected;
        let button = ui.interact(
            rect,
            egui::Id::unique(("portfolio-section", id, section as usize)),
            egui::Sense::click(),
        );
        let button = crate::ui::accessibility::selected_as(
            button,
            egui::Role::Tab,
            section.label(),
            is_current,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        if button.clicked() {
            *selected = section;
        }
        let active = button.hovered() || button.has_focus();
        let color = if active || is_current {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        if active {
            ui.painter()
                .rect_filled(rect.shrink2(egui::vec2(2., 5.)), 5., theme::ink(14));
        }
        let bar_width = if icons_only {
            crate::ui::icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(17.)),
                section.icon(),
                color,
            );
            button.on_hover_text(section.label());
            32.
        } else {
            let w = title.size().x;
            ui.painter()
                .galley(rect.center() - title.size() / 2., title, color);
            w + 10.
        };
        if is_current {
            ui.painter().hline(
                rect.center().x - bar_width / 2. ..=rect.center().x + bar_width / 2.,
                rect.bottom() - 1.5,
                egui::Stroke::new(2., theme::text_primary()),
            );
        }
    }
    true
}

impl PortfolioTab {
    pub(super) fn show_bar(&mut self, ui: &mut Ui, host: &mut PortfolioHost) -> bool {
        let snapshot = host.snapshot();
        let state = BarState {
            portfolio: snapshot
                .selected_portfolio_id
                .and_then(|id| {
                    snapshot
                        .portfolios
                        .iter()
                        .find(|portfolio| portfolio.id == id)
                })
                .map_or(tr!("All Portfolios"), |portfolio| portfolio.name.as_str())
                .to_owned(),
            currency: self.reporting_currency.code(),
            // Converting every transaction rebuilds the valuation from scratch.
            converting: self.valuation.converting(),
            privacy: self.privacy,
            has_scope: has_portfolio_scope(snapshot),
        };
        let mut section = self.section;
        let chosen_before = self.reporting_currency;
        let mut selection = None;
        let (actions, inline) = controls(
            ui,
            &state,
            &mut section,
            self.id,
            |ui, menu, response| match menu {
                BarMenu::Portfolio => self.portfolio_menu(ui, response, &mut selection, snapshot),
                BarMenu::Currency => self.currency_menu(ui, response),
                BarMenu::ImportExport => self.import_export_menu(ui, response, snapshot),
            },
        );
        self.section = section;
        if self.reporting_currency != chosen_before {
            host.set_reporting_currency(snapshot.selected_portfolio_id, self.reporting_currency);
        }
        if let Some(selected) = selection {
            let _ = host.select(selected);
        }
        for action in actions {
            match action {
                BarAction::AddTransaction => self.picker = Some(add_transaction_picker()),
                BarAction::TogglePrivacy => {
                    host.set_privacy_mode(!self.privacy);
                    self.privacy = host.privacy_mode();
                }
            }
        }
        inline
    }

    fn portfolio_menu(
        &mut self,
        ui: &mut Ui,
        response: &Response,
        selection: &mut Option<Option<u64>>,
        snapshot: &PortfolioLedgerSnapshot,
    ) {
        let all_portfolios = tr!("All Portfolios");
        let create_portfolio = tr!("Create Portfolio…");
        let manage_portfolios = tr!("Manage Portfolios…");
        let labels: Vec<&str> = [all_portfolios, create_portfolio, manage_portfolios]
            .into_iter()
            .chain(
                snapshot
                    .portfolios
                    .iter()
                    .filter(|portfolio| !portfolio.is_archived)
                    .map(|portfolio| portfolio.name.as_str()),
            )
            .collect();
        kit::fitted_menu(ui, response, egui::RectAlign::BOTTOM_START, &labels, |ui| {
            if header_controls::choice(ui, all_portfolios, snapshot.selected_portfolio_id.is_none())
            {
                *selection = Some(None);
            }
            header_controls::separator(ui);
            for portfolio in snapshot
                .portfolios
                .iter()
                .filter(|portfolio| !portfolio.is_archived)
            {
                if header_controls::choice(
                    ui,
                    &portfolio.name,
                    snapshot.selected_portfolio_id == Some(portfolio.id),
                ) {
                    *selection = Some(Some(portfolio.id));
                }
            }
            header_controls::separator(ui);
            if header_controls::action(ui, Icon::Plus, create_portfolio) {
                self.create = Some(CreateState::default());
            }
            if header_controls::action(ui, Icon::Sliders, manage_portfolios) {
                self.manage = Some(ManageState::default());
            }
        });
    }

    fn currency_menu(&mut self, ui: &mut Ui, response: &Response) {
        let labels: Vec<String> = PORTFOLIO_CURRENCIES
            .iter()
            .map(|currency| currency_choice(*currency))
            .collect();
        let current = self.reporting_currency;
        kit::fitted_menu(ui, response, egui::RectAlign::BOTTOM_START, &labels, |ui| {
            for currency in PORTFOLIO_CURRENCIES {
                if header_controls::choice(ui, &currency_choice(currency), currency == current) {
                    self.reporting_currency = currency;
                }
            }
        });
    }

    fn import_export_menu(
        &mut self,
        ui: &mut Ui,
        response: &Response,
        snapshot: &PortfolioLedgerSnapshot,
    ) {
        let ctx = ui.ctx().clone();
        let actions = import_export_actions();
        let [
            import_csv,
            import_cmc,
            export_transactions,
            export_holdings,
            export_history,
        ] = actions;
        kit::fitted_menu(
            ui,
            response,
            egui::RectAlign::BOTTOM_END,
            &actions[..],
            |ui| {
                if header_controls::action(ui, Icon::Download, import_csv) {
                    self.import.begin_import_csv(&ctx);
                }
                if header_controls::action(ui, Icon::Download, import_cmc) {
                    self.import
                        .begin_import_cmc(&ctx, cmc_destination(snapshot));
                }
                header_controls::separator(ui);
                if header_controls::action(ui, Icon::ShareUp, export_transactions) {
                    let text = portfolio::csv::export_transactions(
                        &snapshot.transactions,
                        &snapshot.portfolios,
                    );
                    self.import.begin_export(
                        &ctx,
                        text,
                        crate::host::portfolio::import_flow::CSV_FILENAME,
                    );
                }
                if header_controls::action(ui, Icon::ShareUp, export_holdings) {
                    self.pending_export = Some(PendingExport::Holdings);
                }
                if header_controls::action(ui, Icon::ShareUp, export_history) {
                    self.pending_export = Some(PendingExport::History);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::kit::bar::{EDGE, HEIGHT};
    use eframe::egui::{Rect, pos2, vec2};

    fn state(has_scope: bool) -> BarState {
        BarState {
            portfolio: "Long-term holdings".to_owned(),
            currency: "USD",
            converting: false,
            privacy: false,
            has_scope,
        }
    }

    fn actions_of(items: &[BarItem]) -> Vec<(Option<BarAction>, bool)> {
        items
            .iter()
            .filter_map(|item| match item {
                Item::Button(button) => Some((button.action, button.enabled)),
                Item::Separator => None,
            })
            .collect()
    }

    fn screen(width: f32) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, HEIGHT))),
            ..Default::default()
        }
    }

    #[test]
    fn a_ledger_without_portfolios_keeps_only_the_privacy_toggle_on_the_right() {
        let (left, right) = items(&state(false));
        assert_eq!(left.len(), 2, "the portfolio and the currency");
        assert_eq!(
            actions_of(&right),
            vec![(Some(BarAction::TogglePrivacy), true)]
        );
    }

    #[test]
    fn add_transaction_and_import_export_come_with_a_portfolio() {
        let (_, right) = items(&state(true));
        let actions = actions_of(&right);
        assert!(actions.contains(&(Some(BarAction::AddTransaction), true)));
        assert!(actions.contains(&(Some(BarAction::TogglePrivacy), true)));
        // The Import or Export menu has no click action of its own.
        assert!(actions.contains(&(None, true)));
    }

    #[test]
    fn the_currency_cannot_change_while_the_valuation_converts() {
        let mut converting = state(true);
        converting.converting = true;
        let (left, _) = items(&converting);
        let currency = match &left[1] {
            Item::Button(button) => button,
            Item::Separator => panic!("the currency is a button"),
        };
        assert!(!currency.enabled && currency.busy);
        let (left, _) = items(&state(true));
        match &left[1] {
            Item::Button(button) => assert!(button.enabled && !button.busy),
            Item::Separator => panic!("the currency is a button"),
        }
    }

    #[test]
    fn the_bar_keeps_every_button_at_the_narrowest_window_without_overlap() {
        let ctx = egui::Context::default();
        for width in [1400.0_f32, 960.0] {
            let (left, right) = items(&state(true));
            let mut placed = Vec::new();
            let mut frame = ctx.run_ui(screen(width), |ui| {
                placed = bar::geometry(ui, &left, &right, width).1;
            });
            frame.textures_delta.clear();
            assert_eq!(placed.len(), 5, "nothing is dropped at {width}");
            placed.sort_by(|a, b| a.from.total_cmp(&b.from));
            for pair in placed.windows(2) {
                assert!(pair[0].to <= pair[1].from, "overlap at {width}");
            }
            assert!(placed.last().expect("buttons").to <= width - EDGE + 0.5);
        }
    }

    /// Pictures of the bar at two widths in both themes, to compare with the chart toolbar's.
    #[test]
    #[ignore = "writes images for a person to look at"]
    fn gallery_of_the_bar() {
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::theme;
        if gallery_dir().is_none() {
            return;
        }
        let _theme = theme::RestoreDefaultTheme;
        for (theme_name, app_theme) in [
            ("dark", theme::AppTheme::Dark),
            ("light", theme::AppTheme::Light),
        ] {
            for width in [1400.0_f32, 960.0] {
                let mut screen = Screen::new(vec2(width, HEIGHT));
                theme::apply(&screen.ctx, app_theme);
                let mut section = PortfolioSection::Overview;
                let mut last = None;
                for _ in 0..3 {
                    last = Some(screen.run(Vec::new(), |ui| {
                        controls(ui, &state(true), &mut section, 1, |_, _, _| {});
                    }));
                }
                screen.save(
                    &format!("portfolio-bar-{width}-{theme_name}"),
                    last.expect("a frame"),
                );
            }
        }
    }
}
