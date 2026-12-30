use super::*;
use crate::trading::ibkr::event::Occasion;
use crate::trading::ibkr::flex::{Answer, Refusal, read_answer, read_report};
use crate::trading::ibkr::standing::{Standing, Standings};
use crate::trading::ibkr::trade::Source;

fn standings() -> Standings {
    let mut standings = Standings::default();
    standings.set(account(), Standing::Paper);
    standings
}

const REPORT: &str = r#"<?xml version="1.0"?>
<!-- written by hand for this test -->
<FlexQueryResponse queryName="Trades &amp; more" type="AF"><FlexStatements count="2">
<FlexStatement accountId="DU0000001" fromDate="20260101" toDate="20260131" period="">
<Trades>
<Trade accountId="DU0000001" currency="USD" assetCategory="STK" symbol="AAPL" conid="265598"
 listingExchange="NASDAQ" tradeID="11" dateTime="20260115;093005" quantity="-10.5" tradePrice="201.25"
 ibCommission="-1.02" ibCommissionCurrency="USD" fifoPnlRealized="55.1" buySell="SELL"
 ibOrderID="700" ibExecID="0000e0d5.6789.01.01" notes="C;P" orderType="LMT" exchange="ARCA"
 levelOfDetail="EXECUTION" />
<Trade accountId="DU0000001" currency="USD" assetCategory="OPT" symbol="AAPL  260116C00240000"
 underlyingSymbol="AAPL" conid="9" strike="240" expiry="20260116" putCall="C" multiplier="100"
 tradeID="12" dateTime="20260116;162000" quantity="1" tradePrice="0" ibCommission="0"
 fifoPnlRealized="-80" buySell="BUY" ibExecID="" notes="Ep" levelOfDetail="EXECUTION" />
<Trade accountId="DU0000001" currency="USD" assetCategory="STK" symbol="X>Y" conid="8"
 tradeID="13" dateTime="01/02/2026;100000" quantity="1" tradePrice="1" buySell="BUY"
 levelOfDetail="EXECUTION" />
<Order accountId="DU0000001" symbol="AAPL" levelOfDetail="ORDER" quantity="-10.5" />
</Trades></FlexStatement>
<FlexStatement accountId="U0000002" fromDate="20260101" toDate="20260131"><Trades>
<Trade accountId="U0000002" currency="USD" assetCategory="STK" symbol="MSFT" conid="7" tradeID="14"
 dateTime="20260115;093005" quantity="1" tradePrice="1" buySell="BUY" levelOfDetail="EXECUTION" />
</Trades></FlexStatement></FlexStatements></FlexQueryResponse>"#;

#[test]
fn a_report_gives_the_executions_of_known_accounts() {
    let report = read_report(REPORT, &standings()).unwrap();
    assert_eq!(report.trades.len(), 2);
    let sale = &report.trades[0];
    assert_eq!((sale.base.as_str(), sale.revision), ("0000e0d5.6789.01", 1));
    assert_eq!((sale.side, sale.quantity), (Side::Sell, 10.5));
    assert_eq!((sale.commission, sale.realized), (Some(1.02), Some(55.1)));
    assert_eq!(
        (sale.standing, sale.source),
        (Standing::Paper, Source::Flex)
    );
    // Half past nine in New York is half past two in the afternoon, UTC, in January.
    assert_eq!(sale.time_ms, 1_768_487_405_000);
    let expiry = &report.trades[1];
    assert_eq!(expiry.occasion, Occasion::Expired);
    assert_eq!(expiry.base, "flex:12");
    assert_eq!(expiry.contract.name(), "AAPL 16 Jan 26 240 C");
    // A date that can be read two ways is not read at all.
    assert_eq!(report.unreadable, 1);
    assert_eq!(report.unknown_accounts, [AccountId::new("U0000002")]);
    assert_eq!(report.covered.len(), 1);
    assert!(!report.no_executions);
}

#[test]
fn only_a_complete_flex_document_can_cover_a_statement() {
    let complete = "<FlexQueryResponse><FlexStatements/></FlexQueryResponse>";
    assert!(read_report(complete, &standings()).is_ok());
    for incomplete in [
        REPORT.split_once("</Trades>").unwrap().0.to_owned(),
        REPORT.replace("</Trades>", "</Trade>"),
        REPORT.replace("</FlexQueryResponse>", "<!-- </FlexQueryResponse> -->"),
        format!("{complete}<FlexQueryResponse"),
        format!("{complete}{complete}"),
    ] {
        assert_eq!(
            read_report(&incomplete, &standings()),
            Err(Refusal::Unreadable)
        );
    }
}

#[test]
fn a_cancelled_trade_takes_the_first_one_away() {
    let xml = REPORT
        .replace("buySell=\"SELL\"", "buySell=\"SELL (Ca.)\"")
        .replace(
            "quantity=\"-10.5\" tradePrice",
            "quantity=\"10.5\" tradePrice",
        );
    assert_eq!(
        read_report(&xml, &standings()).unwrap().trades[0].side,
        Side::Buy
    );
}

#[test]
fn a_report_of_orders_only_says_so() {
    let xml = REPORT.replace("\"EXECUTION\"", "\"CLOSED_LOT\"");
    let report = read_report(&xml, &standings()).unwrap();
    assert!(report.no_executions && report.trades.is_empty());
    assert_eq!(
        read_report("<html><body>Sign in</body></html>", &standings()),
        Err(Refusal::Unreadable)
    );
    assert_eq!(read_report("", &standings()), Err(Refusal::Unreadable));
}

#[test]
fn the_services_answers_are_told_apart() {
    let made = "<FlexStatementResponse timestamp='x'><Status>Success</Status>\
        <ReferenceCode>1234567890</ReferenceCode><Url>https://example.invalid/x</Url>\
        </FlexStatementResponse>";
    assert_eq!(read_answer(made), Answer::Reference("1234567890".into()));
    let refused = |code: u16| {
        read_answer(&format!(
            "<FlexStatementResponse><Status>Fail</Status><ErrorCode>{code}</ErrorCode>\
             <ErrorMessage>words</ErrorMessage></FlexStatementResponse>"
        ))
    };
    assert_eq!(refused(1019), Answer::Refused(Refusal::NotYet));
    assert_eq!(refused(1018), Answer::Refused(Refusal::TooMany));
    assert_eq!(refused(1012), Answer::Refused(Refusal::TokenExpired));
    assert_eq!(refused(1003), Answer::Refused(Refusal::Other(1003)));
    assert_eq!(read_answer(REPORT), Answer::Report);
    assert_eq!(
        read_answer("nonsense"),
        Answer::Refused(Refusal::Unreadable)
    );
}
