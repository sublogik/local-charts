use super::*;
use local_charts_data_core::FieldName;

fn comma(header: bool) -> Format {
    Format::Csv {
        delimiter: ',',
        header,
    }
}

fn found(text: &str) -> Detection {
    detect(text.as_bytes(), true).unwrap()
}

fn mapping(text: &str) -> Mapping {
    found(text).mapping.unwrap()
}

#[test]
fn lane_d2_the_only_date_array_survives_a_wide_import() {
    let mut arrays = serde_json::Map::new();
    arrays.insert(
        "when".into(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    arrays.insert("Price".into(), serde_json::json!([1, 2]));
    let sample = found(&Value::Object(arrays.clone()).to_string());
    assert!(sample.mapping.is_some());
    for i in 0..300 {
        arrays.insert(format!("S{i}"), serde_json::json!([42, 43]));
    }
    let preview = found(&Value::Object(arrays).to_string());
    assert!(preview.columns.len() <= 256);
    assert!(
        preview.columns.iter().any(|c| c == "when"),
        "missing only date array"
    );
    assert!(preview.mapping.is_some());
}

#[test]
fn lane_d_nested_prices_stay_distinct_from_slash_prefixed_fields() {
    let rows = r#"[{"meta":{"price":100},"/meta/price":999}]"#;
    let preview = found(rows);
    let cell = |name: &str| {
        let column = preview.columns.iter().position(|s| s == name).unwrap();
        preview.rows[0][column].as_str()
    };
    // The saved nested path and the newly detected literal must each read their own value.
    let value: Value = serde_json::from_str(rows).unwrap();
    let record = Record::Json(&value[0]);
    let price = |name| match record.get(name) {
        Some(Cell::Number(number)) => number.as_i64(),
        _ => None,
    };
    assert_eq!(price("/meta/price"), Some(100));
    assert_eq!(cell("/meta/price"), "100");
    assert_eq!(price("/~1meta~1price"), Some(999));
    assert_eq!(cell("/~1meta~1price"), "999");
}

#[test]
fn lane_d_populated_parallel_arrays_survive_the_preview_limit() {
    let mut arrays = serde_json::Map::new();
    for i in 0..300 {
        arrays.insert(format!("k{i}"), serde_json::json!([]));
    }
    arrays.insert(
        "time".into(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    arrays.insert("price".into(), serde_json::json!([1, 2]));
    let preview = found(&Value::Object(arrays).to_string());
    let cells = |name: &str| {
        let index = preview
            .columns
            .iter()
            .position(|s| s == name)
            .unwrap_or_else(|| panic!("missing populated column {name}"));
        preview
            .rows
            .iter()
            .map(|r| r[index].as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(cells("time"), ["2024-03-01", "2024-03-02"]);
    assert_eq!(cells("price"), ["1", "2"]);
    assert!(preview.columns.len() <= 256);
}

#[test]
fn lane_d2_a_missing_nested_price_stays_missing_beside_a_literal_path() {
    let rows = r#"[{"meta":{"price":100},"/meta/price":999},{"meta":{},"/meta/price":999}]"#;
    let preview = found(rows);
    let column = preview
        .columns
        .iter()
        .position(|s| s == "/meta/price")
        .unwrap();
    assert_eq!(preview.rows[0][column], "100");
    assert_eq!(
        preview.rows[1][column], "",
        "a different field is not a price"
    );
}

#[test]
fn lane_d2_null_parallel_arrays_do_not_hide_the_only_price() {
    let mut arrays = serde_json::Map::new();
    for i in 0..300 {
        arrays.insert(format!("A{i}"), serde_json::json!([null, null]));
    }
    arrays.insert(
        "time".into(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    arrays.insert("price".into(), serde_json::json!([1, 2]));
    let preview = found(&Value::Object(arrays).to_string());
    assert!(preview.columns.iter().any(|column| column == "price"));
    assert!(preview.mapping.is_some());
}

#[test]
fn object_and_text_parallel_arrays_do_not_hide_the_only_price() {
    for sample in [
        serde_json::json!([{}, {}]),
        serde_json::json!(["tag", "tag"]),
    ] {
        let mut arrays = serde_json::Map::new();
        for i in 0..300 {
            arrays.insert(format!("A{i}"), sample.clone());
        }
        arrays.insert(
            "time".into(),
            serde_json::json!(["2024-03-01", "2024-03-02"]),
        );
        arrays.insert("price".into(), serde_json::json!([1, 2]));
        let preview = found(&Value::Object(arrays).to_string());
        assert!(
            preview.columns.iter().any(|column| column == "price"),
            "sample {sample} evicted price"
        );
        assert!(preview.mapping.is_some(), "sample {sample} dropped mapping");
    }
}

#[test]
fn lane_d4_wide_ticker_close_arrays_cannot_evict_the_only_time_column() {
    let mut arrays = serde_json::Map::new();
    for i in 0..260 {
        arrays.insert(format!("S{i:03}/close"), serde_json::json!([101, 102]));
    }
    arrays.insert(
        "time".into(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    let preview = found(&Value::Object(arrays).to_string());
    assert!(preview.columns.len() <= 256);
    assert!(
        preview.columns.iter().any(|key| key == "time"),
        "no time in the picker"
    );
    assert_eq!(preview.mapping.expect("date and prices").time, "time");
}

#[test]
fn daily_candles_with_their_length() {
    let detection = found(
        "Date,Open,High,Low,Close,Adj Close,Volume\n\
         2024-03-01,1,2,0.5,1.5,1.4,100\n\
         2024-03-04,1,2,0.5,1.5,1.4,100\n\
         2024-03-05,1,2,0.5,1.5,1.4,100\n\
         2024-03-06,1,2,0.5,1.5,1.4,100\n",
    );
    assert_eq!(detection.format, comma(true));
    assert_eq!(detection.resolution, Some(Timeframe::DAY_1));
    assert!(!detection.ambiguous_dates);
    let mapping = detection.mapping.unwrap();
    assert_eq!(mapping.time, "Date");
    assert_eq!(mapping.time_format, TimeFormat::Iso8601);
    assert_eq!(
        mapping.values,
        ValueColumns::Candles {
            open: "Open".into(),
            high: "High".into(),
            low: "Low".into(),
            close: "Close".into(),
            volume: Some("Volume".into()),
        }
    );
}

#[test]
fn trades_ticks_and_quotes_by_their_columns() {
    let trades = mapping("timestamp,trade_id,price,qty\n1709596800123,7,1.5,2\n");
    assert_eq!(trades.time_format, TimeFormat::UnixMillis);
    assert_eq!(trades.key.as_deref(), Some("trade_id"));
    assert_eq!(trades.values.kind(), DataKind::Trades);
    let ticks = mapping("ts,price\n1709596800,1.5\n");
    assert_eq!(ticks.time_format, TimeFormat::UnixSeconds);
    assert_eq!(ticks.values.kind(), DataKind::Ticks);
    let quotes = mapping("time\tbid\task\n2024-03-05T10:00:00Z\t1\t2\n");
    assert_eq!(quotes.values.kind(), DataKind::Quotes);
}

#[test]
fn semicolons_decimal_commas_and_day_first_dates() {
    let detection = found("Datum;Wert;Anderer Wert\n31.01.2024;1,5;x\n01.02.2024;2.000,25;y\n");
    assert_eq!(
        detection.format,
        Format::Csv {
            delimiter: ';',
            header: true
        }
    );
    let mapping = detection.mapping.unwrap();
    assert!(mapping.decimal_comma);
    assert_eq!(
        mapping.time_format,
        TimeFormat::Pattern {
            pattern: "%d.%m.%Y".into()
        }
    );
    assert_eq!(
        mapping.values,
        ValueColumns::Values {
            fields: vec![(FieldName::parse("WERT").unwrap(), "Wert".into())]
        }
    );
}

#[test]
fn dates_that_read_both_ways_are_said_to() {
    assert!(found("date,v\n01/02/2024,1\n03/04/2024,2\n").ambiguous_dates);
    let day_first = found("date,v\n01/02/2024,1\n13/02/2024,2\n");
    assert!(!day_first.ambiguous_dates);
    assert_eq!(
        day_first.mapping.unwrap().time_format,
        TimeFormat::Pattern {
            pattern: "%d/%m/%Y".into()
        }
    );
}

#[test]
fn a_table_without_a_header_is_numbered() {
    let detection = found("2024-03-05,1.5\n2024-03-06,1.6\n");
    assert_eq!(detection.format, comma(false));
    assert_eq!(detection.columns, ["1", "2"]);
    assert_eq!(detection.mapping.unwrap().time, "1");
}

#[test]
fn figures_with_a_publication_date_and_several_series() {
    let mapping = mapping("date,realtime_start,symbol,value\n2024-01-01,2024-02-13,CPI,3.1\n");
    assert_eq!(mapping.published.as_deref(), Some("realtime_start"));
    assert_eq!(mapping.symbol.as_deref(), Some("symbol"));
    assert_eq!(mapping.values.kind(), DataKind::Values);
}

#[test]
fn json_lines_documents_and_parallel_arrays() {
    let lines = found("{\"t\":1709596800,\"price\":1}\n{\"t\":1709596801,\"price\":2}\n");
    assert_eq!(lines.format, Format::Ndjson);
    let nested =
        found(r#"{"status":"ok","result":{"data":[{"date":"2024-03-05","quote":{"usd":1.5}}]}}"#);
    assert_eq!(
        nested.format,
        Format::Json {
            rows: "/result/data".into()
        }
    );
    assert_eq!(nested.columns, ["date", "/quote/usd"]);
    assert_eq!(
        nested.mapping.unwrap().values,
        ValueColumns::Values {
            fields: vec![(FieldName::parse("QUOTE_USD").unwrap(), "/quote/usd".into())]
        }
    );
    let udf = found(r#"{"s":"ok","t":[1709596800],"o":[1],"h":[2],"l":[0],"c":[1]}"#);
    assert_eq!(
        udf.format,
        Format::Json {
            rows: String::new()
        }
    );
    assert_eq!(udf.mapping.unwrap().values.kind(), DataKind::Candles);
}

#[test]
fn what_cannot_be_proposed_is_left_to_the_person() {
    assert_eq!(found("name,city\nann,oslo\n").mapping, None);
    assert_eq!(detect(b"  \n", true).unwrap_err(), DetectError::Empty);
    assert!(detect(b"{\"data\":", true).is_err());
    // A sample cut mid-line reads what is whole.
    let part = detect(b"time,price\n2024-03-05,1\n2024-03-06,2\n2024-0", false).unwrap();
    assert_eq!(part.rows.len(), 2);
}

#[test]
fn rows_that_are_lists_have_their_time_in_the_count_that_leads_them() {
    let klines = br#"[[1796703780000,"47117.9","47125.1"],[1796703840000,"47108.3","47118.7"]]"#;
    let mapping = detect(klines, true).unwrap().mapping.unwrap();
    assert_eq!(
        (mapping.time.as_str(), mapping.time_format),
        ("0", TimeFormat::UnixMillis)
    );
    // Newest first, in seconds.
    let candles = br#"[[1796731200,47648.6,47852.4],[1796727600,47529.3,47960.0]]"#;
    let mapping = detect(candles, true).unwrap().mapping.unwrap();
    assert_eq!(mapping.time_format, TimeFormat::UnixSeconds);
    // Counts in no order are not times.
    let volumes = br#"[[1796731200,1],[1796727600,2],[1796800000,3]]"#;
    assert!(detect(volumes, true).unwrap().mapping.is_none());
}

#[test]
fn every_list_of_rows_in_a_document_is_offered() {
    let found = found(
        r#"{"market_caps":[[1700000000000,5.0],[1700000060000,6.0]],
            "prices":[[1700000000000,1.0],[1700000060000,2.0]]}"#,
    );
    let rows = |rows: &str| Format::Json {
        rows: rows.to_owned(),
    };
    assert_eq!(found.format, rows("/prices"));
    assert_eq!(found.others.len(), 1);
    assert_eq!(found.others[0].format, rows("/market_caps"));

    let other = found.preferring(&rows("/market_caps"));
    assert_eq!(other.format, rows("/market_caps"));
    assert_eq!(other.rows[0][1], "5.0");
    assert_eq!(other.others[0].format, rows("/prices"));
    // Rows the document no longer has leave the reading as it was.
    assert_eq!(
        other.clone().preferring(&rows("/gone")).format,
        other.format
    );
}

#[test]
fn rows_wrapped_beside_what_describes_them_are_found() {
    let found = found(
        r#"[{"page":1,"lastupdated":"2026-11-11"},
            [{"date":"2025-01-01","value":3.1},{"date":"2024-01-01","value":2.9}]]"#,
    );
    assert_eq!(
        found.format,
        Format::Json {
            rows: "/1".to_owned()
        }
    );
    assert_eq!(found.columns, ["date", "value"]);
    assert!(found.others.is_empty());
}

#[test]
fn a_yes_or_no_is_shown_as_written() {
    let found = found(
        r#"[{"time":"2024-03-04","price":1,"maker":true},
        {"time":"2024-03-05","price":2,"maker":false}]"#,
    );
    let maker = found
        .columns
        .iter()
        .position(|name| name == "maker")
        .unwrap();
    assert_eq!(found.rows[0][maker], "true");
    assert_eq!(found.rows[1][maker], "false");
}

#[test]
fn trades_are_known_by_the_short_names_exchanges_use() {
    for (price, size) in [("px", "sz"), ("p", "v"), ("p", "q")] {
        let found = found(&format!(
            "[{{\"ts\":1796735289545,\"{price}\":\"47481.4\",\"{size}\":\"0.002\"}},\
             {{\"ts\":1796735290070,\"{price}\":\"47481.3\",\"{size}\":\"0.001\"}}]"
        ));
        let mapping = found.mapping.unwrap();
        assert_eq!(
            mapping.values,
            ValueColumns::Trades {
                price: price.to_owned(),
                size: Some(size.to_owned()),
            }
        );
    }
}

#[test]
fn parallel_json_columns_are_capped_like_object_rows() {
    let mut object = serde_json::Map::new();
    object.insert(
        "time".to_owned(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    object.insert("price".to_owned(), serde_json::json!([1.0, 2.0]));
    for index in 0..300 {
        object.insert(format!("k{index}"), serde_json::json!([]));
    }
    let bytes = serde_json::to_vec(&serde_json::Value::Object(object)).unwrap();
    let detection = detect(&bytes, true).unwrap();
    assert!(
        detection.columns.len() <= 256,
        "expected at most 256 columns, got {}",
        detection.columns.len()
    );
    assert!(
        detection
            .rows
            .iter()
            .all(|row| row.len() == detection.columns.len())
    );
}

#[test]
fn time_column_survives_more_than_256_populated_parallel_arrays() {
    let mut object = serde_json::Map::new();
    for index in 0..300 {
        object.insert(
            format!("S{index:03}"),
            serde_json::json!([index, index + 1]),
        );
    }
    object.insert(
        "time".to_owned(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    let preview = found(&Value::Object(object).to_string());
    assert_eq!(preview.columns.len(), 256);
    let index = preview
        .columns
        .iter()
        .position(|column| column == "time")
        .expect("missing time column");
    assert_eq!(preview.rows[0][index], "2024-03-01");
    assert_eq!(preview.rows[1][index], "2024-03-02");
}

#[test]
fn json_keys_with_pointer_characters_round_trip_without_collisions() {
    let bytes = br#"[{"meta":{"usd/eur":1.1,"a~b":2},"/price":100,"price":999}]"#;
    let detection = detect(bytes, true).unwrap();
    let cell = |name: &str| {
        let index = detection
            .columns
            .iter()
            .position(|column| column == name)
            .unwrap_or_else(|| panic!("missing column {name:?} in {:?}", detection.columns));
        detection.rows[0][index].as_str()
    };
    assert_eq!(cell("/meta/usd~1eur"), "1.1");
    assert_eq!(cell("/meta/a~0b"), "2");
    assert_eq!(cell("/~1price"), "100");
    assert_eq!(cell("price"), "999");

    let value: Value = serde_json::from_slice(&bytes[1..bytes.len() - 1]).unwrap();
    let record = Record::Json(&value);
    let num = |name: &str| match record.get(name) {
        Some(Cell::Number(number)) => number.as_f64(),
        _ => None,
    };
    assert_eq!(num("/price"), Some(999.0));
    assert_eq!(num("/~1price"), Some(100.0));
    assert_eq!(num("/meta/usd~1eur"), Some(1.1));
    let legacy: Value = serde_json::json!({"/only": 100});
    let legacy = Record::Json(&legacy);
    let get = |name| match legacy.get(name) {
        Some(Cell::Number(number)) => number.as_f64(),
        _ => None,
    };
    assert_eq!(get("/~1only"), Some(100.0));
    assert_eq!(get("/only"), None);
}

#[test]
fn wide_parallel_ranking_matches_escaped_column_names() {
    let mut arrays = serde_json::Map::new();
    arrays.insert(
        "time".into(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    arrays.insert("/~1price".into(), serde_json::json!([999, 998]));
    for i in 0..260 {
        arrays.insert(format!("z{i:03}"), serde_json::json!([i, i + 1]));
    }
    arrays.insert("/price".into(), serde_json::json!([100, 101]));
    let preview = found(&Value::Object(arrays).to_string());
    assert!(preview.columns.iter().any(|c| c == "/~1price"));
    let index = preview
        .columns
        .iter()
        .position(|c| c == "/~1price")
        .unwrap();
    assert_eq!(preview.rows[0][index], "100");
}

#[test]
fn wide_parallel_ranking_resists_adversarial_time_and_non_numeric_role_columns() {
    // (a) Non-time-valued TIME_NAMES ("Q1"/"Q2") must not exhaust time slots and evict /feed/time.
    let mut arrays = serde_json::Map::new();
    for i in 0..8 {
        arrays.insert(format!("A{i:03}/period"), serde_json::json!(["Q1", "Q2"]));
    }
    for i in 0..260 {
        arrays.insert(format!("S{i:03}/close"), serde_json::json!([101, 102]));
    }
    arrays.insert(
        "/feed/time".into(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    let preview = found(&Value::Object(arrays).to_string());
    assert!(preview.columns.iter().any(|c| c == "/~1feed~1time"));
    assert_eq!(preview.mapping.expect("mapping").time, "/~1feed~1time");

    // (b) 260 exact-name time columns must not crowd out close/price.
    let mut arrays = serde_json::Map::new();
    for i in 0..260 {
        arrays.insert(
            format!("time{}", "_".repeat(i)),
            serde_json::json!(["2024-03-01", "2024-03-02"]),
        );
    }
    arrays.insert("close".into(), serde_json::json!([101, 102]));
    let preview = found(&Value::Object(arrays).to_string());
    assert!(preview.columns.iter().any(|c| c == "close"));
    assert!(preview.mapping.is_some());

    // (c) Non-numeric "A000/close" must not steal the Tier-2 close slot from numeric "feed/close".
    let mut arrays = serde_json::Map::new();
    arrays.insert("A000/close".into(), serde_json::json!(["n/a", "n/a"]));
    for i in 0..260 {
        arrays.insert(format!("B{i:03}/val"), serde_json::json!([1, 2]));
    }
    arrays.insert(
        "time".into(),
        serde_json::json!(["2024-03-01", "2024-03-02"]),
    );
    arrays.insert("feed/close".into(), serde_json::json!([101, 102]));
    let preview = found(&Value::Object(arrays).to_string());
    assert!(preview.columns.iter().any(|c| c == "feed/close"));
    assert!(preview.mapping.is_some());
}
