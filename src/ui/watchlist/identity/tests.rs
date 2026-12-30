use super::*;
use local_charts_market_core::DataSource;

#[test]
fn ready_choices_and_individual_switches_always_leave_a_real_identifier() {
    let item = WatchlistInstrument::from_market(DataSource::Alpaca, "ALDR — Alder Systems", "ALDR");
    for preset in Naming::ALL {
        let mut style = Identity::row(Density::Slim);
        let mut chart = false;
        preset.apply(&mut style, &mut chart);
        assert!(preset.matches(style, chart));
        let names = style.names(&item, None);
        if preset == Naming::Name {
            assert_eq!(names.first, "Alder Systems");
        } else {
            assert_eq!(names.first, "ALDR");
        }
        assert_eq!(
            names.second.as_deref(),
            style.both.then_some("Alder Systems")
        );
        assert_eq!(
            style.subtitle,
            matches!(preset, Naming::Below | Naming::Everything)
        );
        assert_eq!(chart, preset == Naming::Everything);
        for (piece, show) in [
            (Lead::Ticker, false),
            (Lead::CompanyName, false),
            (Lead::CompanyName, true),
            (Lead::Ticker, true),
        ] {
            style.set(piece, show);
            assert_eq!(style.shows(piece), show);
            assert!(style.shows(Lead::Ticker) || style.shows(Lead::CompanyName));
            assert!(!style.primary(&item).is_empty());
        }
    }
}

#[test]
fn no_identity_preset_exposes_a_prediction_token_or_repeats_an_unknown_name() {
    let mut prediction =
        WatchlistInstrument::from_market(DataSource::Polymarket, "Will it rain?", "opaque-token");
    prediction.label = "opaque-token".into();
    let stock = WatchlistInstrument::from_market(DataSource::Alpaca, "ALDR", "ALDR");
    for preset in Naming::ALL {
        let mut style = Identity::company(Density::Detailed);
        let mut chart = false;
        preset.apply(&mut style, &mut chart);
        let words = style.names(&prediction, None);
        assert_eq!(words.first, "Will it rain?");
        assert!(words.second.is_none());
        let unknown = style.names(&stock, None);
        assert_eq!(unknown.first, "ALDR");
        assert!(unknown.second.is_none());
        if style.shows(Lead::CompanyName) {
            let known = style.names(&stock, Some("Alder Systems"));
            assert!(
                known.first == "Alder Systems" || known.second.as_deref() == Some("Alder Systems")
            );
        }
    }
}
