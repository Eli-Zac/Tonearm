//! Quick access on the phone: the shortcuts at the top of Home, laid out as
//! the desktop's: first a page of what you play most lately, then the pins.
//! Those are the desktop's, kept in the core's `quick_access` file and
//! synced through the Tonearm account.

use std::collections::HashSet;

use tonearm_core::quick_access::{self, QuickAccess};

use crate::pages::{self, Item};
use crate::Tonearm;

/// The grid is pages of eight, two by four, and holds this many.
const MOST: usize = 32;
/// Tiles on a page.
const PAGE: usize = 8;

/// One tile of Quick access.
#[derive(uniffi::Record)]
pub struct QuickTile {
    /// What a tap opens; for a folder, its first pin.
    pub item: Item,
    /// Pinned to Quick access, so its tile shows the pin.
    pub pinned: bool,
    /// Among the pins, in the order they were put: it can be dragged.
    pub placed: bool,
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
    /// Quick access on Home: a page of what you play most lately, pinned or
    /// not (`quick_access::picks`), then the pins not on it, in their order.
    /// Empty when there is nothing yet.
    pub fn quick_access_tiles(&self) -> Vec<QuickTile> {
        let pins = QuickAccess::load();
        let picks = quick_access::picks(&pins, &self.taste.lock().unwrap(), &quick_access::suggested(), PAGE);
        let picked: HashSet<String> = picks.iter().filter_map(quick_access::name_of).collect();
        let left = |i: &usize| quick_access::name_of(&pins.items()[*i]).is_some_and(|name| !picked.contains(&name));
        let first = picks.iter().map(|pick| QuickTile { item: pages::item(pick), pinned: pins.contains(pick), placed: false, folder: None });
        let placed = pins.rows().into_iter().filter_map(|row| {
            let (item, folder) = match row {
                quick_access::Row::Pin(i) => (left(&i).then_some(i)?, None),
                // Whole, while it holds anything that isn't up already.
                quick_access::Row::Folder(name) => {
                    let inside = pins.in_folder(&name);
                    let item = inside.iter().find(|i| left(i)).copied()?;
                    (item, Some(QuickFolder { name, items: inside.iter().map(|&i| pages::item(&pins.items()[i])).collect() }))
                }
            };
            Some(QuickTile { item: pages::item(&pins.items()[item]), pinned: true, placed: true, folder })
        });
        first.chain(placed).take(MOST).collect()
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

    /// A placed tile (a pin or a folder) dragged to stand before another,
    /// or last.
    pub fn move_pin_tile(&self, moving: QuickTile, before: Option<QuickTile>) {
        let mut pins = QuickAccess::load();
        let before = before.and_then(|tile| match tile.folder {
            // It stands where its first pin is.
            Some(folder) => pins.in_folder(&folder.name).first().and_then(|&i| quick_access::key(&pins.items()[i])).map(str::to_string),
            None => quick_access::key(&pages::core_item(&tile.item)).map(str::to_string),
        });
        match moving.folder {
            Some(folder) => pins.move_folder(&folder.name, before.as_deref()),
            // Tiles are pins in no folder: it stays in none.
            None => {
                let item = pages::core_item(&moving.item);
                let Some(key) = quick_access::key(&item) else { return };
                pins.move_pin(key, before.as_deref(), None);
            }
        }
        QuickAccess::save(pins.serialize());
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

/// Home as far as it is here, less what fills Quick access.
fn home_so_far(builder: &tonearm_core::home::Builder, signed_in: bool, taste: &tonearm_core::history::History) -> pages::Page {
    let shelves = builder.so_far(signed_in, taste).into_iter().filter(|(shelf, _)| !tonearm_core::home::in_quick_access(&shelf.title));
    let shelves = shelves.map(|(shelf, blank)| pages::Shelf { blank, ..pages::shelf(&shelf) }).collect();
    let here = builder.home().and_then(|home| home.as_ref().ok()).map(pages::page);
    let page = here.unwrap_or_else(|| pages::page(&Default::default()));
    pages::Page { shelves, continuation: None, ..page }
}
