//! The graphics card the better voice model runs on, by Windows' list of them.

use crate::onnx;
use ort::session::Session;
use std::path::Path;
use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::*;

/// The graphics memory it takes, with a little to spare.
const TAKES: u64 = 4 << 30;
/// The memory a card has to have, for Windows and its apps to have some too.
const NEEDS_MEMORY: usize = 5 << 30;
/// This much of it in the computer's own memory instead is the model, put out
/// by a game. There it crawls, and Windows doesn't bring it back.
const SPILLED: u64 = 1 << 30;

/// The graphics card with the most memory.
pub(super) struct Card {
    /// Its place in Windows' list.
    number: i32,
    pub(super) name: String,
    adapter: IDXGIAdapter3,
}

impl Card {
    /// An error when none has enough.
    pub(super) fn best() -> Result<Card, String> {
        // SAFETY: plain queries of Windows' list of cards.
        let cards = unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().map_err(|e| e.message())?;
            (0..).map_while(|i| factory.EnumAdapters1(i).ok()).collect::<Vec<_>>()
        };
        let described = cards.iter().enumerate().filter_map(|(i, card)| Some((i, card, unsafe { card.GetDesc1() }.ok()?)));
        let most = described.max_by_key(|(_, _, about)| about.DedicatedVideoMemory).filter(|(_, _, about)| about.DedicatedVideoMemory >= NEEDS_MEMORY);
        let (number, card, about) = most.ok_or("this needs a graphics card with 6 GB of its own memory")?;
        Ok(Card {
            number: number as i32,
            name: String::from_utf16_lossy(&about.Description).trim_end_matches('\0').to_string(),
            adapter: card.cast().map_err(|e| e.message())?,
        })
    }

    /// What Windows lets this app have of the card's memory (or, for the
    /// other kind, of the computer's own), and what it has.
    fn memory(&self, kind: DXGI_MEMORY_SEGMENT_GROUP) -> DXGI_QUERY_VIDEO_MEMORY_INFO {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: a plain query. One that fails leaves zeroes.
        let _ = unsafe { self.adapter.QueryVideoMemoryInfo(0, kind, &mut info) };
        info
    }

    pub(super) fn session(&self, model: &Path) -> Result<Session, String> {
        onnx::session_on_card(model, self.number).map_err(|e| e.to_string())
    }

    pub(super) fn has_room(&self) -> bool {
        let info = self.memory(DXGI_MEMORY_SEGMENT_GROUP_LOCAL);
        info.Budget == 0 || info.Budget >= TAKES
    }

    pub(super) fn spilled(&self) -> bool {
        self.memory(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL).CurrentUsage > SPILLED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card's memory: what this app may have, and has.
    #[test]
    #[ignore]
    fn probe_memory() {
        let card = Card::best().unwrap();
        for kind in [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL] {
            let info = card.memory(kind);
            println!("{}: {} MB allowed, {} MB used, room {}", card.name, info.Budget >> 20, info.CurrentUsage >> 20, card.has_room());
        }
    }
}
