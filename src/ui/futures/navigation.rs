use crate::model::futures::{Category, Group, Root};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum List {
    BuiltIn(Category),
    Own(usize),
    /// A linked or searched family outside the preset and saved lists.
    Search,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Overview,
    Months,
    Spreads,
}

/// The host saves only these preferences. Quotes, permissions, account
/// identifiers and position information cannot be serialized with them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub groups: Vec<Group>,
    pub list: List,
    pub root: Root,
    pub mode: Mode,
    pub expired: bool,
    pub descending: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            list: List::BuiltIn(Category::Indices),
            root: Root::parse("ES").expect("built-in futures root"),
            mode: Mode::Months,
            expired: false,
            descending: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    Name,
    Root(usize),
    Duplicate(usize),
    Limit,
    InputLength,
    Missing,
}

impl Settings {
    pub fn validate(&self) -> Result<(), Invalid> {
        if self.groups.len() > Group::MAX_GROUPS {
            return Err(Invalid::Limit);
        }
        if matches!(self.list, List::Own(i) if i >= self.groups.len()) {
            return Err(Invalid::Missing);
        }
        for (i, group) in self.groups.iter().enumerate() {
            if !group.valid()
                || self.groups[..i]
                    .iter()
                    .any(|g| g.name.to_lowercase() == group.name.to_lowercase())
            {
                return Err(Invalid::Name);
            }
        }
        Ok(())
    }

    fn roots(&self) -> Vec<Root> {
        match self.list {
            List::BuiltIn(category) => category.roots().collect(),
            List::Own(i) => self.groups[i].roots.clone(),
            List::Search => vec![self.root.clone()],
        }
    }
}

/// A continuous selection follows a new front. A dated selection never
/// moves to another delivery when the table rolls, reorders or refreshes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Selection {
    Continuous,
    Month(i32),
    Spread(i32, i32),
}

pub(super) struct Navigation {
    pub settings: Settings,
    pub roots: Vec<Root>,
    pub selection: Option<Selection>,
    pub scroll: f32,
    pub reveal: bool,
}

impl Navigation {
    pub fn new(settings: Settings) -> Result<Self, Invalid> {
        settings.validate()?;
        let mut nav = Self {
            roots: settings.roots(),
            settings,
            selection: None,
            scroll: 0.0,
            reveal: false,
        };
        nav.match_group();
        Ok(nav)
    }

    fn match_group(&mut self) {
        let root = &self.settings.root;
        if self.roots.contains(root) {
            return;
        }
        self.settings.list = Category::ALL
            .into_iter()
            .find(|c| c.roots().any(|r| &r == root))
            .map(List::BuiltIn)
            .or_else(|| {
                self.settings
                    .groups
                    .iter()
                    .position(|g| g.roots.contains(root))
                    .map(List::Own)
            })
            .unwrap_or(List::Search);
        self.roots = self.settings.roots();
    }

    pub fn choose(&mut self, list: List) {
        self.settings.list = list;
        self.roots = self.settings.roots();
        self.settings.root = self.roots[0].clone();
        self.mode(Mode::Overview);
    }

    pub fn expand(&mut self, root: Root) {
        self.settings.root = root;
        self.match_group();
        self.mode(Mode::Months);
    }

    pub fn mode(&mut self, mode: Mode) {
        self.settings.mode = mode;
        self.scroll = 0.0;
        self.selection = None;
        self.reveal = false;
    }

    pub fn follow(&mut self, root: Root, con_id: Option<i32>) {
        self.expand(root);
        self.selection = Some(con_id.map_or(Selection::Continuous, Selection::Month));
        self.reveal = con_id.is_some();
    }

    /// Parse the whole edit before replacing a group. A single bad line is
    /// reported in place and leaves the old group and selection untouched.
    pub fn save_group(
        &mut self,
        index: Option<usize>,
        name: &str,
        lines: &str,
    ) -> Result<(), Invalid> {
        if name.chars().count() > Group::MAX_NAME {
            return Err(Invalid::Name);
        }
        if lines.len() > Group::MAX_INPUT {
            return Err(Invalid::InputLength);
        }
        let name = name.trim();
        let mut roots = Vec::new();
        for (line, text) in lines
            .lines()
            .enumerate()
            .filter(|(_, s)| !s.trim().is_empty())
        {
            let root = Root::parse(text).ok_or(Invalid::Root(line + 1))?;
            if roots.len() == Group::MAX_ROOTS {
                return Err(Invalid::Limit);
            }
            if roots.contains(&root) {
                return Err(Invalid::Duplicate(line + 1));
            }
            roots.push(root);
        }
        if roots.is_empty() {
            return Err(Invalid::Root(1));
        }
        let group = Group {
            name: name.into(),
            roots,
        };
        let groups = &mut self.settings.groups;
        if !group.valid()
            || groups
                .iter()
                .enumerate()
                .any(|(i, g)| Some(i) != index && g.name.to_lowercase() == name.to_lowercase())
        {
            return Err(Invalid::Name);
        }
        let index = match index {
            Some(i) => {
                *groups.get_mut(i).ok_or(Invalid::Missing)? = group;
                i
            }
            None if groups.len() < Group::MAX_GROUPS => {
                groups.push(group);
                groups.len() - 1
            }
            None => return Err(Invalid::Limit),
        };
        self.choose(List::Own(index));
        Ok(())
    }

    pub fn delete_group(&mut self, index: usize) {
        // A symbol link can change the active list while the editor
        // is open. Delete the group the user confirmed, keeping the link.
        self.settings.groups.remove(index);
        match self.settings.list {
            List::Own(i) if i == index => self.choose(List::BuiltIn(Category::Indices)),
            List::Own(i) if i > index => self.settings.list = List::Own(i - 1),
            _ => {}
        }
    }
}
