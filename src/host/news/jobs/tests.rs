use super::*;

#[test]
fn a_request_losing_its_last_reader_does_not_start_or_continue_waiting() {
    let visible = Arc::new(());
    let first = guarded(&visible, |_| Ok(1));
    let last = guarded(&visible, move |wanted| {
        assert!(wanted());
        Ok(2)
    });
    assert_eq!(last(), Ok(2));
    drop(visible);
    assert_eq!(first(), Err(Failure::Unavailable));

    let waiting = Arc::new(());
    let observer = waiting.clone();
    let job = guarded(&observer, move |wanted| {
        assert!(wanted());
        drop(waiting);
        Ok(wanted())
    });
    drop(observer);
    assert_eq!(job(), Ok(false));
}
