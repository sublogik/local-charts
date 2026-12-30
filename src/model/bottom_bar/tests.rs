use super::*;
use local_charts_market_core::DataSource;

#[test]
fn duplicates_have_independent_options_and_move_across_groups() {
    let mut bar = Bar::default();
    let a = bar.add(Kind::Quotes).unwrap();
    let b = bar.add(Kind::Quotes).unwrap();
    bar.get_mut(a).unwrap().visible = false;
    assert!(
        !serde_json::to_string(&bar)
            .unwrap()
            .contains("expanded_only")
    );
    bar.get_mut(b).unwrap().expanded_only = true;
    bar.place(b, Side::Right);
    bar.move_to(a, 0);
    assert_eq!(bar.blocks[0].side, Side::Left);
    assert!(!bar.blocks[0].visible);
    assert!(!bar.get_mut(a).unwrap().shown(true));
    assert!(bar.get_mut(b).unwrap().visible);
    assert!(!bar.get_mut(b).unwrap().shown(false));
    assert!(bar.get_mut(b).unwrap().shown(true));
    assert_eq!(bar.get_mut(b).unwrap().side, Side::Right);
    assert!(bar.valid());
    let stored = serde_json::to_string(&bar).unwrap();
    assert_eq!(serde_json::from_str::<Bar>(&stored).unwrap(), bar);
}

#[test]
fn layout_then_window_then_default_and_saved_sets_are_independent() {
    let mut settings = Settings::default();
    let own = Bar::preset(Preset::Simple);
    settings.set(Scope::Window(1), own.clone());
    settings.library.sets.insert("Desk".into(), own.clone());
    settings.set(Scope::Layout(3), Bar::preset(Preset::Markets));
    assert_eq!(settings.active(1, Some(3)).0, Scope::Layout(3));
    assert_eq!(settings.active(2, Some(3)).0, Scope::Layout(3));
    assert_eq!(settings.active(1, None).1, &own);
    assert_eq!(settings.active(2, None).0, Scope::Shared);
    settings.select(1, Some(3), Scope::Window(1));
    assert_eq!(settings.active(1, Some(3)).0, Scope::Window(1));
    settings.select(1, Some(3), Scope::Shared);
    assert_eq!(settings.active(1, Some(3)).0, Scope::Shared);
    assert_eq!(settings.library.sets["Desk"], own);
    // Going back to the shared bar must not destroy either customization.
    let library = serde_json::to_vec(&settings.library).unwrap();
    settings.library = serde_json::from_slice(&library).unwrap();
    settings.select(1, Some(3), Scope::Layout(3));
    assert_eq!(settings.active(2, Some(3)).1, &Bar::preset(Preset::Markets));
    settings.select(1, Some(3), Scope::Window(1));
    assert_eq!(settings.active(1, Some(3)).1, &own);
    settings.select(1, None, Scope::Layout(3));
    assert_eq!(settings.active(1, None).0, Scope::Window(1));
}

#[test]
fn invalid_ids_counts_symbols_and_unknown_options_do_not_replace_a_saved_bar() {
    let mut bar = Bar::default();
    bar.blocks[0].id = bar.blocks[1].id;
    assert!(!bar.valid());
    bar = Bar::default();
    bar.blocks[0].id = u64::MAX;
    assert!(!bar.valid());
    bar = Bar::default();
    bar.blocks[0].count = 0;
    assert!(!bar.valid());
    bar = Bar::default();
    bar.blocks[0]
        .picks
        .push(InstrumentId::new(DataSource::Ibkr, " "));
    assert!(!bar.valid());
    let mut value = serde_json::to_value(Bar::default()).unwrap();
    value["blocks"][0]["future"] = true.into();
    assert!(serde_json::from_value::<Bar>(value).is_err());
}

#[test]
fn aliases_share_one_pick_and_the_list_is_bounded() {
    let mut block = Block::new(Kind::Quotes, 1);
    for symbol in ["BTC", "BTC/USDT"] {
        block.toggle_quote(InstrumentId::new(DataSource::Binance, symbol));
    }
    assert!(block.picks.is_empty());
    for n in 0..30 {
        block.toggle_quote(InstrumentId::new(DataSource::Ibkr, n.to_string()));
    }
    assert_eq!(block.picks.len(), MAX_PICKS);
}
