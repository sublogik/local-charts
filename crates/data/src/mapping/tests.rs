use super::*;
use crate::decode::{Decoder, Format};
use local_charts_data_core::SymbolCode;
use local_charts_market_core::Timeframe;

fn definition(kind: DataKind) -> SymbolDefinition {
    SymbolDefinition::new(SymbolCode::parse("S").unwrap(), "import", kind)
}

/// Each record of the JSON lines `text` converted.
fn convert(
    definition: &SymbolDefinition,
    mapping: &Mapping,
    text: &str,
) -> Vec<Result<Observation, RowError>> {
    let converter = Converter::new(definition, mapping).unwrap();
    let mut decoder = Decoder::new(&Format::Ndjson).unwrap();
    let mut out = Vec::new();
    let mut each = |record: Record<'_>| out.push(converter.observation(&record, 9));
    decoder.push(text.as_bytes(), &mut each).unwrap();
    decoder.finish(&mut each).unwrap();
    out
}

fn field(name: &str) -> FieldName {
    FieldName::parse(name).unwrap()
}

#[test]
fn numbers_are_read_with_their_separators_and_never_guessed() {
    for (text, comma, expected) in [
        ("1234.5", false, Some(1234.5)),
        ("-1,234,567.25", false, Some(-1_234_567.25)),
        ("1.234,5", true, Some(1234.5)),
        ("0,5", true, Some(0.5)),
        ("1e-3", false, Some(0.001)),
        // A decimal comma read as a thousands separator would be wrong by orders of magnitude.
        ("1,5", false, None),
        ("12,34.5", false, None),
        ("1.5", true, None),
        ("$5", false, None),
        ("inf", false, None),
    ] {
        assert_eq!(number(text, comma), expected, "{text} {comma}");
    }
}

#[test]
fn candles_with_closing_times_and_a_scale() {
    let mut definition = definition(DataKind::Candles);
    definition.resolution = Some(Timeframe::HOUR_1);
    let mut mapping = Mapping::new(
        "t",
        ValueColumns::Candles {
            open: "o".into(),
            high: "h".into(),
            low: "l".into(),
            close: "c".into(),
            volume: Some("v".into()),
        },
    );
    mapping.time_format = TimeFormat::UnixMillis;
    mapping.time_is_close = true;
    mapping.scale = 0.01;
    let rows = convert(
        &definition,
        &mapping,
        concat!(
            "{\"t\":7200000,\"o\":100,\"h\":300,\"l\":50,\"c\":200,\"v\":7}\n",
            "{\"t\":7199999,\"o\":100,\"h\":300,\"l\":50,\"c\":200}\n",
            "{\"t\":7199000,\"o\":100,\"h\":300,\"l\":50,\"c\":200}\n",
        ),
    );
    for row in &rows {
        let observation = row.as_ref().unwrap();
        assert_eq!(observation.event_ms, 3_600_000);
        assert!(matches!(
            observation.values,
            Values::Bar { open, high, close, .. } if open == 1.0 && high == 3.0 && close == 2.0
        ));
    }
    assert!(matches!(
        rows[0].as_ref().unwrap().values,
        Values::Bar { volume: Some(v), .. } if v == 7.0
    ));
    assert!(matches!(
        rows[1].as_ref().unwrap().values,
        Values::Bar { volume: None, .. }
    ));
    // A legal close does not guarantee that its opening time is representable.
    let earliest = jiff::Timestamp::MIN.as_millisecond();
    let row = format!(r#"{{"t":{earliest},"o":1,"h":2,"l":1,"c":2}}"#);
    assert_eq!(
        convert(&definition, &mapping, &row),
        [Err(RowError::Time {
            column: "t".into(),
            error: TimeError::OutOfRange,
        })]
    );
}

#[test]
fn a_short_last_candle_opens_on_its_own_grid() {
    use local_charts_data_core::SessionCalendar::{Continuous, UsEquities};
    let mut mapping = Mapping::new(
        "t",
        ValueColumns::Candles {
            open: "o".into(),
            high: "h".into(),
            low: "l".into(),
            close: "c".into(),
            volume: None,
        },
    );
    mapping.time_is_close = true;
    let clock = TimeReader::new(TimeFormat::Iso8601, "UTC").unwrap();
    for (calendar, zone, length, close, open) in [
        (
            UsEquities,
            "UTC",
            "1h",
            "2026-12-21T21:00:00Z",
            "2026-12-21T20:30:00Z",
        ),
        (
            UsEquities,
            "UTC",
            "4h",
            "2026-12-21T20:59:59Z",
            "2026-12-21T18:30:00Z",
        ),
        (
            UsEquities,
            "UTC",
            "1h",
            "2026-11-27T17:59:59.999Z",
            "2026-11-27T17:30:00Z",
        ),
        (
            Continuous,
            "UTC",
            "22m",
            "2026-12-22T00:00:00Z",
            "2026-12-21T23:50:00Z",
        ),
        // Candles cut from 17:00 New York keep their own opening on a UTC day.
        (
            Continuous,
            "UTC",
            "4h",
            "2026-12-21T21:00:00Z",
            "2026-12-21T17:00:00Z",
        ),
        (
            Continuous,
            "UTC",
            "1h",
            "2026-12-21T15:29:59.999Z",
            "2026-12-21T14:30:00Z",
        ),
        // The New York day that jumps from 01:59 to 03:00 has 23 real hours.
        (
            Continuous,
            "America/New_York",
            "4h",
            "2026-03-09T04:00:00Z",
            "2026-03-09T01:00:00Z",
        ),
    ] {
        let mut series = definition(DataKind::Candles);
        series.resolution = Some(Timeframe::parse(length).unwrap());
        series.time_zone = zone.into();
        series.calendar = calendar;
        let text = format!(r#"{{"t":"{close}","o":1,"h":2,"l":1,"c":2}}"#);
        let row = convert(&series, &mapping, &text).remove(0).unwrap();
        let expected = clock.read(open).unwrap();
        assert_eq!(
            (row.event_ms, row.available_ms),
            (expected, expected),
            "{length} {close}"
        );
    }
}

#[test]
fn a_faulty_row_says_what_is_wrong_with_it() {
    let mapping = Mapping::new("t", ValueColumns::Ticks { price: "p".into() });
    let rows = convert(
        &definition(DataKind::Ticks),
        &mapping,
        concat!(
            "{\"p\":1}\n",
            "{\"t\":\"yesterday\",\"p\":1}\n",
            "{\"t\":\"2024-03-05\"}\n",
            "{\"t\":\"2024-03-05\",\"p\":\"N/A\"}\n",
            "{\"t\":\"2024-03-05\",\"p\":\"cheap\"}\n",
            "oops\n",
        ),
    );
    let time = |error| {
        Err(RowError::Time {
            column: "t".into(),
            error,
        })
    };
    let missing = Err(RowError::Missing { column: "p".into() });
    assert_eq!(
        rows,
        [
            time(TimeError::Missing),
            time(TimeError::Unreadable),
            missing.clone(),
            missing,
            Err(RowError::NotANumber { column: "p".into() }),
            Err(RowError::Unreadable),
        ]
    );
}

#[test]
fn late_publication_comes_from_a_column_or_a_fixed_delay() {
    let mut definition = definition(DataKind::Values);
    definition.fields = vec![field("level"), field("change")];
    definition.availability = Availability::Published;
    let mut mapping = Mapping::new(
        "t",
        ValueColumns::Values {
            fields: vec![(field("level"), "a".into()), (field("change"), "b".into())],
        },
    );
    mapping.time_format = TimeFormat::UnixMillis;
    assert_eq!(
        Converter::new(&definition, &mapping).unwrap_err(),
        MappingError::NoPublicationColumn
    );
    mapping.published = Some("p".into());
    let text = "{\"t\":10,\"p\":50,\"a\":1,\"b\":\".\"}\n";
    let row = convert(&definition, &mapping, text).remove(0).unwrap();
    assert_eq!(
        (row.event_ms, row.available_ms, row.ingested_ms),
        (10, 50, 9)
    );
    assert_eq!(row.values, Values::Fields(vec![(field("level"), 1.0)]));

    definition.availability = Availability::Lag { ms: 1_000 };
    let row = convert(&definition, &mapping, text).remove(0).unwrap();
    assert_eq!(row.available_ms, 1_010);
    definition.availability = Availability::Lag { ms: i64::MAX };
    assert!(matches!(
        convert(&definition, &mapping, text).remove(0),
        Err(RowError::Time {
            error: TimeError::OutOfRange,
            ..
        })
    ));
}

#[test]
fn a_mapping_has_to_fit_its_series() {
    let mapping = Mapping::new("t", ValueColumns::Ticks { price: "p".into() });
    assert_eq!(
        Converter::new(&definition(DataKind::Trades), &mapping).unwrap_err(),
        MappingError::Kind
    );
    let mut wrong = mapping.clone();
    wrong.scale = 0.0;
    assert_eq!(
        Converter::new(&definition(DataKind::Ticks), &wrong).unwrap_err(),
        MappingError::Scale
    );
}

#[test]
fn a_month_closes_where_the_calendar_says() {
    let mut definition = definition(DataKind::Candles);
    definition.resolution = Some(Timeframe::MONTH_1);
    let mut mapping = Mapping::new(
        "t",
        ValueColumns::Candles {
            open: "o".into(),
            high: "h".into(),
            low: "l".into(),
            close: "c".into(),
            volume: None,
        },
    );
    mapping.time_format = TimeFormat::UnixMillis;
    mapping.time_is_close = true;
    // 2025-03-01 00:00 UTC closes February, which opened on 2025-02-01.
    let rows = convert(
        &definition,
        &mapping,
        "{\"t\":1740787200000,\"o\":1,\"h\":1,\"l\":1,\"c\":1}\n",
    );
    assert_eq!(rows[0].as_ref().unwrap().event_ms, 1_738_368_000_000);
}
