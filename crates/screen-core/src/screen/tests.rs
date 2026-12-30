use super::*;

#[test]
fn only_changed_filter_scans_its_column_and_errors_preserve_the_result() {
    let table = crate::tests::snapshot();
    let mut screen = Screen::new(&table);
    let price = Factor::Last;
    let pe = Factor::PriceToEarnings;
    screen.set_range(price, Some(1.25..=1.25)).unwrap();
    for n in 1..=10 {
        screen.set_range(pe, Some(n as f32..=15.)).unwrap();
        assert_eq!(screen.matches().count(), usize::from(n <= 3));
    }
    assert_eq!(screen.filters[&price].scans, 1);
    assert_eq!(screen.filters[&pe].scans, 10);
    assert_eq!(
        screen.set_range(price, Some(f32::NAN..=1.)),
        Err(Error::InvalidRange)
    );
    assert_eq!(
        screen.set_range(Factor::Low, None),
        Err(Error::Absent(Factor::Low))
    );
    assert_eq!(screen.matches().count(), 0);
    screen.set_range(pe, None).unwrap();
    assert_eq!(screen.matches().rows().collect::<Vec<_>>(), [0]);
    assert_eq!(screen.select(2, true), Err(Error::InvalidRow));
}
