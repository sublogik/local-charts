use super::*;
use std::cell::RefCell;

struct Fake {
    answers: RefCell<VecDeque<Option<String>>>,
    asked: RefCell<Vec<(Duration, String)>>,
    start: Instant,
    waited: RefCell<Duration>,
}

impl Fake {
    fn new(answers: &[Option<&str>]) -> Self {
        Self {
            answers: RefCell::new(answers.iter().map(|a| a.map(str::to_owned)).collect()),
            asked: RefCell::default(),
            start: Instant::now(),
            waited: RefCell::default(),
        }
    }
}

impl Wire for Fake {
    fn get(&self, url: &str) -> Option<String> {
        self.asked
            .borrow_mut()
            .push((*self.waited.borrow(), url.to_owned()));
        self.answers.borrow_mut().pop_front().flatten()
    }

    fn wait(&self, time: Duration) {
        *self.waited.borrow_mut() += time;
    }

    fn now(&self) -> Instant {
        self.start + *self.waited.borrow()
    }
}

const MADE: &str = "<FlexStatementResponse><Status>Success</Status><ReferenceCode>42</ReferenceCode>\
    <Url>https://example.invalid/elsewhere</Url></FlexStatementResponse>";
const REPORT: &str = "<FlexQueryResponse><FlexStatements/></FlexQueryResponse>";

fn refused(code: u16) -> String {
    format!(
        "<FlexStatementResponse><Status>Fail</Status><ErrorCode>{code}</ErrorCode>\
         </FlexStatementResponse>"
    )
}

fn run(fake: &Fake) -> Result<String, FlexError> {
    fetch_with(
        fake,
        &Mutex::default(),
        "to+ken",
        "77",
        "20260101",
        "20261231",
    )
}

#[test]
fn a_report_is_asked_for_and_then_fetched_from_the_same_host_only() {
    let busy = refused(1019);
    let fake = Fake::new(&[Some(MADE), Some(&busy), Some(REPORT)]);
    assert_eq!(run(&fake).as_deref(), Ok(REPORT));
    let asked = fake.asked.borrow();
    let urls: Vec<&str> = asked.iter().map(|(_, url)| url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://ndcdyn.interactivebrokers.com/AccountManagement/FlexWebService/SendRequest?t=to%2Bken&q=77&fd=20260101&td=20261231&v=3",
            "https://ndcdyn.interactivebrokers.com/AccountManagement/FlexWebService/GetStatement?t=to%2Bken&q=42&v=3",
            "https://ndcdyn.interactivebrokers.com/AccountManagement/FlexWebService/GetStatement?t=to%2Bken&q=42&v=3",
        ]
    );
    assert!(asked[1].0 - asked[0].0 >= Duration::from_secs(1));
}

#[test]
fn never_more_than_ten_requests_a_minute() {
    let answers: Vec<Option<&str>> = vec![Some(REPORT); 25];
    let fake = Fake::new(&answers);
    let sent = Mutex::default();
    for _ in 0..25 {
        send(&fake, &sent, "x").unwrap();
    }
    let at: Vec<Duration> = fake.asked.borrow().iter().map(|(at, _)| *at).collect();
    assert!(at.windows(2).all(|two| two[1] - two[0] >= APART));
    assert!(at.windows(11).all(|many| many[10] - many[0] >= MINUTE));
}

#[test]
fn a_refusal_that_waiting_does_not_mend_ends_at_once() {
    let fake = Fake::new(&[Some(&refused(1012))]);
    assert_eq!(run(&fake), Err(FlexError::Refused(Refusal::TokenExpired)));
    assert_eq!(run(&Fake::new(&[None])), Err(FlexError::Network));
    let busy = refused(1019);
    let endless = Fake::new(&vec![Some(busy.as_str()); 200]);
    assert_eq!(run(&endless), Err(FlexError::Refused(Refusal::NotYet)));
    assert!(*endless.waited.borrow() <= GIVE_UP + MINUTE);
}

#[test]
fn the_token_is_in_no_error() {
    for error in [
        FlexError::NoToken,
        FlexError::Network,
        FlexError::Refused(Refusal::TokenInvalid),
    ] {
        assert!(!format!("{error:?}").contains("to+ken"));
    }
}
