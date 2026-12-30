use super::*;
use Factor::*;

pub(crate) fn snapshot() -> Table<'static> {
    let mut t = Table::new(vec![
        Listing {
            id: 7,
            sector: 1,
            industry: 250,
            exchange: 265,
            country: 500,
        },
        Listing {
            id: 3,
            ..Listing::default()
        },
    ])
    .unwrap();
    t.add(Last, -3, vec![1.25, f32::NAN]).unwrap();
    t.add(PriceToEarnings, 10, vec![3., 12.]).unwrap();
    t
}

#[test]
fn snapshot_round_trip_at_every_alignment() {
    let table = snapshot();
    let bytes = table.encode();
    for offset in 0..4 {
        let mut padded = vec![0; offset];
        padded.extend(&bytes);
        let image = &padded[offset..];
        let read = Table::decode(image).unwrap();
        assert_eq!(read.listings(), table.listings());
        assert_eq!(read.factors().collect::<Vec<_>>(), [Last, PriceToEarnings]);
        assert_eq!(read.column(PriceToEarnings).unwrap().day, 10);
        let col = read.column(Last).unwrap();
        assert_eq!(col.day, -3);
        assert_eq!(col.values[0], 1.25);
        assert!(col.values[1].is_nan());
        if cfg!(target_endian = "little") && image.as_ptr().cast::<f32>().is_aligned() {
            assert_eq!(col.values.as_ptr().cast::<u8>(), image[48..].as_ptr());
        }
        assert_eq!(read.encode(), bytes);
    }
    for &factor in Factor::ALL {
        assert_eq!(Factor::from_id(factor.id()), Some(factor));
    }
}

#[test]
fn damaged_images_never_give_partial_results() {
    let mut bytes = snapshot().encode();
    for i in 0..bytes.len() {
        assert!(Table::decode(&bytes[..i]).is_err());
        bytes[i] ^= 1;
        assert!(Table::decode(&bytes).is_err(), "changed byte {i}");
        bytes[i] ^= 1;
    }
    bytes.push(0);
    assert_eq!(Table::decode(&bytes).unwrap_err(), Error::Shape);
}

#[test]
fn reject_bad_metadata_even_with_a_valid_checksum() {
    let mut bytes = snapshot().encode();
    for (at, word, error) in [
        (0, 0, Error::Magic),
        (4, 2, Error::Version(2)),
        (8, u32::MAX, Error::Shape),
        (12, u32::MAX, Error::Shape),
        (28, 7, Error::DuplicateListing(7)),
        (40, 999, Error::UnknownFactor(999)),
        (56, Last.id(), Error::DuplicateFactor(Last)),
        (64, 0, Error::InvalidValue(PriceToEarnings)),
        (48, (-1f32).to_bits(), Error::InvalidValue(Last)),
    ] {
        bytes[at..at + 4].copy_from_slice(&word.to_le_bytes());
        let end = bytes.len() - 4;
        let crc = super::file::checksum(&bytes[..end]);
        bytes[end..].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(Table::decode(&bytes).unwrap_err(), error);
        bytes = snapshot().encode();
    }
    assert_eq!(super::file::checksum(b"123456789"), 0xcbf43926);
}

#[test]
fn bad_columns_do_not_replace_good_data_or_create_cheap_multiples() {
    let mut t = snapshot();
    assert_eq!(
        t.add(Last, 1, vec![0., 0.]),
        Err(Error::DuplicateFactor(Last))
    );
    assert_eq!(t.column(Last).unwrap().values[0], 1.25);
    assert_eq!(t.add(Low, 1, vec![0.]), Err(Error::Shape));
    assert!(t.column(Low).is_none());
    for factor in [PriceToSales, PriceToCashFlow, PriceToBook] {
        t.add(factor, 1, vec![0., -1.]).unwrap();
        assert!(t.column(factor).unwrap().values.iter().all(|v| v.is_nan()));
    }
    t.add(Volume, 1, vec![0., f32::INFINITY]).unwrap();
    assert_eq!(t.column(Volume).unwrap().values[0], 0.);
    assert!(t.column(Volume).unwrap().values[1].is_nan());
}

/// IBKR sends -1 for a price or volatility it has not worked out, and a zero price
/// means no price. Neither may be stored, from a feed or from a file.
#[test]
fn placeholders_are_missing_and_real_edge_readings_stay() {
    for &factor in Factor::ALL {
        let (rejected, kept): (&[f32], &[f32]) = match factor.domain() {
            Domain::Positive => (&[-1., 0., -0.], &[0.01]),
            Domain::NonNegative => (&[-1., -0.01], &[0., 7.]),
            Domain::Oscillator => (&[-1., 100.5, 500.], &[0., 100.]),
            Domain::PriceMove => (&[-100.5], &[-100., -1., 0., 900.]),
            Domain::Signed => (&[], &[-1., 0., 1.]),
        };
        for &x in rejected.iter().chain(&[f32::INFINITY, f32::NEG_INFINITY]) {
            let mut t = Table::new(vec![Listing::default()]).unwrap();
            t.add(factor, 1, vec![x]).unwrap();
            assert!(
                t.column(factor).unwrap().values[0].is_nan(),
                "{factor:?} {x}"
            );
            t.columns.get_mut(&factor).unwrap().values = Cow::Owned(vec![x]);
            let bytes = t.encode();
            assert_eq!(
                Table::decode(&bytes).unwrap_err(),
                Error::InvalidValue(factor),
                "{x}"
            );
        }
        for &x in kept {
            let mut t = Table::new(vec![Listing::default()]).unwrap();
            t.add(factor, 1, vec![x]).unwrap();
            assert_eq!(t.column(factor).unwrap().values[0], x, "{factor:?}");
            assert!(Table::decode(&t.encode()).is_ok());
        }
    }
    for factor in [Last, Ask, Bid, MarketCap, ImpliedVolatility, Sma50] {
        assert_eq!(factor.domain(), Domain::Positive, "{factor:?}");
    }
    for factor in [
        Volume,
        BorrowFee,
        ShortableShares,
        DaysToEarnings,
        DividendYield,
    ] {
        assert_eq!(factor.domain(), Domain::NonNegative, "{factor:?}");
    }
    assert_eq!(Rsi.domain(), Domain::Oscillator);
}

#[test]
fn a_listing_without_an_ask_or_fee_is_never_ranked_first() {
    let listings = (0..3)
        .map(|id| Listing {
            id,
            ..Listing::default()
        })
        .collect();
    let mut t = Table::new(listings).unwrap();
    t.add(Ask, 1, vec![-1., 10., 20.]).unwrap();
    t.add(BorrowFee, 1, vec![-1., 0., 3.]).unwrap();
    let mut screen = Screen::new(&t);
    for factor in [Ask, BorrowFee] {
        screen.set_ranking(&[Weight::new(factor, 1.)]).unwrap();
        let ranked: Vec<_> = screen.rank().unwrap().iter().map(|r| r.row).collect();
        assert_eq!(ranked, [1, 2, 0], "{factor:?}");
        assert_eq!(screen.rank().unwrap()[2].missing, Some(factor));
        let mut bins = [0; 2];
        let stats = screen.distribution(factor, &mut bins).unwrap();
        assert_eq!(stats.missing, 1);
        assert!(stats.extent.unwrap().0 >= 0.);
    }
}
