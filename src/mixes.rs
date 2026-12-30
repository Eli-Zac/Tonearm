//! Home's day of Tonearm Mixes: Tonearm DJ's card with the mixes beside it
//! (`DjShelf`), what the card says while they are being made, and today's put
//! in once they are.

use super::*;
use tonearm_core::dj;

/// The kind of row they are on.
const KIND: i32 = 18;

impl App {
    /// Tonearm DJ and the mixes, in one row under their heading.
    pub(crate) fn mixes_row(self: &Rc<Self>, shelf: Shelf, at: usize, made: &mut Made) {
        let generation = self.page.borrow().generation;
        let being_made = dj::is_being_made(&shelf);
        let mut items = shelf.items.into_iter();
        let Some(lead) = items.next() else { return };
        self.show_record();
        std::thread::spawn(|| {
            if dj::cut_record() {
                on_ui(|app| app.show_record());
            }
        });
        let look = self.ui.global::<DjLead>();
        look.set_line(lead.subtitle.as_str().into());
        look.set_making(being_made);
        look.set_none(dj::NONE_YET.0.into());
        look.set_none_line(dj::NONE_YET.1.into());
        // Its card draws the record, not the cover it has elsewhere.
        let mut card = self.item_data(&Item { thumb: String::new(), ..lead.clone() }, made.next_id, 0, Target::Warm);
        card.tile = 0;
        let mut row = RowData { kind: KIND, item: card, ..RowData::default() };
        made.places.push(Place::Row(at + made.rows.len()));
        made.items.push(lead);
        made.next_id += 1;
        let cards = Rc::new(VecModel::<ItemData>::default());
        for (index, item) in items.enumerate() {
            let target = Target::Page { generation, id: made.next_id };
            // All of them are mixed playlists, so a row says whose songs.
            let line = item.subtitle.as_str().into();
            cards.push(ItemData { mixed: false, subtitle: line, runs: ModelRc::default(), ..self.list_data(&item, made.next_id, target) });
            made.places.push(Place::Card(cards.clone(), index));
            made.items.push(item);
            made.next_id += 1;
        }
        if being_made {
            for seed in 0..dj::coming() {
                cards.push(ItemData { bones: true, ..self.item_data(&tonearm_core::bones::item(seed), 0, 0, Target::Warm) });
            }
        }
        row.style = cards.row_count() as i32;
        row.cards = ModelRc::from(cards);
        made.rows.push(row);
        if being_made {
            self.watch_mixes();
        }
    }

    fn show_record(&self) {
        let picture = |file: &str| Image::load_from_path(std::path::Path::new(file.trim_start_matches("file:"))).unwrap_or_default();
        let record = dj::record();
        let look = self.ui.global::<DjLead>();
        look.set_disc(picture(&record.disc));
        look.set_glow(picture(&record.glow));
    }

    fn mixes_at(&self) -> Option<usize> {
        self.page.borrow().rows.iter().position(|row| row.kind == KIND && !row.bones)
    }

    /// Another of the account's devices began making them.
    pub(crate) fn mixes_begun_elsewhere(self: &Rc<Self>) {
        if self.mixes_at().is_some() {
            self.put_mixes(dj::shelf(&[]));
        }
    }

    /// While Home shows them being made, the card says how far it has got,
    /// and they come in once they're there.
    fn watch_mixes(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.mixes_timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
            let Some(app) = weak.upgrade() else { return };
            // Home's row may not be up yet, the first time.
            if app.mixes_at().is_none() && !matches!(app.history.borrow().last(), Some(Route::Home)) {
                return app.mixes_timer.stop();
            }
            if let Some(line) = dj::doing() {
                return app.ui.global::<DjLead>().set_line(line.into());
            }
            app.mixes_timer.stop();
            let client = app.client.clone();
            let generation = app.page.borrow().generation;
            std::thread::spawn(move || {
                let shelf = dj::shelf(&dj::made(&client));
                on_ui(move |app| {
                    if app.page.borrow().generation == generation {
                        app.put_mixes(shelf);
                    }
                });
            });
        });
    }

    /// Puts them in the place of those on Home. The rest of it stays.
    fn put_mixes(self: &Rc<Self>, shelf: Shelf) {
        // Their heading is over them.
        let Some(at) = self.mixes_at().and_then(|at| at.checked_sub(1)) else { return };
        let mut made = self.made();
        let how = ShelfKind { kind: None, byline: String::new(), wrap: false, first: true, searching: false };
        self.shelf_rows(shelf, at, &how, &mut made);
        self.fade_in();
        self.keep_made(at, made);
        self.tally_rows();
    }
}
