use super::*;
use crate::model::pine::instance::StoredInput;
use local_charts_pine::compiler::compile;
use local_charts_pine::syntax::token::Limits;
use std::collections::HashSet;

#[test]
fn every_catalog_entry_compiles_and_every_method_includes_a_reference() {
    let items = library();
    assert!(items.len() >= 40);
    let mut ids = HashSet::new();
    let mut failures = vec![];
    for item in items {
        assert!(ids.insert(item.code));
        let program = compile(
            &item.source,
            Limits::default(),
            &crate::store::scripts::registry::LibraryRegistry,
        );
        if !program.is_valid() {
            failures.push((
                item.code,
                program
                    .diagnostics
                    .iter()
                    .map(|d| d.message.clone())
                    .collect::<Vec<_>>(),
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
    let mut refs = 0;
    for choice in Starter::ALL {
        if choice.reference().is_some() {
            refs += 1;
        }
        for tf in [Timeframe::MINUTE_1, Timeframe::DAY_1] {
            let set = choice.studies(tf);
            assert_eq!(set.scripts.is_empty(), choice == Starter::Price);
            assert!(set.scripts.iter().all(|s| known_source(&s.source)));
        }
    }
    assert_eq!(refs, 10);
}

#[test]
fn separate_saved_sets_round_trip_preferred_and_do_not_rewrite_the_starters() {
    let mut book = Book::default();
    assert_eq!(book.choice(false), Choice::Preset(Starter::Price));
    assert_eq!(book.choice(true), Choice::Preset(Starter::Desk));
    let mut draft = Starter::Momentum.studies(Timeframe::DAY_1);
    draft.scripts[0]
        .inputs
        .insert("length".into(), StoredInput::Int(7));
    draft.scripts[0]
        .style_overrides
        .insert("plot.1.color".into(), "blue".into());
    let id = book.save(None, "  My   RSI   ", draft.clone()).unwrap();
    assert_eq!(
        book.save(None, "my rsi", Studies::default()),
        Err(NameError::Taken)
    );
    assert_eq!(
        book.save(None, " ", Studies::default()),
        Err(NameError::Empty)
    );
    let id2 = book.save(None, "Fast", draft.clone()).unwrap();
    book.preferred = Some(Choice::Saved(id));
    book.save(Some(id2), "Slower", Studies::default()).unwrap();
    let mut read: Book = serde_json::from_slice(&serde_json::to_vec(&book).unwrap()).unwrap();
    assert_eq!(read.choice(true), Choice::Saved(id));
    assert_eq!(read.name(Choice::Saved(id)), Some("My RSI"));
    assert_eq!(
        read.studies(Choice::Saved(id), Timeframe::WEEK_1),
        Some(draft)
    );
    assert!(
        Starter::Momentum.studies(Timeframe::DAY_1).scripts[0]
            .inputs
            .is_empty()
    );
    read.delete(id);
    assert_eq!(read.choice(true), Choice::Preset(Starter::Price));
    assert_eq!(read.name(Choice::Saved(id2)), Some("Slower"));
    let id3 = read.save(None, "New", Studies::default()).unwrap();
    assert_ne!(id3, id);
}

#[test]
fn copying_an_indicator_to_every_template_does_not_replace_the_other_indicators() {
    let mut book = Book::default();
    let mut source = Starter::Wilder.studies(Timeframe::DAY_1);
    book.save(None, "W", source.clone()).unwrap();
    book.save(None, "M", Starter::Momentum.studies(Timeframe::DAY_1))
        .unwrap();
    book.save(None, "C", Studies::default()).unwrap();
    source.scripts[0]
        .inputs
        .insert("length".into(), StoredInput::Int(8));
    book.copy_to_all(&source, Study::Script(0));
    assert_eq!(
        book.entries
            .iter()
            .map(|t| t.studies.count())
            .collect::<Vec<_>>(),
        [3, 2, 1]
    );
    for t in &book.entries {
        assert_eq!(t.studies.scripts[0].inputs, source.scripts[0].inputs);
    }
    source.native.visible_volume_profile = true;
    source.native.profile.rows = 42;
    book.copy_to_all(&source, Study::Profile);
    assert!(
        book.entries
            .iter()
            .all(|t| t.studies.native.profile.rows == 42)
    );
}
