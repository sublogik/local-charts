use super::*;

#[test]
#[ignore = "writes synthetic News gallery PNGs to DEGENVIEW_GALLERY_DIR"]
fn news_gallery() {
    let _restore = RestoreDefaultTheme;
    for (name, theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for (tier, size) in [("s", SMALL), ("m", MEDIUM), ("l", LARGE)] {
            for kind in [
                "loading",
                "ready",
                "lost",
                "readonly",
                "asleep",
                "empty",
                "reader",
                "fetch",
                "external",
                "search",
                "unavailable",
                "failed",
                "long",
                "partial",
                "alone",
            ] {
                let mut snap = sample(25);
                match kind {
                    "loading" => snap = Snapshot::default(),
                    "empty" => snap.page = Page::default(),
                    "lost" => {
                        snap.state = State::Lost;
                        snap.checks.ibkr = Some(NOW - 300_000);
                        snap.checks.finnhub = Some(NOW - 12_000);
                        snap.checks.sec = Some(NOW - 20_000);
                    }
                    "alone" => {
                        snap.state = State::Lost;
                        snap.page = Page::default();
                        snap.providers = snap.providers[1..2].into();
                        snap.missing = [Source::Sec, Source::Finnhub].into();
                    }
                    "readonly" => {
                        snap.providers = snap.providers[..3].into();
                        snap.state = State::ReadOnly("Read only".into());
                    }
                    "asleep" => snap.state = State::Asleep,
                    "search" => {
                        snap.settings.search = "cloud".into();
                        snap.settings.unread = true;
                        snap.page.rows = snap.page.rows[..1].into();
                    }
                    "reader" | "fetch" | "external" | "long" | "failed" => {
                        let body = match kind {
                            "fetch" => Body::Loading,
                            "failed" => Body::Failed,
                            "external" => Body::Ready(Article::from_text(
                                "",
                                Some("https://news.example/story"),
                            )),
                            "long" => Body::Ready(Article::from_text(
                                &"The result was unchanged. ".repeat(8_000),
                                None,
                            )),
                            _ => article(),
                        };
                        snap.reader = Some(Reader {
                            row: snap.page.rows[0].clone(),
                            body,
                        });
                        snap.context.canadian = kind == "external";
                    }
                    "unavailable" => {
                        snap.unavailable =
                            [Source::Finnhub, Source::Ibkr(Code::new("DJNL").unwrap())].into()
                    }
                    "partial" => {
                        snap.incomplete = true;
                        snap.more_history = true;
                        snap.page.has_older = true;
                        snap.page.has_newer = true;
                    }
                    _ => {
                        snap.page.has_older = true;
                        snap.page.has_newer = true;
                    }
                }
                let mut screen = Screen::new(size);
                theme::apply(&screen.ctx, theme);
                let mut view = View::new(42);
                let draw = |view: &mut View, screen: &mut Screen| {
                    screen.run(vec![], |ui| {
                        view.show(ui, &snap);
                    })
                };
                for _ in 0..3 {
                    draw(&mut view, &mut screen);
                }
                let out = draw(&mut view, &mut screen);
                screen.save(&format!("news-{name}-{tier}-{kind}"), out);
            }
            for menu in ["sources", "many", "missing", "row"] {
                let mut snap = sample(25);
                if menu == "missing" {
                    snap.missing = [Source::Sec, Source::Finnhub].into();
                    snap.providers = snap.providers[..3].into();
                }
                if menu == "many" {
                    let mut providers = snap.providers.to_vec();
                    for code in [
                        "BRFUPDN", "DJ-N", "DJ-RTA", "DJ-RTE", "DJ-RTG", "DJ-RTPRO", "DJ", "DJTOP",
                        "FLY", "BZ",
                    ] {
                        providers.push(Provider {
                            source: Source::Ibkr(Code::new(code).unwrap()),
                            name: code.into(),
                        });
                    }
                    snap.providers = providers.into();
                }
                let mut scene = Scene::new(size, snap);
                theme::apply(&scene.screen.context(), theme);
                scene.settle();
                if menu != "row" {
                    if scene.screen.words().iter().any(|s| s == "Sources") {
                        scene.click("Sources");
                    } else {
                        scene.button("Sources");
                    }
                } else {
                    scene.right_click(1);
                }
                assert!(scene.screen.popup_open(), "{name} {tier} {menu}");
                scene.run(|s, mut body| s.save(&format!("news-{name}-{tier}-{menu}"), &mut body));
            }
            i18n::with_locale(i18n::Locale::PSEUDO, || {
                let mut snap = sample(35);
                snap.context.symbol = Symbol::new(47, "VERY.LONG.SYMBOL");
                snap.settings.search = "Northwind".into();
                let mut scene = Scene::new(size, snap);
                theme::apply(&scene.screen.context(), theme);
                scene.settle();
                scene.run(|s, mut body| s.save(&format!("news-{name}-{tier}-pseudo"), &mut body));
            });
        }
    }
}

/// The whole tab with its bar, at a usual size, at the least a window of its own gets, and in the
/// longest words.
#[test]
#[ignore = "writes synthetic News gallery PNGs to DEGENVIEW_GALLERY_DIR"]
fn news_tab_gallery() {
    let _restore = RestoreDefaultTheme;
    let feeds = crate::host::news::pages::tests::Rig::new("gallery");
    for (name, theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for (tier, size) in [("normal", vec2(1180., 760.)), ("small", vec2(360., 360.))] {
            for (kind, locale) in [
                ("en", i18n::Locale::ENGLISH),
                ("pseudo", i18n::Locale::PSEUDO),
            ] {
                i18n::with_locale(locale, || {
                    let mut screen = Screen::new(size);
                    theme::apply(&screen.ctx, theme);
                    let mut tab = NewsTab::new(7, Settings::default());
                    let mut last = None;
                    for _ in 0..4 {
                        last = Some(screen.run(vec![], |ui| {
                            assert_eq!(tab.ui(ui, &feeds.host, false, true, None), None);
                        }));
                        let mut snapshot = sample(25);
                        if tier == "normal" {
                            snapshot.reader = Some(Reader {
                                row: snapshot.page.rows[0].clone(),
                                body: article(),
                            });
                        }
                        feeds.host.pretend(7, snapshot);
                    }
                    let last = last.expect("a frame");
                    screen.save(&format!("news-tab-{name}-{tier}-{kind}"), last);
                });
            }
        }
    }
}

#[test]
#[ignore = "writes synthetic reaction and dock PNGs to DEGENVIEW_GALLERY_DIR"]
fn news_reaction_gallery() {
    use local_charts_market_core::{DataSource, InstrumentId, Kline, Timeframe};

    let _restore = RestoreDefaultTheme;
    let mut snap = sample(24);
    let start = NOW.div_euclid(60_000) * 60_000 - 90 * 60_000;
    let bars = Arc::new(
        (0..=90)
            .map(|i| {
                let open = (11500. + (i as f64 * 0.4).sin() * 100. + i as f64 * 10.).round() / 100.;
                Kline {
                    open_time: start + i * 60_000,
                    close_time: start + (i + 1) * 60_000 - 1,
                    open,
                    close: open + 0.25,
                    high: open + 0.5,
                    low: open - 0.5,
                    volume: 100.,
                }
            })
            .collect(),
    );
    let topic = Topic::Us("NWIN".into());
    for (i, row) in Arc::make_mut(&mut snap.page.rows).iter_mut().enumerate() {
        if i % 3 == 0 {
            row.topics = [topic.clone()].into();
        }
        let at = start + (60 - i as i64) * 60_000;
        row.cursor.published = Some(if i % 3 == 0 { at } else { at - 1_000 });
    }
    for (name, theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for (kind, locale) in [
            ("en", i18n::Locale::ENGLISH),
            ("pseudo", i18n::Locale::PSEUDO),
        ] {
            i18n::with_locale(locale, || {
                for (mode, size) in [
                    ("dock", vec2(780., 660.)),
                    ("full", vec2(1140., 700.)),
                    ("small", SMALL),
                ] {
                    let prices = Prices::new(
                        InstrumentId::new(DataSource::Yahoo, "NWIN"),
                        topic.clone(),
                        &bars,
                        Timeframe::MINUTE_1,
                        NOW,
                        NOW,
                        true,
                    )
                    .unwrap();
                    for scale in [1., 1.5, 2.] {
                        let mut screen = Screen::new(size);
                        // Apply the screen's pending default zoom before requesting 100%.
                        screen.run(vec![], |_| {});
                        screen.ctx.set_pixels_per_point(scale);
                        theme::apply(&screen.ctx, theme);
                        let mut view = View::new(10);
                        for reader in [false, true] {
                            snap.reader = reader.then(|| Reader {
                                row: snap.page.rows[0].clone(),
                                body: article(),
                            });
                            let mut draw = |ui: &mut Ui| {
                                if mode == "dock" {
                                    tab::panel_frame(ui, 10, None, |ui| {
                                        view.show_with_prices(ui, &snap, Some(&prices));
                                        None
                                    });
                                } else {
                                    view.show_with_prices(ui, &snap, Some(&prices));
                                }
                            };
                            for _ in 0..3 {
                                screen.run(vec![], &mut draw);
                            }
                            let out = screen.run(vec![], &mut draw);
                            assert_eq!(out.pixels_per_point, scale, "capture the requested zoom");
                            screen
                                .save(&format!("news-{mode}-{name}-{kind}-{scale}-{reader}"), out);
                        }
                    }
                }
            });
        }
    }
}
