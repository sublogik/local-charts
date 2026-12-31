use super::*;
use crate::model::panel::benchmarks::{DataPoint, series_by_id};
use local_charts_market_core::calendar::days_from_civil;

#[test]
fn parsers_handle_yahoo_bls_boc_usda_fao_treasury_defillama_fng_and_tier_b_json() {
    let now_ms = days_from_civil(2026, 12, 31) * 86_400_000;

    // 1. Yahoo v8 chart JSON
    let yahoo = r#"{"chart":{"result":[{"timestamp":[1704067200,1704153600,1704240000],"indicators":{"quote":[{"close":[71.25,null,73.50]}]}}]}}"#;
    let y = parsers::parse_yahoo_chart(yahoo, now_ms).unwrap();
    assert_eq!(y.points.len(), 2);
    assert_eq!(y.points[0].value, 71.25);
    assert_eq!(y.points[1].value, 73.50);

    // 2. BLS Public Data API v1 JSON
    let bls = r#"{"status":"REQUEST_SUCCEEDED","Results":{"series":[{"seriesID":"PCU334413334413","data":[{"year":"2026","period":"M11","value":"58.4"},{"year":"2026","period":"M10","value":"57.9"},{"year":"2026","period":"M13","value":"58.1"}]}]}}"#;
    let b = parsers::parse_bls_v1(bls, "PCU334413334413", now_ms).unwrap();
    assert_eq!(b.points.len(), 2); // M13 annual average skipped
    assert_eq!(b.points[1].value, 58.4);

    // 3. Bank of Canada Valet JSON
    let boc = r#"{"observations":[{"d":"2026-12-16","W.ENER":{"v":"612.4"}},{"d":"2026-12-23","W.ENER":{"v":"624.8"}}]}"#;
    let v = parsers::parse_boc_valet(boc, "W.ENER", now_ms).unwrap();
    assert_eq!(v.points.len(), 2);
    assert_eq!(v.latest().unwrap().value, 624.8);

    // 4. USDA AMS LMR Datamart JSON
    let usda = r#"{"results":[{"report_date":"12/29/2026","grade":"Choice","current_cutout_value":"318.45"},{"report_date":"12/29/2026","grade":"Select","current_cutout_value":"290.10"},{"report_date":"12/30/2026","grade":"Choice","current_cutout_value":"321.10"}]}"#;
    let u = parsers::parse_usda_lmr(usda, "current_cutout_value", now_ms).unwrap();
    assert_eq!(u.points.len(), 2);
    assert_eq!(u.latest().unwrap().value, 321.10);

    // 5. FAO Food Price Index CSV
    let fao = "FAO Food Price Index\n\nDate,Food Price Index,Meat,Dairy,Cereals,Oils,Sugar\n2026-10,126.4,119.1,139.1,114.4,152.7,129.6\n2026-11,127.5,118.1,139.9,111.4,164.1,126.4\n";
    let f = parsers::parse_fao_csv(fao, "Food Price Index", now_ms).unwrap();
    assert_eq!(f.points.len(), 2);
    assert_eq!(f.latest().unwrap().value, 127.5);

    // 6. U.S. Treasury XML (nominal + 2s10s spread)
    let xml = r#"<feed><entry><content><m:properties><d:NEW_DATE>2026-12-30T00:00:00</d:NEW_DATE><d:BC_2YEAR>4.10</d:BC_2YEAR><d:BC_10YEAR>4.45</d:BC_10YEAR></m:properties></content></entry></feed>"#;
    let t10 = parsers::parse_treasury_xml(xml, "BC_10YEAR", now_ms).unwrap();
    assert!((t10.latest().unwrap().value - 4.45).abs() < 1e-9);
    let spread = parsers::parse_treasury_xml(xml, "SPREAD_2S10S", now_ms).unwrap();
    assert!((spread.latest().unwrap().value - 35.0).abs() < 1e-6);

    // 7. DeFiLlama stablecoins & TVL
    let stables = r#"[{"date":"1735516800","totalCirculatingUSD":{"peggedUSD":205000000000.0}}]"#;
    let st = parsers::parse_defillama_stablecoins(stables, now_ms).unwrap();
    assert_eq!(st.latest().unwrap().value, 205_000_000_000.0);

    let tvl = r#"[{"date":1735516800,"tvl":125000000000.0}]"#;
    let tv = parsers::parse_defillama_tvl(tvl, now_ms).unwrap();
    assert_eq!(tv.latest().unwrap().value, 125_000_000_000.0);

    // 8. Alternative.me Fear & Greed
    let fng = r#"{"data":[{"value":"68","timestamp":"1735516800"},{"value":"62","timestamp":"1735430400"}]}"#;
    let fg = parsers::parse_alternative_fng(fng, now_ms).unwrap();
    assert_eq!(fg.points.len(), 2);
    assert_eq!(fg.latest().unwrap().value, 68.0);

    // 9. United Compute GPU Spot
    let uc = r#"{"history":[{"date":"2026-12-29","H100":2.18},{"date":"2026-12-30","H100":2.24}]}"#;
    let gpu = parsers::parse_united_compute(uc, "H100", now_ms).unwrap();
    assert_eq!(gpu.latest().unwrap().value, 2.24);

    // 10. Optional Tier B: MemoryIndex.io JSON (history & snapshot)
    let mi = r#"{"history":[{"date":"2026-11-30","price":5.10},{"date":"2026-12-30","price":5.65}]}"#;
    let mem = parsers::parse_memory_index(mi, "ddr5-16g", now_ms).unwrap();
    assert_eq!(mem.latest().unwrap().value, 5.65);

    // 11. Optional Tier B: Official FRED JSON API (drops "." missing entries)
    let fred = r#"{"observations":[{"date":"2026-12-29","value":"."},{"date":"2026-12-30","value":"3.14"}]}"#;
    let fr = parsers::parse_fred_json(fred, now_ms).unwrap();
    assert_eq!(fr.points.len(), 1);
    assert_eq!(fr.latest().unwrap().value, 3.14);

    // 12. Optional Tier B: EIA API v2 JSON
    let eia = r#"{"response":{"data":[{"period":"2026-12-19","value":"421.5"},{"period":"2026-12-26","value":"418.2"}]}}"#;
    let ei = parsers::parse_eia_v2(eia, now_ms).unwrap();
    assert_eq!(ei.points.len(), 2);
    assert_eq!(ei.latest().unwrap().value, 418.2);
}

#[test]
fn disk_cache_roundtrip_and_cadence_ttl_expiration() {
    let dir = std::env::temp_dir().join(format!(
        "lc-bench-cache-test-{}",
        std::process::id()
    ));
    let path = dir.join("benchmarks.json");
    let now = 1_800_000_000_000_i64;
    let hist = SeriesHistory::from_unsorted(
        [
            DataPoint { day: 20_000, value: 70.0 },
            DataPoint { day: 20_001, value: 72.0 },
        ],
        now,
    );
    let mut cache = DiskCache::default();
    cache.series.insert("comm_wti".into(), hist.clone());
    cache.save_to(&path).unwrap();

    let loaded = DiskCache::load_from(&path);
    assert_eq!(loaded.series.get("comm_wti"), Some(&hist));
    assert!(DiskCache::is_fresh(&hist, Cadence::Daily, now + 10 * 60 * 1_000));
    assert!(!DiskCache::is_fresh(&hist, Cadence::Daily, now + 31 * 60 * 1_000));
    assert!(DiskCache::is_fresh(&hist, Cadence::Monthly, now + 12 * 60 * 60 * 1_000));
    assert!(!DiskCache::is_fresh(&hist, Cadence::Monthly, now + 25 * 60 * 60 * 1_000));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tier_b_series_fail_closed_without_local_key() {
    // Ensure key is absent for this test (memory backend under test mode).
    let _ = save_optional_key(OptionalProvider::MemoryIndex, "");
    let _ = save_optional_key(OptionalProvider::Fred, "");
    let _ = save_optional_key(OptionalProvider::Eia, "");

    let ddr5 = series_by_id("mem_ddr5_16g").unwrap();
    assert_eq!(
        fetch_series(ddr5, 1_000),
        Err(FetchError::KeyRequired(OptionalProvider::MemoryIndex))
    );

    let hy = series_by_id("fred_hy_oas").unwrap();
    assert_eq!(
        fetch_series(hy, 1_000),
        Err(FetchError::KeyRequired(OptionalProvider::Fred))
    );

    let eia = series_by_id("eia_crude_stocks").unwrap();
    assert_eq!(
        fetch_series(eia, 1_000),
        Err(FetchError::KeyRequired(OptionalProvider::Eia))
    );
}

#[test]
fn error_redaction_strips_raw_encoded_and_query_param_api_keys() {
    let secret = "sk-live+fred/secret=9988";
    let net_err = FetchError::Network(format!(
        "GET https://api.stlouisfed.org/fred/series/observations?series_id=CSUSHPINSA&api_key=sk-live%2Bfred%2Fsecret%3D9988&file_type=json failed (key {secret})"
    ));
    let redacted = fetch::redact_error(net_err, secret);
    let text = redacted.to_string();
    assert!(!text.contains(secret), "raw secret leaked: {text}");
    assert!(!text.contains("sk-live"), "encoded secret leaked: {text}");
    assert!(text.contains("api_key=<redacted>"), "missing redaction marker: {text}");

    let parse_err = FetchError::Parse(
        "unexpected response for https://api.eia.gov/v2/petroleum/data/?api_key=MY_EIA_TOKEN_42&frequency=weekly".into(),
    );
    let redacted_parse = fetch::redact_error(parse_err, "MY_EIA_TOKEN_42");
    let FetchError::Parse(inner) = &redacted_parse else {
        panic!("expected Parse variant");
    };
    assert!(!inner.contains("MY_EIA_TOKEN_42"));
    assert!(inner.contains("api_key=<redacted>"));
    assert!(!redacted_parse.to_string().contains("MY_EIA_TOKEN_42"));
}

#[test]
fn save_merging_preserves_other_writer_entries_and_honors_deletions() {
    let dir = std::env::temp_dir().join(format!(
        "lc-bench-cache-merge-{}",
        std::process::id()
    ));
    let path = dir.join("benchmarks.json");
    let h1 = SeriesHistory::from_unsorted([DataPoint { day: 20_000, value: 70.0 }], 1_000);
    let h2 = SeriesHistory::from_unsorted([DataPoint { day: 20_000, value: 2_500.0 }], 1_500);
    let h_secret = SeriesHistory::from_unsorted([DataPoint { day: 20_000, value: 5.5 }], 1_200);

    // Writer A saves WTI + Tier B MemoryIndex series.
    let mut cache_a = DiskCache::default();
    cache_a.series.insert("comm_wti".into(), h1.clone());
    cache_a.series.insert("mem_ddr5_16g".into(), h_secret);
    cache_a.save_to(&path).unwrap();

    // Writer B only holds Gold and deletes removed Tier B key `mem_ddr5_16g`.
    let mut cache_b = DiskCache::default();
    cache_b.series.insert("comm_gold".into(), h2.clone());
    let mut deleted = BTreeSet::new();
    deleted.insert("mem_ddr5_16g".to_owned());
    cache_b.save_merging(&path, &deleted).unwrap();

    let loaded = DiskCache::load_from(&path);
    assert_eq!(loaded.series.get("comm_wti"), Some(&h1));
    assert_eq!(loaded.series.get("comm_gold"), Some(&h2));
    assert!(!loaded.series.contains_key("mem_ddr5_16g"));
    let _ = std::fs::remove_dir_all(&dir);
}
