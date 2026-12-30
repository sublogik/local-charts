use super::*;

#[test]
fn a_contract_names_the_apps_own_market() {
    let id = |contract: &Contract| contract.instrument().map(|i| i.symbol);
    assert_eq!(id(&share("AAPL", 265_598)).as_deref(), Some("AAPL"));
    let mut canadian = share("SHOP", 195_014_116);
    canadian.id.currency = "CAD".into();
    canadian.listing_exchange = "TSE".into();
    assert_eq!(id(&canadian).as_deref(), Some("SHOP@TSE.CAD.195014116"));
    let mut call = share("AAPL", 1);
    call.kind = AssetKind::Option;
    call.local_symbol = "AAPL  260116C00240000".into();
    call.id.expiry = "20260116".into();
    call.strike = 240.0;
    call.right = Some('C');
    assert_eq!(id(&call).as_deref(), Some("AAPL260116C00240000"));
    assert_eq!(call.name(), "AAPL 16 Jan 26 240 C");
    assert_eq!(call.multiplier(), 100.0);
    let mut combo = share("AAPL", 2);
    combo.kind = AssetKind::Combo;
    assert_eq!(id(&combo), None);
    let mut future = share("MES", 3);
    future.kind = AssetKind::Future;
    future.local_symbol = "MESH7".into();
    future.listing_exchange = "CME".into();
    future.id.expiry = "20270319".into();
    assert_eq!(future.name(), "MES Mar 27");
    assert_eq!(id(&future).as_deref(), Some("MESH7@CME.USD.FUT.3"));
}

#[test]
fn an_account_number_does_not_print_itself() {
    assert!(!format!("{:?}", account()).contains("0000001"));
    assert!(!format!("{:?}", order(1, Status::Working)).contains("0000001"));
}
