//! The first sidebar setting was independent of the shared watchlist documents.
//! Read it only until this installation saves a v2 choice. Leave v1 intact so
//! an older build can continue to read it without dropping the new switches.
use crate::model::watchlist::{EntryId, WatchlistSymbolDisplay};
use crate::ui::watchlist::appearance::{
    Column, CompanyStyle, Density, Field, ListStyle, Look, Preferences, Section,
};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Previous {
    lists: BTreeMap<EntryId, OldLook>,
    named: BTreeMap<String, OldLook>,
    width: Option<u16>,
    split: Option<u16>,
    folded: bool,
    order: BTreeMap<EntryId, (Field, bool)>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OldLook {
    list: List,
    company: Company,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    density: Density,
    height: u16,
    subtitle: bool,
    lead: WatchlistSymbolDisplay,
    columns: Vec<Column>,
    symbol_width: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Company {
    density: Density,
    sticky: bool,
    sections: Vec<Section>,
}

impl OldLook {
    fn upgrade(self) -> Look {
        let mut list = ListStyle::preset(self.list.density);
        list.height = self.list.height;
        list.identity.lead = self.list.lead;
        list.identity.subtitle = self.list.subtitle;
        list.identity.both = self.list.subtitle;
        list.identity.exchange = self.list.subtitle;
        list.columns = self.list.columns;
        list.symbol_width = self.list.symbol_width;
        let mut company = CompanyStyle::preset(self.company.density);
        company.sticky = self.company.sticky;
        company.sections = self.company.sections;
        Look { list, company }
    }
}

impl Previous {
    pub(super) fn upgrade(self) -> Preferences {
        Preferences {
            lists: self
                .lists
                .into_iter()
                .map(|(id, look)| (id, look.upgrade()))
                .collect(),
            named: self
                .named
                .into_iter()
                .map(|(name, look)| (name, look.upgrade()))
                .collect(),
            width: self.width,
            widths: BTreeMap::new(),
            split: self.split,
            folded: self.folded,
            order: self.order,
        }
    }
}
