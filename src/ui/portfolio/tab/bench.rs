//! What a frame of each page of the Portfolio tab costs, drawing included: ignored, run by name.

use super::*;
use crate::host::portfolio::bench::{Fixture, Market, Meter, SIZES};
use crate::ui::render_tests::Screen;
use std::time::Duration;

#[test]
#[ignore = "measures what a frame of the Portfolio tab costs"]
fn portfolio_tab_frame_cost() {
    let mut meter = Meter::new();
    for size in SIZES {
        let mut fixture = Fixture::new(size);
        let mut tab = PortfolioTab::new(1, fixture.quotes.clone());
        let mut screen = Screen::new(egui::vec2(1_400.0, 900.0));
        theme::apply(&screen.ctx, theme::AppTheme::Dark);
        let mut draw = |tab: &mut PortfolioTab, fixture: &Fixture| {
            let mut host = fixture.host.lock().expect("the host");
            screen.run(Vec::new(), |ui| tab.ui(ui, &mut host))
        };
        for _ in 0..40 {
            draw(&mut tab, &fixture);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(tab.quote_feed.state().projection.is_some(), size > 0);
        for section in PortfolioSection::ALL {
            tab.section = section;
            for _ in 0..5 {
                draw(&mut tab, &fixture);
            }
            meter.repeat(Duration::from_millis(400), || draw(&mut tab, &fixture));
            meter.report(&format!("{size:>6} | {section:?} | quiet"));
        }
        for section in [PortfolioSection::Overview, PortfolioSection::Transactions] {
            tab.section = section;
            for (market, name) in Market::ALL {
                market.play(&mut fixture, Duration::from_millis(3_000), |fixture| {
                    meter.run(|| draw(&mut tab, fixture));
                });
                meter.report(&format!("{size:>6} | {section:?} | {name}"));
            }
        }
    }
}
