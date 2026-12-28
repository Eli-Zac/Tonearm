//! Quick access on the phone: a section at the top of Home, laid out as
//! YouTube Music's app lays out its own. The pins are the desktop's, kept in the core's
//! `quick_access` file and synced through the Tonearm account; what is
//! left of the grid fills with what you opened and played lately.

use std::collections::HashSet;

use tonearm_core::history;
use tonearm_core::innertube::model;
use tonearm_core::quick_access::{self, QuickAccess};

use crate::pages::{self, Item};
use crate::Tonearm;

/// The grid is pages of nine, three by three, and holds this many.
const MOST: usize = 27;
/// Tiles on a page.
const PAGE: usize = 9;

/// One tile of Quick access.
#[derive(uniffi::Record)]
pub struct QuickTile {
    /// What a tap opens; for a folder, its first pin.
    pub item: Item,
    /// Pinned to Quick access, so its tile shows the pin.
    pub pinned: bool,
    /// A folder of pins, opened over Quick access by a tap.
    pub folder: Option<QuickFolder>,
}

/// A folder in Quick access: its name and what is in it, in pin order.
#[derive(uniffi::Record)]
pub struct QuickFolder {
    pub name: String,
    pub items: Vec<Item>,
}

#[uniffi::export]
impl Tonearm {
    /// Quick access on Home: the pins first, in the order they were made,
    /// then the albums, artists and playlists you opened lately, then the
    /// songs you played. Empty when there is nothing yet.
    pub fn quick_access_tiles(&self) -> Vec<QuickTile> {
        let pins = QuickAccess::load();
        // A folder's pins after its first show only inside it.
        let mut seen: HashSet<String> = pins
            .folder_names()
            .iter()
            .flat_map(|f| pins.in_folder(f).into_iter().skip(1))
            .filter_map(|i| history::key_of(&pins.items()[i]))
            .collect();
        let mut out: Vec<QuickTile> = Vec::new();
        let mut add = |item: &model::Item, pinned: bool, out: &mut Vec<QuickTile>| {
            let Some(key) = history::key_of(item) else { return };
            if out.len() < MOST && seen.insert(key) {
                out.push(QuickTile { item: pages::item(item), pinned, folder: None });
            }
        };
        // The pins, a folder as one tile where its first pin is.
        for row in pins.rows() {
            match row {
                quick_access::Row::Pin(i) => add(&pins.items()[i], true, &mut out),
                quick_access::Row::Folder(name) => {
                    let inside: Vec<&model::Item> = pins.in_folder(&name).into_iter().map(|i| &pins.items()[i]).collect();
                    let Some(first) = inside.first() else { continue };
                    let before = out.len();
                    add(first, true, &mut out);
                    if out.len() > before {
                        let folder = QuickFolder { name, items: inside.iter().map(|i| pages::item(i)).collect() };
                        out[before].folder = Some(folder);
                    }
                }
            }
        }
        // Then YouTube Music's own picks, as its app's Speed dial has them,
        // and songs played and pages opened here: all of it when signed out
        // or before home was first read, otherwise only enough to fill the
        // last page of nine, which YouTube Music's picks alone left part
        // empty (issue #9).
        let suggested = quick_access::suggested();
        let pinned = out.len();
        let fill = |picked: usize| {
            let pages = (pinned + picked).div_ceil(PAGE).max(1);
            if suggested.is_empty() { MOST } else { pages * PAGE - pinned }
        };
        let recent = self.taste.lock().unwrap().recent_all(MOST * 3);
        for pick in quick_access::picks(&pins, &suggested, recent, MOST.saturating_sub(pinned), fill) {
            out.push(QuickTile { item: pages::item(&pick), pinned: false, folder: None });
        }
        out
    }

    /// Home before any of it is here: all blanks.
    pub fn blank_home(&self) -> pages::Page {
        home_so_far(&Default::default(), self.client.signed_in(), &self.taste.lock().unwrap())
    }

    /// Home as the phone lays it out: as `home`, less YouTube Music's
    /// "Listen again", which fills Quick access above it instead, as its
    /// app's Speed dial does. `so_far` is told of it as its sections come,
    /// blanks in the place of those still on their way.
    pub fn home_page(&self, so_far: std::sync::Arc<dyn crate::HomeSoFar>) -> Result<pages::Page, crate::TonearmError> {
        use tonearm_core::home;
        let signed_in = self.client.signed_in();
        tonearm_core::liked_by::read_first(&self.client);
        let builder = std::sync::Mutex::new(home::Builder::default());
        home::fetch_each(&self.client, &|part| {
            let mut builder = builder.lock().unwrap();
            let mut taste = self.taste.lock().unwrap();
            builder.take(part, &mut taste);
            if !builder.done() {
                so_far.page(home_so_far(&builder, signed_in, &taste));
            }
        });
        let mut page = pages::page(&builder.into_inner().unwrap().page()?);
        page.shelves.retain(|s| !home::in_quick_access(&s.title));
        Ok(page)
    }

    /// True once after home brought new picks for Quick access, so it is
    /// read again.
    pub fn take_quick_access_change(&self) -> bool {
        quick_access::take_suggested_change()
    }

    /// Opens each pinned page again for its cover and title as they are now,
    /// as a pin's cover link can expire. Blocks on the network; once a
    /// start, after the first sync. True when a pin changed, so Home reads
    /// Quick access again and the change is synced.
    pub fn refresh_quick_access(&self) -> bool {
        quick_access::refresh(&self.client)
    }

    /// Whether an album, artist or playlist can be pinned to Quick access.
    pub fn can_pin(&self, item: Item) -> bool {
        quick_access::can_pin(&pages::core_item(&item))
    }

    pub fn is_pinned(&self, item: Item) -> bool {
        QuickAccess::load().contains(&pages::core_item(&item))
    }

    /// The folder a pin is in, if it is pinned and in one.
    pub fn pin_folder(&self, item: Item) -> Option<String> {
        QuickAccess::load().folder_of(&pages::core_item(&item)).map(str::to_string)
    }

    /// Quick access's folders, in the order they stand.
    pub fn pin_folders(&self) -> Vec<String> {
        QuickAccess::load().folder_names()
    }

    /// Pins into a folder (None: Quick access, in no folder), or moves the
    /// pin there. Says what it did, for a toast; the app syncs after.
    pub fn pin_to(&self, item: Item, folder: Option<String>) -> String {
        let core = pages::core_item(&item);
        let mut pins = QuickAccess::load();
        let moved = pins.contains(&core);
        pins.place(&core, folder.as_deref());
        QuickAccess::save(pins.serialize());
        let place = folder.as_deref().map(str::trim).filter(|f| !f.is_empty()).unwrap_or("Quick access");
        if moved {
            format!("Moved {} to {place}", item.title)
        } else {
            format!("Pinned {} to {place}", item.title)
        }
    }

    pub fn rename_pin_folder(&self, from: String, to: String) {
        let mut pins = QuickAccess::load();
        pins.rename_folder(&from, &to);
        QuickAccess::save(pins.serialize());
    }

    /// Takes a folder away; its pins stay in Quick access.
    pub fn remove_pin_folder(&self, name: String) {
        let mut pins = QuickAccess::load();
        pins.remove_folder(&name);
        QuickAccess::save(pins.serialize());
    }

    /// The pinned tile `from` (a pin or a folder, counted as
    /// `quick_access_tiles` lays them out) dragged to stand at tile `to`.
    pub fn move_pin_tile(&self, from: u32, to: u32) {
        let mut pins = QuickAccess::load();
        let mut rows = pin_tiles(&pins);
        if from as usize >= rows.len() {
            return;
        }
        let moving = rows.remove(from as usize);
        let before = rows.get(to as usize).and_then(|r| first_key(&pins, r));
        match moving {
            // Tiles are pins in no folder: it stays in none.
            quick_access::Row::Pin(i) => {
                let Some(key) = quick_access::key(&pins.items()[i]).map(str::to_string) else { return };
                pins.move_pin(&key, before.as_deref(), None);
            }
            quick_access::Row::Folder(name) => pins.move_folder(&name, before.as_deref()),
        }
        QuickAccess::save(pins.serialize());
    }

    /// The pinned tile `from` dropped onto the folder `folder`. Says what it
    /// did, for a toast; empty when nothing moved. The app syncs after.
    pub fn pin_tile_into(&self, from: u32, folder: String) -> String {
        let mut pins = QuickAccess::load();
        let Some(quick_access::Row::Pin(i)) = pin_tiles(&pins).get(from as usize).cloned() else {
            return String::new();
        };
        let item = pins.items()[i].clone();
        pins.place(&item, Some(&folder));
        QuickAccess::save(pins.serialize());
        format!("Moved {} to {folder}", item.title)
    }

    /// Pins an album, artist or playlist to Quick access, or unpins it,
    /// as the desktop's menu does. Says which, for a toast. The app syncs
    /// the settings after, so the pin reaches the account's other devices.
    pub fn toggle_pin(&self, item: Item) -> String {
        let core = pages::core_item(&item);
        let mut pins = QuickAccess::load();
        let added = pins.toggle(&core);
        QuickAccess::save(pins.serialize());
        if added {
            "Pinned to Quick access".into()
        } else {
            "Unpinned from Quick access".into()
        }
    }
}

/// The pinned tiles, in the order `quick_access_tiles` shows them: each
/// pin in no folder, and each folder, as rows of the pins.
fn pin_tiles(pins: &QuickAccess) -> Vec<quick_access::Row> {
    pins.rows()
        .into_iter()
        .filter(|row| match row {
            quick_access::Row::Pin(i) => history::key_of(&pins.items()[*i]).is_some(),
            quick_access::Row::Folder(name) => {
                pins.in_folder(name).first().is_some_and(|&i| history::key_of(&pins.items()[i]).is_some())
            }
        })
        .take(MOST)
        .collect()
}

/// The key of a row's pin, or of a folder's first pin.
fn first_key(pins: &QuickAccess, row: &quick_access::Row) -> Option<String> {
    let i = match row {
        quick_access::Row::Pin(i) => *i,
        quick_access::Row::Folder(name) => *pins.in_folder(name).first()?,
    };
    quick_access::key(&pins.items()[i]).map(str::to_string)
}

/// Home as far as it is here, less what fills Quick access.
fn home_so_far(builder: &tonearm_core::home::Builder, signed_in: bool, taste: &tonearm_core::history::History) -> pages::Page {
    let shelves = builder.so_far(signed_in, taste).into_iter().filter(|(shelf, _)| !tonearm_core::home::in_quick_access(&shelf.title));
    let shelves = shelves.map(|(shelf, blank)| pages::Shelf { blank, ..pages::shelf(&shelf) }).collect();
    let here = builder.home().and_then(|home| home.as_ref().ok()).map(pages::page);
    let page = here.unwrap_or_else(|| pages::page(&Default::default()));
    pages::Page { shelves, continuation: None, ..page }
}
