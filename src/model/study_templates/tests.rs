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
    let ids = book
        .entries
        .iter()
        .map(|entry| entry.id)
        .collect::<Vec<_>>();
    let study = Study::Script(0);
    assert_eq!(
        book.entries[0].studies.copy_effect(&source, study),
        Some(CopyEffect::Update)
    );
    assert_eq!(
        book.entries[2].studies.copy_effect(&source, study),
        Some(CopyEffect::Add)
    );
    book.preferred = Some(Choice::Saved(ids[1]));
    let before = book.clone();
    assert_eq!(book.copy_to(&source, study, &[]), 0);
    assert_eq!(book.copy_to(&source, Study::Script(99), &ids), 0);
    assert_eq!(book, before);
    assert_eq!(
        book.copy_to(&source, study, &[ids[0], ids[2], ids[0], 99]),
        2
    );
    assert_eq!(book.entries[1], before.entries[1]);
    assert_eq!(book.preferred, before.preferred);
    assert_eq!(book.entries[0].studies.copy_effect(&source, study), None);
    assert_eq!(book.copy_to(&source, study, &ids), 1);
    assert_eq!(book.copy_to(&source, study, &ids), 0);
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
    source.native.hide_volume_profile = true;
    source.native.profile.rows = 42;
    assert_eq!(book.copy_to(&source, Study::Profile, &ids), 3);
    assert_eq!(book.copy_to(&source, Study::Profile, &ids), 0);
    assert!(
        book.entries
            .iter()
            .all(|t| t.studies.native.profile.rows == 42
                && t.studies.native.hide_volume_profile
                && t.studies.native.visible_volume_profile)
    );
    assert_eq!(
        book.entries
            .iter()
            .map(|t| t.studies.count())
            .collect::<Vec<_>>(),
        [4, 3, 2]
    );
}

#[test]
fn copying_the_second_rsi_updates_the_right_instance_and_can_be_repeated() {
    let mut source = Starter::Momentum.studies(Timeframe::DAY_1);
    source.add(source.scripts[0].clone());
    let mut book = Book::default();
    let populated = book.save(None, "Two copies", source.clone()).unwrap();
    let blank = book.save(None, "None yet", Studies::default()).unwrap();
    let first = source.scripts[0].clone();
    let pane = &mut book.entries[0].studies.scripts[2].pane;
    pane.collapsed = true;
    pane.share = Some(0.16);
    let recipient = *pane;
    assert_eq!(
        book.entries[0]
            .studies
            .copy_effect(&source, Study::Script(2)),
        None
    );
    source.scripts[2]
        .inputs
        .insert("length".into(), StoredInput::Int(29));
    assert_eq!(
        book.copy_to(&source, Study::Script(2), &[populated, blank]),
        2
    );
    let saved = &book.entries[0].studies.scripts;
    assert_eq!(saved[0], first);
    assert_eq!(saved[2].pane, recipient);
    assert_eq!(saved[2].inputs, source.scripts[2].inputs);
    assert_eq!(saved[2].id, source.scripts[2].id);
    assert_eq!(book.entries[1].studies.scripts[0].id, 1);
    assert_eq!(
        book.copy_to(&source, Study::Script(2), &[populated, blank]),
        0
    );
    assert_eq!(book.entries[1].studies.count(), 1);
}

#[test]
fn saving_as_a_template_takes_the_timeframes_but_no_links_to_another_layout() {
    use crate::model::indicators::intervals::{Intervals, Rule};
    use crate::model::{BuiltIn, IndicatorConfig};
    let mut native = IndicatorConfig::default();
    let kind = BuiltIn::Vrvp;
    let rule = Rule {
        intervals: Intervals::Only([Timeframe::MINUTE_15].into()),
        link: std::num::NonZeroU64::new(44),
    };
    kind.set_applied(&mut native, true);
    kind.set_rule(&mut native, rule.clone());
    let mut script = PineInstance::new(8, None, "Test", "plot(1)");
    script.set_rule(rule.clone());
    let template = Studies::from_chart(native.clone(), std::slice::from_ref(&script));
    assert_eq!(kind.rule(&native), rule);
    assert_eq!(script.rule(), Some(&rule));
    let local = Rule { link: None, ..rule };
    assert_eq!(kind.rule(&template.native), local);
    assert_eq!(template.scripts[0].rule(), Some(&local));
    let source = Studies {
        native,
        scripts: vec![script],
    };
    let updated = Studies::default()
        .with_indicator(&source, Study::Profile)
        .unwrap()
        .with_indicator(&source, Study::Script(0))
        .unwrap();
    assert_eq!(updated, template);
    assert_eq!(updated.copy_effect(&source, Study::Profile), None);
}
