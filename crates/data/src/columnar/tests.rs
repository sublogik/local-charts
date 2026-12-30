use super::*;
use crate::detect::detect_table;
use crate::ingest::Ingest;
use crate::mapping::ValueColumns;
use local_charts_data_core::{
    DataKind, MemoryStore, ObservationStore, Range, SymbolCode, SymbolDefinition, Values,
};
use parquet::basic::{BrotliLevel, Compression, GzipLevel, ZstdLevel};
use parquet::data_type::{
    ByteArray, ByteArrayType, DoubleType, Int32Type, Int64Type, Int96, Int96Type,
};
use parquet::file::properties::WriterProperties;
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use std::convert::Infallible;

const SCHEMA: &str = "message trades {
    required int64 at (TIMESTAMP(MICROS, true));
    optional double price;
    required binary side (UTF8);
    required int32 day (DATE);
    required int64 cents (DECIMAL(10, 2));
    repeated int32 tags;
}";

/// `rows` rows a second apart from 2024-03-05, the second without a price.
fn file(compression: Compression, rows: usize) -> Vec<u8> {
    let schema = Arc::new(parse_message_type(SCHEMA).unwrap());
    let properties = WriterProperties::builder()
        .set_compression(compression)
        .build();
    let mut bytes = Vec::new();
    let mut writer = SerializedFileWriter::new(&mut bytes, schema, Arc::new(properties)).unwrap();
    let mut group = writer.next_row_group().unwrap();
    let mut index = 0;
    while let Some(mut column) = group.next_column().unwrap() {
        let all = 0..rows as i64;
        match index {
            0 => {
                let times: Vec<i64> = all.map(|row| (1_709_596_800 + row) * 1_000_000).collect();
                column
                    .typed::<Int64Type>()
                    .write_batch(&times, None, None)
                    .unwrap();
            }
            1 => {
                let levels: Vec<i16> = all.clone().map(|row| i16::from(row != 1)).collect();
                let prices: Vec<f64> = all
                    .filter(|&row| row != 1)
                    .map(|row| row as f64 + 0.5)
                    .collect();
                column
                    .typed::<DoubleType>()
                    .write_batch(&prices, Some(&levels), None)
                    .unwrap();
            }
            2 => {
                let sides: Vec<ByteArray> = all.map(|_| ByteArray::from("buy")).collect();
                column
                    .typed::<ByteArrayType>()
                    .write_batch(&sides, None, None)
                    .unwrap();
            }
            3 => {
                let days: Vec<i32> = all.map(|_| 19_787).collect();
                column
                    .typed::<Int32Type>()
                    .write_batch(&days, None, None)
                    .unwrap();
            }
            4 => {
                let cents: Vec<i64> = all.map(|row| -125 - row).collect();
                column
                    .typed::<Int64Type>()
                    .write_batch(&cents, None, None)
                    .unwrap();
            }
            _ => {
                // An empty list in every row.
                let levels = vec![0_i16; rows];
                column
                    .typed::<Int32Type>()
                    .write_batch(&[], Some(&levels), Some(&levels))
                    .unwrap();
            }
        }
        column.close().unwrap();
        index += 1;
    }
    group.close().unwrap();
    writer.close().unwrap();
    bytes
}

fn rows(bytes: Vec<u8>) -> Vec<Map<String, Value>> {
    let table = Table::open(bytes).unwrap();
    let mut rows = Vec::new();
    table
        .read(|row| {
            rows.push(row.clone());
            true
        })
        .unwrap();
    rows
}

#[test]
fn every_codec_gives_the_same_rows_with_their_types() {
    for compression in [
        Compression::UNCOMPRESSED,
        Compression::SNAPPY,
        Compression::GZIP(GzipLevel::default()),
        Compression::LZ4,
        Compression::LZ4_RAW,
        Compression::BROTLI(BrotliLevel::default()),
        Compression::ZSTD(ZstdLevel::default()),
    ] {
        let rows = rows(file(compression, 3000));
        assert_eq!(rows.len(), 3000, "{compression:?}");
        assert_eq!(
            Value::Object(rows[0].clone()),
            serde_json::json!({
                "at": "2024-03-05T00:00:00Z",
                "price": 0.5,
                "side": "buy",
                "day": "2024-03-05",
                "cents": -1.25,
            }),
            "{compression:?}"
        );
        assert_eq!(rows[1]["price"], Value::Null);
        assert_eq!(rows[2999]["price"], serde_json::json!(2999.5));
    }
}

#[test]
fn a_file_is_proposed_and_read_into_a_series() {
    let table = Table::open(file(Compression::SNAPPY, 5)).unwrap();
    let found = detect_table(&table).unwrap();
    assert_eq!(found.columns, ["at", "price", "side", "day", "cents"]);
    let mut mapping = found.mapping.expect("a proposal");
    assert_eq!(mapping.time, "at");
    mapping.values = ValueColumns::Ticks {
        price: "price".to_owned(),
    };
    let code = SymbolCode::parse("TRADES").unwrap();
    let series = [SymbolDefinition::new(code.clone(), "s", DataKind::Ticks)];
    let mut ingest = Ingest::new(&found.format, &mapping, &Default::default(), &series).unwrap();
    let store = MemoryStore::new();
    ingest
        .table(&table, 0, || true, &mut |code, batch| {
            store.write(code, batch).map(|_| ())
        })
        .unwrap()
        .unwrap();
    let report = ingest.report();
    assert_eq!((report.rows, report.accepted, report.rejected), (5, 4, 1));
    let held = store.read(&code, Range::default()).unwrap();
    assert_eq!(held[0].event_ms, 1_709_596_800_000);
    assert!(matches!(held[0].values, Values::Tick { price } if price == 0.5));
    // It is not a stream of bytes.
    let nothing: Result<Result<(), Infallible>, _> = ingest.push(b"PAR1", 0, &mut |_, _| Ok(()));
    assert!(nothing.is_err());
}

#[test]
fn lane_d2_parquet_ingests_the_same_literal_price_as_its_preview() {
    let mut table = Table::open(file(Compression::SNAPPY, 1)).unwrap();
    // The decoded schema has two distinct flat columns, "price" (0.5) and "/price" (-1.25).
    table.columns[4] = "/price".to_owned();
    let found = detect_table(&table).unwrap();
    let shown = found.rows[0][4].parse::<f64>().unwrap();
    assert_eq!(shown, -1.25);
    let mut mapping = found.mapping.unwrap();
    mapping.values = ValueColumns::Ticks {
        price: found.columns[4].clone(),
    };
    let code = SymbolCode::parse("TRADES").unwrap();
    let series = [SymbolDefinition::new(code.clone(), "s", DataKind::Ticks)];
    let mut ingest = Ingest::new(&found.format, &mapping, &Default::default(), &series).unwrap();
    let store = MemoryStore::new();
    ingest
        .table(&table, 0, || true, &mut |code, batch| {
            store.write(code, batch).map(|_| ())
        })
        .unwrap()
        .unwrap();
    let held = store.read(&code, Range::default()).unwrap();
    let Values::Tick { price } = held[0].values else {
        panic!("expected a tick")
    };
    assert_eq!(price, shown);
}

#[test]
fn a_damaged_file_is_an_error_and_not_a_crash() {
    let whole = file(Compression::SNAPPY, 50);
    assert!(Table::open(b"PAR1 not really PAR1".to_vec()).is_err());
    assert!(Table::open(whole[..whole.len() / 2].to_vec()).is_err());
    // Every byte in turn turned over: refused or read, never a panic.
    for at in 0..whole.len() {
        let mut bent = whole.clone();
        bent[at] ^= 0xff;
        if let Ok(table) = Table::open(bent) {
            let _ = table.read(|_| true);
        }
    }
}

#[test]
fn an_old_writers_time_far_from_1970_keeps_its_date() {
    let schema = parse_message_type("message times { required int96 at; }").unwrap();
    let mut bytes = Vec::new();
    let properties = Arc::new(WriterProperties::builder().build());
    let mut writer = SerializedFileWriter::new(&mut bytes, Arc::new(schema), properties).unwrap();
    let mut group = writer.next_row_group().unwrap();
    // Noon of 1600-01-01, of 1970-01-01 and of 2400-01-01, by their Julian days.
    let times: Vec<Int96> = [2_305_448_u32, 2_440_588, 2_597_642]
        .map(|day| {
            let noon = 43_200_000_000_000_u64;
            let mut time = Int96::new();
            time.set_data(noon as u32, (noon >> 32) as u32, day);
            time
        })
        .into();
    let mut column = group.next_column().unwrap().unwrap();
    column
        .typed::<Int96Type>()
        .write_batch(&times, None, None)
        .unwrap();
    column.close().unwrap();
    group.close().unwrap();
    writer.close().unwrap();
    let read: Vec<_> = rows(bytes).iter().map(|row| row["at"].clone()).collect();
    assert_eq!(
        read,
        [
            "1600-01-01T12:00:00Z",
            "1970-01-01T12:00:00Z",
            "2400-01-01T12:00:00Z"
        ]
    );
}

#[test]
fn half_precision_numbers() {
    assert_eq!(half(0x3c00), 1.0);
    assert_eq!(half(0xc000), -2.0);
    assert_eq!(half(0x0001), 2f64.powi(-24));
    assert!(half(0x7e00).is_nan());
}

#[test]
fn oversized_reads_and_decoded_batches_are_refused() {
    struct Huge;
    impl Ranges for Huge {
        fn size(&self) -> u64 {
            u64::MAX
        }
        fn read(&self, _: u64, _: usize) -> Result<Vec<u8>, String> {
            Err("must not ask the source for more than the read cap".to_owned())
        }
    }
    let error = Chunks(Arc::new(Huge))
        .get_bytes(0, MAX_READ_BYTES + 1)
        .unwrap_err();
    assert!(
        !error.to_string().contains("must not ask"),
        "expected read cap refusal before calling source, got: {error}"
    );

    struct Bounded;
    impl Ranges for Bounded {
        fn size(&self) -> u64 {
            128 << 20
        }
        fn read(&self, _: u64, _: usize) -> Result<Vec<u8>, String> {
            Err("reached source".to_owned())
        }
    }
    let error = Chunks(Arc::new(Bounded))
        .get_bytes(0, 80 << 20)
        .unwrap_err();
    assert!(
        error.to_string().contains("reached source"),
        "expected an 80 MiB read inside an allowed row group to reach source, got: {error}"
    );
    let eof = Chunks(Arc::new(Bounded))
        .get_bytes(100 << 20, 80 << 20)
        .unwrap_err();
    assert!(
        matches!(eof, ParquetError::EOF(_)),
        "expected EOF past file length without calling source, got: {eof}"
    );

    // Two 36 KB string columns x 1024 rows compress to a few KB with Zstd, but decode to ~72 MiB.
    let schema = Arc::new(
        parse_message_type("message wide { required binary a (UTF8); required binary b (UTF8); }")
            .unwrap(),
    );
    let properties = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::default()))
        .build();
    let mut bytes = Vec::new();
    let mut writer = SerializedFileWriter::new(&mut bytes, schema, Arc::new(properties)).unwrap();
    let mut group = writer.next_row_group().unwrap();
    let cell = ByteArray::from(vec![b'a'; 36 * 1024]);
    let cells = vec![cell; ROWS];
    for _ in 0..2 {
        let mut column = group.next_column().unwrap().unwrap();
        column
            .typed::<ByteArrayType>()
            .write_batch(&cells, None, None)
            .unwrap();
        column.close().unwrap();
    }
    group.close().unwrap();
    writer.close().unwrap();
    let table = Table::open(bytes).unwrap();
    let result = table.read(|_| true);
    assert!(
        result.is_err(),
        "expected batch byte cap to refuse ~72 MiB decoded batch"
    );

    // A single column whose 1024 strings exceed 64 MiB must fail inside `column()`.
    let single_schema =
        Arc::new(parse_message_type("message single { required binary a (UTF8); }").unwrap());
    let mut single_bytes = Vec::new();
    let mut writer = SerializedFileWriter::new(
        &mut single_bytes,
        single_schema,
        Arc::new(
            WriterProperties::builder()
                .set_compression(Compression::ZSTD(ZstdLevel::default()))
                .build(),
        ),
    )
    .unwrap();
    let mut group = writer.next_row_group().unwrap();
    let big_cells = vec![ByteArray::from(vec![b'b'; 72 * 1024]); ROWS];
    let mut col = group.next_column().unwrap().unwrap();
    col.typed::<ByteArrayType>()
        .write_batch(&big_cells, None, None)
        .unwrap();
    col.close().unwrap();
    group.close().unwrap();
    writer.close().unwrap();
    let single_table = Table::open(single_bytes).unwrap();
    assert!(
        single_table.read(|_| true).is_err(),
        "expected single oversized ByteArray column to be refused during decoding"
    );

    assert!(check_group_sizes(-1, 1, &[]).is_err());
    assert!(check_group_sizes(1, -1, &[]).is_err());
    assert!(check_group_sizes(1, 1, &[(-1, 1)]).is_err());
    assert!(check_group_sizes(1, 1, &[(1, MAX_GROUP_BYTES + 1)]).is_err());
    assert!(check_group_sizes(1, 1, &[(0, MAX_GROUP_BYTES), (0, 1)]).is_err());
    assert!(check_group_sizes(100, 10, &[(50, 100)]).is_ok());
}

#[test]
fn out_of_range_parquet_dates_become_null() {
    assert_eq!(date(i32::MAX), Value::Null);
    assert_eq!(date(i32::MIN), Value::Null);
    assert_eq!(date(19_787), Value::String("2024-03-05".to_owned()));
}
