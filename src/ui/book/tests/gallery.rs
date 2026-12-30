use super::*;
use crate::ui::{render_tests::gallery_dir, theme::AppTheme};

fn save(r: &mut Rig, s: &Snapshot<'_>, name: &str) {
    let out = r.settle(s);
    r.screen.save(name, out);
}

#[test]
#[ignore = "writes the three pages and every state as PNGs"]
fn gallery_of_books() {
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    let f = Fixture::new();
    let empty = Market::new(f.market.contract.clone());
    for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for page in PAGES {
            for (tier, size) in [("s", SMALL_SLOT), ("m", MEDIUM), ("l", LARGE)] {
                let mut r = Rig::new(page, size);
                theme::apply(&r.screen.ctx, app_theme);
                let base = format!("{page:?}-{name}-{tier}");
                let mut v = f.view();
                v.market = &empty;
                v.state = State::Loading;
                save(&mut r, &v, &format!("{base}-loading"));
                for (id, state) in [
                    ("ready", State::Ready),
                    ("readonly", State::ReadOnly("Market data only")),
                    ("lost", State::Lost("Offline")),
                ] {
                    v = f.view();
                    v.state = state;
                    save(&mut r, &v, &format!("{base}-{id}"));
                }
                r.still(&f.view());
                r.sleep_wake();
                v.state = State::Asleep;
                v.market = &empty;
                save(&mut r, &v, &format!("{base}-asleep"));
                v.state = State::Loading;
                save(&mut r, &v, &format!("{base}-waking"));
                let mut limited = f.market.clone();
                v = f.view();
                limited.depth_feed = DepthFeed::Full;
                limited.sales_feed = SalesFeed::Cooldown {
                    until: NOW + 12_000,
                };
                limited.revision += 1;
                v.market = &limited;
                v.depth_used = 3;
                save(&mut r, &v, &format!("{base}-limited"));
                if page == Page::BookTrader {
                    v.unconfirmed = true;
                    save(&mut r, &v, &format!("{base}-pending"));
                    v = f.view();
                    v.account = Some(LIVE);
                    let mut r = Rig::new(page, size);
                    theme::apply(&r.screen.ctx, app_theme);
                    r.text(&v, "Instant OFF");
                    save(&mut r, &v, &format!("{base}-armed"));
                }
                crate::i18n::with_locale(crate::i18n::Locale::PSEUDO, || {
                    save(&mut r, &f.view(), &format!("{base}-pseudo"));
                });
            }
        }
    }
}

#[test]
#[ignore = "writes the controls open for inspection"]
fn gallery_of_book_menus() {
    if gallery_dir().is_none() {
        return;
    }
    let f = Fixture::new();
    let s = f.view();
    for (page, id, target) in [
        (Page::BookTrader, "account", "Demo"),
        (Page::BookTrader, "quantity", "Qty 100 ▾"),
        (Page::BookTrader, "route", "SMART"),
        (Page::BookTrader, "order", "L 75"),
        (Page::BookTrader, "ladder-settings", ""),
        (Page::TimeAndSales, "sales-settings", ""),
        (Page::TimeAndSales, "filter", "All"),
    ] {
        let mut r = Rig::new(page, MEDIUM);
        let at = if !target.is_empty() {
            r.find(&s, target)
        } else {
            r.settle(&s);
            pos2(
                // The ladder's settings icon sits just left of the 84-point Instant button.
                MEDIUM.x
                    - if page == Page::BookTrader {
                        84. + 12.
                    } else {
                        13.
                    },
                14.,
            )
        };
        if id == "order" {
            r.right_click(&s, at);
        } else {
            r.click(&s, at);
        }
        save(&mut r, &s, &format!("menu-{id}"));
    }
}

#[test]
#[ignore = "writes short panels, market-specific states and edited fields"]
fn gallery_of_compact_states() {
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    let f = Fixture::new();
    let s = f.view();
    for (name, size) in [
        ("slot", SMALL_SLOT),
        ("edge", vec2(420., 220.)),
        ("wide", vec2(760., 316.)),
    ] {
        for page in PAGES {
            let mut r = Rig::new(page, size);
            theme::apply(&r.screen.ctx, AppTheme::Dark);
            let base = format!("extra-{name}-{page:?}");
            save(&mut r, &s, &format!("{base}-base"));
            let mut empty = Market::new(s.market.contract.clone());
            empty.depth_feed = DepthFeed::Resetting;
            empty.sales_feed = SalesFeed::Cooldown {
                until: NOW + 12_000,
            };
            let mut other = f.view();
            other.market = &empty;
            other.state = State::Loading;
            let mut new = Rig::new(page, size);
            save(&mut new, &other, &format!("{base}-reset"));
            other.state = State::Lost("Offline");
            other.unconfirmed = true;
            save(&mut r, &other, &format!("{base}-cold"));
            let mut r = Rig::new(page, size);
            r.settle(&s);
            match page {
                Page::BookTrader => {
                    let mut blocked = f.view();
                    blocked.listing = Listing::Canadian;
                    save(&mut r, &blocked, &format!("{base}-blocked"));
                    r.text(
                        &s,
                        if size.x < 420. {
                            "100 ▾"
                        } else {
                            "Qty 100 ▾"
                        },
                    );
                    save(&mut r, &s, &format!("{base}-qty"));
                    r.text(&s, "Qty");
                    r.frame(&s, vec![Event::Text("0".into())]);
                    save(&mut r, &s, &format!("{base}-invalid"));
                }
                Page::Depth => {
                    r.text(&s, "Odd lots");
                    let p = r.find(&s, "273.04");
                    r.frame(&s, vec![Event::PointerMoved(p)]);
                    if size.y < 280. {
                        r.frame(&s, stroke(Key::C));
                    }
                    save(&mut r, &s, &format!("{base}-odd"));
                    r.click(&s, pos2(size.x - 39., 14.));
                    save(&mut r, &s, &format!("{base}-group"));
                }
                Page::TimeAndSales => {
                    r.frame(&s, vec![Event::PointerMoved(size.to_pos2() * 0.5)]);
                    r.frame(&s, stroke(Key::Space));
                    let mut f2 = Fixture::new();
                    f2.append(5321);
                    save(&mut r, &f2.view(), &format!("{base}-paused"));
                    r.click(&s, pos2(size.x - 13., 14.));
                    save(&mut r, &s, &format!("{base}-settings"));
                    let mut r = Rig::new(page, size);
                    r.settle(&s);
                    if size.x < 420. {
                        r.click(&s, pos2(size.x - 67., 14.));
                    } else {
                        r.text(&s, "All");
                    }
                    save(&mut r, &s, &format!("{base}-filter"));
                    let mut option = f.market.clone();
                    option.contract.product = Product::Option { expiry: 20271119 };
                    option.contract.multiplier = p("100");
                    option.contract.symbol = "XYZ Nov 280 C".into();
                    option.sales_feed = SalesFeed::Options;
                    let mut snap = f.view();
                    snap.market = &option;
                    save(&mut Rig::new(page, size), &snap, &format!("{base}-options"));
                    let mut failed = Market::new(option.contract.clone());
                    failed.sales_error = Some(FeedError::Refused(354));
                    let mut refused = f.view();
                    refused.market = &failed;
                    refused.state = State::Loading;
                    save(
                        &mut Rig::new(page, size),
                        &refused,
                        &format!("{base}-refused"),
                    );
                    let mut fallback = f.market.clone();
                    fallback.sales_feed = SalesFeed::Volume;
                    snap.market = &fallback;
                    save(&mut Rig::new(page, size), &snap, &format!("{base}-volume"));
                }
            }
        }
    }
}
