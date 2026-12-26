//! Explicitly portable preferences only. No database export, provider
//! configuration, contact address, script source, lists, paths or chart state.
use super::Store;
use crate::i18n::Preference;
use crate::model::app_theme::{AppTheme, AppThemeRef, AppThemeSlots, SLOTS_KEY, THEME_KEY};
use crate::model::chart::ib_desk::CandlePreset;
use crate::model::drawings::favorites::{BarPrefs, FavoriteTools};
use crate::model::pine::instance::{PaneLayout, StoredInput, VisualOrder};
use crate::model::screener::Preferences;
use crate::model::study_templates::{Book, Choice, Starter, Studies, library};
use crate::model::timezone::ChartTimezone;
use crate::model::{IndicatorConfig, MomentFormat};
use degenview_market_core::screener::ALL_MAS;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const MAGIC: &str = "local-charts-preferences";
const VERSION: u32 = 1;
const PENDING: &str = "localCharts.pendingPreferences.v1";
const TEMPLATES: &str = "stock.studyTemplates.v1";
const SCREEN: &str = "equity_screener.v1";
const CANDLES: &str = "stock.candles.v1";
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Storage,
    Invalid,
    Size,
}
impl From<rusqlite::Error> for Problem {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

// Only a catalog reference is portable. Recreate the script from the installed
// library, including after an app update, and never execute text from a JSON file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Indicator {
    code: String,
    inputs: HashMap<String, StoredInput>,
    visible: bool,
    styles: HashMap<String, String>,
    order: VisualOrder,
    pane: PaneLayout,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Template {
    name: String,
    native: IndicatorConfig,
    indicators: Vec<Indicator>,
    preferred: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Templates {
    starter: Option<Starter>,
    entries: Vec<Template>,
}
impl Templates {
    fn from_book(book: Book) -> Self {
        let catalog = library();
        let mut entries = Vec::new();
        for e in book.entries {
            let indicators = e
                .studies
                .scripts
                .into_iter()
                .map(|s| {
                    let item = catalog
                        .iter()
                        .find(|item| item.source.as_ref() == s.source.as_ref())?;
                    Some(Indicator {
                        code: item.code.into(),
                        inputs: s.inputs,
                        visible: s.visible,
                        styles: s.style_overrides,
                        order: s.visual_order,
                        pane: s.pane,
                    })
                })
                .collect::<Option<Vec<_>>>();
            if let Some(indicators) = indicators {
                entries.push(Template {
                    name: e.name,
                    native: e.studies.native,
                    indicators,
                    preferred: book.preferred == Some(Choice::Saved(e.id)),
                });
            }
        }
        Self {
            starter: match book.preferred {
                Some(Choice::Preset(s)) => Some(s),
                _ => None,
            },
            entries,
        }
    }
    fn merge(&self, mut book: Book) -> Result<Book, Problem> {
        if self.entries.len() > 512 {
            return Err(Problem::Size);
        }
        let catalog = library();
        let mut preferred = self.starter.map(Choice::Preset);
        let mut names = HashSet::new();
        for template in &self.entries {
            if template.indicators.len() > 128 || !names.insert(template.name.to_lowercase()) {
                return Err(Problem::Invalid);
            }
            let mut studies = Studies {
                native: template.native,
                scripts: Vec::new(),
            };
            for spec in &template.indicators {
                let Some(item) = catalog.iter().find(|i| i.code == spec.code) else {
                    return Err(Problem::Invalid);
                };
                let mut script = item.instance();
                script.visible = spec.visible;
                script.inputs = spec.inputs.clone();
                script.style_overrides = spec.styles.clone();
                script.visual_order = spec.order;
                script.pane = spec.pane;
                studies.add(script);
            }
            let id = if let Some(found) = book
                .entries
                .iter()
                .find(|v| v.name == template.name && v.studies == studies)
            {
                found.id
            } else {
                let name = if book
                    .entries
                    .iter()
                    .any(|e| e.name.eq_ignore_ascii_case(&template.name))
                {
                    book.next_name(&template.name)
                } else {
                    template.name.clone()
                };
                book.save(None, &name, studies)
                    .map_err(|_| Problem::Invalid)?
            };
            if template.preferred {
                if preferred.is_some() {
                    return Err(Problem::Invalid);
                }
                preferred = Some(Choice::Saved(id));
            }
        }
        if preferred.is_some() {
            book.preferred = preferred
        }
        Ok(book)
    }
}

macro_rules! settings {
    ($($name:ident:$ty:ty=>$key:expr),* $(,)?)=>{
        #[derive(Serialize,Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Choices{
            $( $name:Option<$ty>, )*
        }
        impl Choices{
            fn read(store:&Store)->Result<Self,Problem>{
                let mut value=Self{$($name:store.setting_strict($key)?,)*};
                if let Some(stars)=&mut value.indicators{stars.retain(|key|!key.starts_with("script:"))}
                if let Some(slots)=&mut value.slots{
                    slots.extra.clear();
                    for entry in [&mut slots.light,&mut slots.dark]{
                        if matches!(entry,Some(AppThemeRef::Custom(_))){*entry=None}
                    }
                }
                Ok(value)
            }
            fn write(&self,store:&Store)->Result<(),Problem>{
                $(if let Some(v)=&self.$name{store.set_setting($key,v)?;})*
                Ok(())
            }
        }
    }
}
settings! {
    language:Preference=>super::language::KEY,
    appearance:AppTheme=>THEME_KEY,
    slots:AppThemeSlots=>SLOTS_KEY,
    timezone:ChartTimezone=>super::timezone::KEY,
    date:MomentFormat=>super::moment_format::KEY,
    candles:CandlePreset=>CANDLES,
    timeframes:Vec<String> => super::timeframe_picker::PINNED_KEY,
    favorites:Vec<String> => super::timeframe_picker::FAVORITES_KEY,
    hidden:Vec<String> => super::timeframe_picker::HIDDEN_KEY,
    indicators:Vec<String> => super::indicator_picker::FAVORITES_KEY,
    tools:FavoriteTools=>super::drawing_favorites::KEY,
    toolbar:BarPrefs=>super::drawing_favorites::BAR_KEY,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    format: String,
    version: u32,
    choices: Choices,
    screen: Option<Preferences>,
    templates: Option<Templates>,
}
impl Backup {
    fn validate(&self) -> Result<(), Problem> {
        if self.format != MAGIC || self.version != VERSION {
            return Err(Problem::Invalid);
        }
        if let Some(screen) = &self.screen
            && (screen != &screen.portable()
                || screen.selected_mas & !ALL_MAS != 0
                || screen
                    .overrides
                    .iter()
                    .any(|(preset, filters)| !filters.valid(*preset)))
        {
            return Err(Problem::Invalid);
        }
        if let Some(slots) = &self.choices.slots
            && (!slots.extra.is_empty()
                || [slots.light, slots.dark]
                    .iter()
                    .any(|s| matches!(s, Some(AppThemeRef::Custom(_)))))
        {
            return Err(Problem::Invalid);
        }
        if self
            .choices
            .indicators
            .as_ref()
            .is_some_and(|v| v.iter().any(|i| i.starts_with("script:")))
        {
            return Err(Problem::Invalid);
        }
        if let Some(templates) = &self.templates {
            templates.merge(Book::default())?;
        }
        Ok(())
    }
    pub fn decode(text: &str) -> Result<Self, Problem> {
        if text.len() > MAX_BYTES {
            return Err(Problem::Size);
        }
        let backup: Self = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|_| Problem::Invalid)?;
        backup.validate()?;
        Ok(backup)
    }
    pub fn capture(store: &Store) -> Result<Self, Problem> {
        Ok(Self {
            format: MAGIC.into(),
            version: VERSION,
            choices: Choices::read(store)?,
            screen: store
                .setting_strict::<Preferences>(SCREEN)?
                .map(|v| v.portable()),
            templates: store
                .setting_strict::<Book>(TEMPLATES)?
                .map(Templates::from_book),
        })
    }
    pub fn encode(&self) -> Result<String, Problem> {
        self.validate()?;
        let text = serde_json::to_string_pretty(self).map_err(|_| Problem::Invalid)?;
        if text.len() > MAX_BYTES {
            return Err(Problem::Size);
        }
        Ok(text)
    }
    pub fn count(&self) -> usize {
        self.templates.as_ref().map_or(0, |t| t.entries.len())
    }
    pub fn stage(&self, store: &Store) -> Result<(), Problem> {
        self.validate()?;
        store.set_setting(PENDING, self)?;
        Ok(())
    }
}
pub fn pending(store: &Store) -> bool {
    store.setting::<serde_json::Value>(PENDING).is_some()
}
pub fn cancel(store: &Store) -> Result<(), Problem> {
    store.remove_setting(PENDING)?;
    Ok(())
}

pub fn apply_pending(store: &Store) -> Result<(), Problem> {
    let Some(backup) = store.setting_strict::<Backup>(PENDING)? else {
        return Ok(());
    };
    backup.validate()?;
    store.in_transaction(|| {
        backup.choices.write(store)?;
        if let Some(settings) = backup.screen {
            let mut profile = store
                .setting_strict::<Preferences>(SCREEN)?
                .unwrap_or_default();
            profile.restore_filters(&settings);
            store.set_setting(SCREEN, &profile)?;
        }
        if let Some(templates) = backup.templates {
            let book = store.setting_strict::<Book>(TEMPLATES)?.unwrap_or_default();
            let merged = templates.merge(book)?;
            store.set_setting(TEMPLATES, &merged)?;
        }
        cancel(store)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::pine::instance::PineInstance;
    use degenview_market_core::{DataSource, Timeframe};
    #[test]
    fn only_selected_choices_cross_profiles_and_the_original_book_remains() {
        let from = Store::open_in_memory().unwrap();
        from.set_setting("sec.contact", &"PRIVATE_ADDRESS").unwrap();
        from.set_setting("api_key", &"PRIVATE_CREDENTIAL").unwrap();
        from.set_chart_timezone(ChartTimezone::Tokyo).unwrap();
        let mut p = Preferences::default();
        p.source = DataSource::Schwab;
        p.selected_mas = 12;
        p.lists.insert(p.source, "PRIVATE_LIST".into());
        from.set_setting(SCREEN, &p).unwrap();
        let mut b = Book::default();
        let id = b
            .save(None, "My list", Starter::Desk.studies(Timeframe::DAY_1))
            .unwrap();
        b.preferred = Some(Choice::Saved(id));
        let mut private = Studies::default();
        private.add(PineInstance::new(
            1,
            None,
            "Private script",
            "PRIVATE_SOURCE",
        ));
        b.save(None, "PRIVATE_STUDY", private).unwrap();
        from.set_setting(TEMPLATES, &b).unwrap();
        let json = Backup::capture(&from).unwrap().encode().unwrap();
        assert!(
            !json.contains("PRIVATE_")
                && !json.contains("Schwab")
                && !json.contains("source\": \"//@version")
        );
        let to = Store::open_in_memory().unwrap();
        let mut existing = Book::default();
        existing.save(None, "My list", Studies::default()).unwrap();
        to.set_setting(TEMPLATES, &existing).unwrap();
        let mut local = Preferences::default();
        local.source = DataSource::Alpaca;
        local.lists.insert(local.source, "LOCAL".into());
        to.set_setting(SCREEN, &local).unwrap();
        let backup = Backup::decode(&json).unwrap();
        assert_eq!(backup.count(), 1);
        backup.stage(&to).unwrap();
        assert!(pending(&to));
        assert_ne!(to.chart_timezone(), ChartTimezone::Tokyo);
        cancel(&to).unwrap();
        apply_pending(&to).unwrap();
        assert_ne!(to.chart_timezone(), ChartTimezone::Tokyo);
        backup.stage(&to).unwrap();
        apply_pending(&to).unwrap();
        assert_eq!(to.chart_timezone(), ChartTimezone::Tokyo);
        assert!(!pending(&to));
        let restored = to.setting::<Preferences>(SCREEN).unwrap();
        assert_eq!(restored.selected_mas, 12);
        assert_eq!(restored.source, local.source);
        assert_eq!(restored.lists, local.lists);
        let templates = to.setting::<Book>(TEMPLATES).unwrap();
        assert_eq!(templates.entries.len(), 2);
        assert_eq!(templates.entries[0].studies, Studies::default());
        assert_eq!(templates.entries[1].studies, b.entries[0].studies);
        assert_eq!(
            templates.preferred,
            Some(Choice::Saved(templates.entries[1].id))
        );
    }
    #[test]
    fn unknown_or_damaged_settings_never_change_a_preference() {
        let store = Store::open_in_memory().unwrap();
        for bad in ["{}", "null", "{\"format\":\"something else\"}"] {
            assert!(Backup::decode(bad).is_err())
        }
        let json = Backup::capture(&store).unwrap().encode().unwrap();
        let mut unknown: serde_json::Value = serde_json::from_str(&json).unwrap();
        unknown["api_key"] = "any".into();
        assert!(Backup::decode(&unknown.to_string()).is_err());
        assert!(!pending(&store));
    }
}
