//! Home filling in section by section: each has rows of its own from the
//! start (`bones`), and takes them over as soon as what it needs is here
//! (`tonearm_core::home::Builder`), whichever comes first. Nothing already
//! on the page moves for it.

use super::*;
use tonearm_core::bones;
use home::{Builder, Part, Section};

/// Home being put together for the page opened that time.
#[derive(Default)]
pub(crate) struct State {
    generation: u64,
    builder: Builder,
    chips: bool,
    rest: bool,
}

/// How many rows a section has: its heading and its cards, and Tonearm
/// Mixes' strip between them.
fn rows_of(section: Section) -> usize {
    if section == Section::TonearmMixes { 3 } else { 2 }
}

/// The shortcuts at Home's top have it already (`home::in_quick_access`).
fn has_rows(section: &Section) -> bool {
    *section != Section::ListenAgain
}

impl App {
    /// Rows for each section, standing in for it, then for the shelves after
    /// them. One that likely has nothing has its rows out of sight.
    pub(crate) fn home_sections(self: &Rc<Self>) {
        let rows = self.page.borrow().rows.clone();
        let signed_in = self.client.signed_in();
        let mut sections = Vec::new();
        for section in Section::ALL.into_iter().filter(has_rows) {
            let shelf = match section {
                Section::TonearmMixes => tonearm_core::dj::shelf(&[]).map(|mut shelf| {
                    shelf.items.extend((0..12).map(bones::item));
                    shelf
                }),
                _ => None,
            };
            let shelf = shelf.unwrap_or_else(|| bones::shelf(bones::TITLE, Some(section.layout()), 12));
            let likely = section.likely(signed_in, &self.taste.borrow());
            sections.push((section, rows.row_count()));
            rows.extend(self.blank_shelf(shelf, 0, None).into_iter().map(|row| RowData { hidden: !likely, ..row }));
        }
        for _ in 0..2 {
            rows.extend(self.blank_shelf(bones::shelf(bones::TITLE, Some(Layout::Cards), 12), 0, None));
        }
        self.page.borrow_mut().sections = sections;
    }

    /// Asks for Home. `behind` a copy kept from before, which stays on
    /// screen, it is only kept for the next time.
    pub(crate) fn fetch_home(self: &Rc<Self>, generation: u64, behind: bool) {
        *self.home_parts.borrow_mut() = State { generation, ..State::default() };
        let client = self.client.clone();
        self.api.run(move || {
            home::fetch_each(&client, &|part| on_ui(move |app| app.home_part(generation, part, behind)));
        });
    }

    fn home_part(self: &Rc<Self>, generation: u64, part: Part, behind: bool) {
        let mut held = self.home_parts.borrow_mut();
        let state = &mut *held;
        // Home was opened again since, and asked for afresh.
        if state.generation != generation {
            return;
        }
        let settled = state.builder.take(part, &mut self.taste.borrow_mut());
        if state.builder.done() {
            let page = state.builder.page();
            // While Tonearm Mixes makes today's mixes Home isn't kept: it is
            // fetched again once they're made.
            if let Some(page) = page.ok().filter(|p| !p.shelves.iter().any(|s| s.items.iter().any(is_dj_making_now))) {
                keep_home_page(String::new(), &page);
            }
        }
        if behind || self.page.borrow().generation != generation {
            return;
        }
        let shelves: Vec<_> = settled.into_iter().map(|s| (s, state.builder.shelf(s).cloned())).collect();
        let (chips, rest) = match state.builder.home() {
            Some(Ok(home)) => {
                let chips = (!std::mem::replace(&mut state.chips, true)).then(|| home.chips.clone());
                let rest = state.builder.rest().filter(|_| !state.rest);
                (chips, rest.map(|shelves| Page { shelves, continuation: home.continuation.clone(), ..Page::default() }))
            }
            Some(Err(why)) => {
                let why = why.clone();
                drop(held);
                {
                    let mut page = self.page.borrow_mut();
                    page.sections.clear();
                    page.items.clear();
                    page.places.clear();
                }
                return self.show(generation, Err(why));
            }
            None => (None, None),
        };
        state.rest |= rest.is_some();
        drop(held);
        self.arrive();
        if let Some(chips) = chips {
            self.home_chips(chips);
        }
        for (section, shelf) in shelves {
            // The very first picks: later ones wait for the next time Home
            // opens, never changing under you.
            if section == Section::ListenAgain && !self.has_home_tiles() {
                self.fill_home_tiles();
                self.page.borrow().rows.set_row_data(0, self.home_top_row());
            }
            let shelf = self.under_shortcuts(shelf.into_iter().collect()).pop();
            self.fill_section(section, shelf);
        }
        if let Some(rest) = rest {
            self.ui.set_loading(false);
            self.home_rest(Page { shelves: self.under_shortcuts(rest.shelves), ..rest });
        }
        self.tally_rows();
    }

    /// The chips held up while the page loaded, or what stood in for them,
    /// give way to its own.
    fn home_chips(&self, chips: Vec<innertube::model::Chip>) {
        let rows = self.page.borrow().rows.clone();
        if let Some(at) = (0..rows.row_count()).find(|&r| rows.row_data(r).is_some_and(|row| row.kind == 12)) {
            rows.set_row_data(at, RowData { hidden: chips.is_empty(), ..chip_row(&chips) });
        }
        self.page.borrow_mut().chips = chips;
    }

    /// A section is here, or has nothing in it.
    fn fill_section(self: &Rc<Self>, section: Section, shelf: Option<Shelf>) {
        let Some(at) = self.page.borrow().sections.iter().find(|(s, _)| *s == section).map(|(_, at)| *at) else { return };
        let mut made = self.made();
        let card = shelf.as_ref().is_some_and(|s| s.items.iter().any(is_dj_making));
        if let Some(shelf) = shelf {
            let how = ShelfKind { kind: None, byline: String::new(), wrap: false, first: true, searching: false };
            self.shelf_rows(shelf, at, &how, &mut made);
        }
        // Its rows stay its own, so none after them changes place.
        made.rows.resize(rows_of(section), RowData { kind: 19, hidden: true, ..RowData::default() });
        self.keep_made(at, made);
        if card {
            self.tick_dj_card();
        }
    }

    /// YouTube Music's other shelves, after our own sections.
    fn home_rest(self: &Rc<Self>, rest: Page) {
        // Only what stands in for them goes: a section still on its way
        // keeps its place.
        let page = self.page.borrow();
        let rows = page.rows.clone();
        let end = page.sections.last().map_or(0, |(section, at)| at + rows_of(*section));
        drop(page);
        while rows.row_count() > end {
            rows.remove(rows.row_count() - 1);
        }
        self.append(rest);
    }
}
