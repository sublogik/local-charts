//! Edit an isolated study set. Nothing is written or applied by navigation.
mod copy;
mod details;
mod preview;
mod profile;
mod view;
pub(crate) use profile::{ProfilePage, ProfilePanel, profile_controls};
#[cfg(test)]
mod tests;
use crate::i18n::tr;
use crate::model::pine::presets::IndicatorPresets;
use crate::model::study_templates::{
    Book, Choice, LibraryItem, NameError, Starter, Studies, Study, library,
};
use crate::ui::chart::indicator_host::Destinations;
use crate::ui::chart::scope::Selection;
use crate::ui::pine::settings_popover::PineSettingsPopover;
use local_charts_market_core::Timeframe;
use local_charts_pine::outputs::style_overrides::StyleRow;
use std::sync::Arc;

pub enum Target {
    Starter(Starter),
    Saved(Box<Studies>),
    Custom(Box<Studies>),
}
pub enum Action {
    Cancel,
    Write {
        book: Box<Book>,
        select: Option<Choice>,
        close: bool,
    },
    Apply(Target, Vec<u64>),
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Library,
    Contents,
    Details,
}
#[derive(Clone, Copy)]
enum Confirm {
    Change(Option<Choice>),
    Close,
    Delete(u64),
    Replace { pending: bool },
}
#[derive(Clone, Copy)]
enum SaveMode {
    New,
    Update(u64),
    Choose,
}

pub struct Editor {
    pub book: Book,
    presets: IndicatorPresets,
    pub error: Option<String>,
    pub existing_styles: Vec<(Arc<str>, Vec<StyleRow>)>,
    personal: bool,
    tf: Timeframe,
    current: Option<Studies>,
    destinations: Option<Destinations>,
    selected: Option<Choice>,
    original: Studies,
    draft: Studies,
    name: String,
    items: Vec<LibraryItem>,
    search: String,
    page: Page,
    active: Option<Study>,
    edits: Option<PineSettingsPopover>,
    reset_gen: u64,
    confirm: Option<Confirm>,
    copying: Option<copy::Transfer>,
    copied: bool,
    pub pending: Vec<u64>,
    saved: bool,
    read_only: bool,
    scroll_to_selection: bool,
}

impl Editor {
    pub fn new(
        loaded: Result<Book, String>,
        presets: IndicatorPresets,
        personal: bool,
        tf: Timeframe,
        current: Option<Studies>,
        selection: Option<Selection>,
    ) -> Self {
        let (book, error) = match loaded {
            Ok(b) => (b, None),
            Err(e) => (Book::default(), Some(e)),
        };
        let selected = if current.is_some() {
            None
        } else {
            Some(book.choice(personal))
        };
        let mut edit = Self {
            book,
            presets,
            read_only: error.is_some(),
            error,
            existing_styles: vec![],
            personal,
            tf,
            current,
            destinations: selection.map(Destinations::new),
            selected,
            original: Studies::default(),
            draft: Studies::default(),
            name: String::new(),
            items: library(),
            search: String::new(),
            page: Page::Library,
            active: None,
            edits: None,
            reset_gen: 0,
            confirm: None,
            copying: None,
            copied: false,
            pending: Vec::new(),
            saved: false,
            scroll_to_selection: true,
        };
        edit.load(selected);
        edit.page = Page::Library;
        edit
    }

    fn load(&mut self, pick: Option<Choice>) {
        self.selected = pick;
        self.draft = match pick {
            Some(key) => self.book.studies(key, self.tf).unwrap_or_default(),
            None => self.current.clone().unwrap_or_default(),
        };
        if matches!(pick, Some(Choice::Preset(_))) {
            self.presets.apply_native(&mut self.draft.native, false);
            self.presets.apply_to_new(&mut self.draft.scripts);
        }
        self.original = self.draft.clone();
        self.name = match pick {
            Some(Choice::Saved(id)) => self.book.name(Choice::Saved(id)).unwrap_or("").to_owned(),
            _ => String::new(),
        };
        self.active = None;
        self.edits = None;
        self.confirm = None;
        self.copying = None;
        self.copied = false;
        self.saved = false;
        self.page = Page::Contents;
        if !self.read_only {
            self.error = None
        }
    }

    fn dirty(&self) -> bool {
        self.draft != self.original
            || match self.selected {
                Some(key @ Choice::Saved(_)) => self.book.name(key) != Some(self.name.trim()),
                _ => !self.name.trim().is_empty(),
            }
    }

    fn pick(&mut self, choice: Option<Choice>) {
        if self.selected == choice {
            self.page = Page::Contents;
        } else if self.dirty() {
            self.confirm = Some(Confirm::Change(choice));
        } else {
            self.load(choice)
        }
    }

    fn close(&mut self) -> Option<Action> {
        if self.confirm.take().is_some() {
            return None;
        }
        if self.dirty() {
            self.confirm = Some(Confirm::Close);
            None
        } else {
            Some(Action::Cancel)
        }
    }

    pub fn committed(&mut self, book: Book, select: Option<Choice>) {
        self.book = book;
        if let Some(choice) = select {
            self.load(Some(choice));
            self.scroll_to_selection = true;
        } else if let Some(choice @ Choice::Saved(_)) = self.selected
            && let Some(saved) = self.book.studies(choice, self.tf)
        {
            // A study copy can include the template in the editor. Keep its
            // draft and compare it to just what actually reached the store.
            self.original = saved;
        }
        self.copied = select.is_none();
        self.saved = true;
        self.error = None;
        self.confirm = None;
    }

    fn write(&mut self, mode: SaveMode) -> Option<Action> {
        if self.read_only {
            return None;
        }
        let mut book = self.book.clone();
        let choosing = matches!(mode, SaveMode::Choose);
        let pick = if choosing && !self.dirty() && self.selected.is_some() {
            self.selected?
        } else {
            let update = match mode {
                SaveMode::Update(id) => Some(id),
                SaveMode::New | SaveMode::Choose => None,
            };
            let selected = self.selected.and_then(|key| book.name(key));
            let auto = update.is_none()
                && (self.name.trim().is_empty()
                    || matches!(self.selected, Some(Choice::Saved(_)))
                        && selected == Some(self.name.trim()));
            let name = if auto {
                book.next_name(selected.unwrap_or_else(|| tr!("Template")))
            } else {
                self.name.clone()
            };
            let id = match book.save(update, &name, self.draft.clone()) {
                Ok(id) => id,
                Err(problem) => {
                    self.error = Some(
                        match problem {
                            NameError::Taken => tr!("That template name is already in use."),
                            NameError::Empty | NameError::TooLong => {
                                tr!("Enter a template name of 1 to 48 characters.")
                            }
                            NameError::Missing => tr!(
                                "Templates changed in another tab. Reopen the editor to load them."
                            ),
                        }
                        .into(),
                    );
                    self.page = Page::Contents;
                    return None;
                }
            };
            Choice::Saved(id)
        };
        if choosing {
            book.preferred = Some(pick)
        }
        Some(Action::Write {
            book: Box::new(book),
            select: Some(pick),
            close: choosing && self.destinations.is_none(),
        })
    }

    fn confirmed(&mut self) -> Option<Action> {
        match self.confirm.take()? {
            Confirm::Close => Some(Action::Cancel),
            Confirm::Change(choice) => {
                self.load(choice);
                None
            }
            Confirm::Delete(id) => {
                let mut book = self.book.clone();
                book.delete(id);
                let pick = book.choice(self.personal);
                Some(Action::Write {
                    book: Box::new(book),
                    select: Some(pick),
                    close: false,
                })
            }
            Confirm::Replace { .. } => self.apply(),
        }
    }

    /// Applying to one chart is undoable in one step. Confirm any group
    /// replacement or loss of an unfinished interactive setup first.
    fn request_apply(&mut self) -> Option<Action> {
        let ids = self.destinations.as_ref()?.selected();
        let pending = self.pending.iter().any(|id| ids.contains(id));
        if ids.len() > 1 || pending {
            self.confirm = Some(Confirm::Replace { pending });
            return None;
        }
        self.apply()
    }

    fn apply(&self) -> Option<Action> {
        let ids = self.destinations.as_ref()?.selected();
        if ids.is_empty() {
            return None;
        }
        let target = match self.selected {
            Some(Choice::Preset(preset)) if self.draft == self.original => Target::Starter(preset),
            Some(Choice::Saved(_)) if self.draft == self.original => {
                Target::Saved(Box::new(self.draft.clone()))
            }
            _ => Target::Custom(Box::new(self.draft.clone())),
        };
        Some(Action::Apply(target, ids))
    }
}
