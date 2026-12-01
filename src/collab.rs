//! Collaborative playlists on the desktop: the New playlist dialog with
//! Collaborate, the Collaborate panel, invites from links, who may vote and
//! votes on songs. The calls are the core's (`tonearm_core::collab`); see
//! docs/collab-playlists.md.

use crate::innertube::model::{Item, Vote, VoteMine};
use crate::{on_ui, App, CollabMember, Place, Route, Target};
use slint::{Image, Model, ModelRc, SharedString, VecModel};
use std::rc::Rc;
use tonearm_core::collab::{self, Invite, Panel, Privacy};

/// What the window shows of collaboration now.
#[derive(Default)]
pub struct CollabUi {
    /// Bumped each time the panel opens, so a late answer is dropped.
    pub generation: u64,
    pub playlist_id: String,
    pub panel: Option<Panel>,
    pub members: Rc<VecModel<CollabMember>>,
    pub invite: Option<Invite>,
    /// The song a New playlist made from a song's menu starts with.
    pub new_with: Option<Item>,
    /// The page header's member avatars, filled as they load.
    pub header_members: Rc<VecModel<Image>>,
}

/// The vote numbers the window shows for a song: can vote, votes, mine.
fn vote_fields(vote: Option<&Vote>) -> (bool, i32, i32) {
    match vote {
        Some(v) => (
            true,
            v.votes as i32,
            match v.mine {
                VoteMine::None => 0,
                VoteMine::Up => 1,
                VoteMine::Down => 2,
            },
        ),
        None => (false, 0, 0),
    }
}

impl App {
    /// Fills a row's collaborative parts: who added it, and its vote.
    pub(crate) fn collab_row(self: &Rc<Self>, data: &mut crate::ItemData, item: &Item, target: Option<Target>) {
        let (can_vote, votes, mine) = vote_fields(item.vote.as_ref());
        data.can_vote = can_vote;
        data.votes = votes;
        data.vote_mine = mine;
        if let (Some(url), Some(Target::Page { generation, id })) = (item.added_by.first(), target) {
            let image = self.thumb(url, 22, Target::AddedBy { generation, id });
            data.has_added_by = true;
            data.added_by = image.unwrap_or_default();
        }
    }

    /// The header's member avatars, as a model filled as they load.
    pub(crate) fn header_members(self: &Rc<Self>, generation: u64, urls: &[String]) -> ModelRc<Image> {
        let model: Rc<VecModel<Image>> = Rc::new(VecModel::from(vec![Image::default(); urls.len()]));
        self.collab.borrow_mut().header_members = model.clone();
        for (index, url) in urls.iter().enumerate() {
            if let Some(image) = self.thumb(url, 26, Target::HeaderMember { generation, index }) {
                model.set_row_data(index, image);
            }
        }
        model.into()
    }

    /// Places an image a collaborative target waited for. False when the
    /// target is not one of these.
    pub(crate) fn place_collab_thumb(&self, target: &Target, image: Image) -> bool {
        match *target {
            Target::AddedBy { generation, id } => {
                let page = self.page.borrow();
                if page.generation == generation {
                    if let Some(Place::Row(row) | Place::Extra(row)) = page.places.get(id) {
                        if let Some(mut data) = page.rows.row_data(*row) {
                            data.item.added_by = image;
                            data.item.has_added_by = true;
                            page.rows.set_row_data(*row, data);
                        }
                    }
                }
            }
            Target::HeaderMember { generation, index } => {
                if self.page.borrow().generation == generation {
                    let model = self.collab.borrow().header_members.clone();
                    if index < model.row_count() {
                        model.set_row_data(index, image);
                    }
                }
            }
            Target::CollabMember { generation, index } => {
                let ui = self.collab.borrow();
                if ui.generation == generation {
                    if let Some(mut member) = ui.members.row_data(index) {
                        member.avatar = image;
                        member.has_avatar = true;
                        ui.members.set_row_data(index, member);
                    }
                }
            }
            Target::Invite => {
                self.ui.set_invite_avatar(image);
                self.ui.set_invite_has_avatar(true);
            }
            _ => return false,
        }
        true
    }

    // ------------------------------------------------------ new playlist

    /// New playlist, as YouTube Music asks: `collaborative` turns
    /// Collaborate on from the start, as Library's New > Collaborative
    /// playlist does. `with` is the song it starts with, from a menu.
    pub(crate) fn ask_new_playlist_dialog(&self, with: Option<Item>, collaborative: bool) {
        self.collab.borrow_mut().new_with = with;
        self.ui.set_np_title("".into());
        self.ui.set_np_privacy(0);
        self.ui.set_np_collab(collaborative);
        self.ui.set_np_open(true);
    }

    /// The New playlist dialog's Create.
    pub(crate) fn create_new_playlist(self: &Rc<Self>, title: String, privacy: i32, collaborate: bool) {
        let title = title.trim().to_string();
        if title.is_empty() {
            return;
        }
        let privacy = match privacy {
            1 => Privacy::Unlisted,
            2 => Privacy::Private,
            _ => Privacy::Public,
        };
        let with = self.collab.borrow_mut().new_with.take();
        let client = self.client.clone();
        self.api.run(move || {
            let songs: Vec<String> = with.iter().filter_map(|i| i.video_id.clone()).collect();
            let result = if collaborate {
                client.create_collaborative(&title, privacy).and_then(|id| {
                    for song in &songs {
                        client.add_to_playlist(&id, song)?;
                    }
                    Ok(id)
                })
            } else {
                let status = match privacy {
                    Privacy::Public => "PUBLIC",
                    Privacy::Unlisted => "UNLISTED",
                    Privacy::Private => "PRIVATE",
                };
                client.create_seen_by(&title, "", status, &songs)
            };
            on_ui(move |app| match result {
                // A collaborative playlist opens, ready to invite people to,
                // as YouTube Music does.
                Ok(id) if collaborate => {
                    app.toast(format!("Made {title}"));
                    app.open(Route::Browse { id: format!("VL{id}"), params: None }, true);
                }
                Ok(_) => {
                    app.toast(match &with {
                        Some(song) => format!("Added {} to {title}", song.title),
                        None => format!("Made {title}"),
                    });
                    if app.on_library_page() {
                        app.reload_page();
                    }
                }
                Err(message) => app.toast(message),
            });
        });
    }

    // --------------------------------------------------- collaborate panel

    /// The playlist the page shows, for its Collaborate panel.
    fn page_playlist_id(&self) -> Option<String> {
        let header = self.page.borrow().header.as_ref().and_then(|h| h.playlist_id.clone());
        header.or_else(|| match self.history.borrow().last() {
            Some(Route::Browse { id, .. }) => id.strip_prefix("VL").map(str::to_string),
            _ => None,
        })
    }

    /// Opens the page's playlist's Collaborate panel.
    pub(crate) fn collab_show(self: &Rc<Self>) {
        let Some(playlist_id) = self.page_playlist_id() else { return };
        let generation = {
            let mut ui = self.collab.borrow_mut();
            ui.generation += 1;
            ui.playlist_id = playlist_id;
            ui.panel = None;
            ui.generation
        };
        self.ui.set_collab_loading(true);
        self.ui.set_collab_open(true);
        self.collab_load(generation);
    }

    fn collab_load(self: &Rc<Self>, generation: u64) {
        let playlist_id = self.collab.borrow().playlist_id.clone();
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.collab_panel(&playlist_id);
            on_ui(move |app| {
                if app.collab.borrow().generation != generation {
                    return;
                }
                match result {
                    Ok(panel) => app.collab_fill(generation, panel),
                    Err(message) => {
                        app.ui.set_collab_open(false);
                        app.toast(message);
                    }
                }
            });
        });
    }

    fn collab_fill(self: &Rc<Self>, generation: u64, panel: Panel) {
        let ui = &self.ui;
        ui.set_collab_collaborate(panel.collaborate.on);
        ui.set_collab_collaborate_line(panel.collaborate.line.as_str().into());
        ui.set_collab_allow_new(panel.allow_new.on);
        ui.set_collab_allow_new_line(panel.allow_new.line.as_str().into());
        ui.set_collab_has_link(panel.invite_link.is_some());
        let members: Vec<CollabMember> = panel
            .members
            .iter()
            .map(|m| CollabMember {
                name: m.name.as_str().into(),
                role: m.role.as_str().into(),
                avatar: Image::default(),
                has_avatar: false,
                actions: ModelRc::new(VecModel::from(
                    m.actions.iter().map(|a| SharedString::from(a.title.as_str())).collect::<Vec<_>>(),
                )),
            })
            .collect();
        let model = Rc::new(VecModel::from(members));
        ui.set_collab_members(model.clone().into());
        {
            let mut state = self.collab.borrow_mut();
            state.members = model;
            state.panel = Some(panel.clone());
        }
        for (index, member) in panel.members.iter().enumerate() {
            if let Some(image) = self.thumb(&member.avatar, 40, Target::CollabMember { generation, index }) {
                self.place_collab_thumb(&Target::CollabMember { generation, index }, image);
            }
        }
        ui.set_collab_loading(false);
    }

    /// A switch on the panel: 0 Collaborate, 1 Allow new collaborators.
    /// Turning Collaborate off asks first, as YouTube Music does.
    pub(crate) fn collab_switch(self: &Rc<Self>, which: i32, on: bool) {
        let panel = self.collab.borrow().panel.clone();
        let Some(panel) = panel else { return };
        if which == 0 && !on {
            if let Some(confirm) = &panel.turn_off {
                self.ui.set_collab_confirm_title(confirm.title.as_str().into());
                self.ui.set_collab_confirm_text(confirm.text.as_str().into());
                self.ui.set_collab_confirm_button(confirm.button.as_str().into());
                self.ui.set_collab_confirm_open(true);
                return;
            }
        }
        let switch = if which == 0 { &panel.collaborate } else { &panel.allow_new };
        let command = if on { switch.on_command.clone() } else { switch.off_command.clone() };
        if let Some(command) = command {
            self.collab_run(command);
        }
    }

    /// "Turn off" on the question before Collaborate goes off.
    pub(crate) fn collab_turn_off(self: &Rc<Self>) {
        let command = self.collab.borrow().panel.as_ref().and_then(|p| p.turn_off.as_ref()).map(|c| c.command.clone());
        if let Some(command) = command {
            self.collab_run(command);
        }
    }

    /// Runs one of the panel's commands, then shows the panel as it now is
    /// and the page with it.
    fn collab_run(self: &Rc<Self>, command: serde_json::Value) {
        let generation = self.collab.borrow().generation;
        let client = self.client.clone();
        self.ui.set_collab_loading(true);
        self.api.run(move || {
            let result = client.run(&command);
            on_ui(move |app| {
                if let Err(message) = result {
                    app.toast(message);
                }
                if app.collab.borrow().generation == generation && app.ui.get_collab_open() {
                    app.collab_load(generation);
                }
                app.reload_page();
            });
        });
    }

    /// Copy invite link.
    pub(crate) fn collab_invite(self: &Rc<Self>) {
        let link = self.collab.borrow().panel.as_ref().and_then(|p| p.invite_link.clone());
        match link {
            Some(link) if crate::party::copy_text(&link) => self.toast("Invite link copied".to_string()),
            Some(_) => self.toast("Couldn't copy the invite link".to_string()),
            None => {}
        }
    }

    pub(crate) fn collab_member_channel(self: &Rc<Self>, index: usize) {
        let channel = self.collab.borrow().panel.as_ref().and_then(|p| p.members.get(index)).and_then(|m| m.channel_id.clone());
        if let Some(id) = channel {
            self.ui.set_collab_open(false);
            self.open(Route::Browse { id, params: None }, true);
        }
    }

    pub(crate) fn collab_member_action(self: &Rc<Self>, index: usize, action: usize) {
        let command = self
            .collab
            .borrow()
            .panel
            .as_ref()
            .and_then(|p| p.members.get(index))
            .and_then(|m| m.actions.get(action))
            .map(|a| a.command.clone());
        if let Some(command) = command {
            self.collab_run(command);
        }
    }

    // ----------------------------------------------------------- voting

    /// Up (`up` true) or down on the page's song `id`: shown at once, then
    /// sent; put back if YouTube Music says no.
    pub(crate) fn vote_on(self: &Rc<Self>, id: usize, up: bool) {
        let vote = self.page.borrow().items.get(id).and_then(|i| i.vote.clone());
        let Some(vote) = vote else { return };
        let shown = vote.pressed(up);
        self.show_vote(id, &shown);
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.vote(&vote, up);
            on_ui(move |app| match result {
                Ok(_) => {}
                Err(message) => {
                    app.show_vote(id, &vote);
                    app.toast(message);
                }
            })
        });
    }

    fn show_vote(&self, id: usize, vote: &Vote) {
        let mut page = self.page.borrow_mut();
        if let Some(item) = page.items.get_mut(id) {
            item.vote = Some(vote.clone());
        }
        let row = match page.places.get(id) {
            Some(Place::Row(row) | Place::Extra(row)) => Some(*row),
            _ => None,
        };
        if let Some(row) = row {
            if let Some(mut data) = page.rows.row_data(row) {
                let (can, votes, mine) = vote_fields(Some(vote));
                data.item.can_vote = can;
                data.item.votes = votes;
                data.item.vote_mine = mine;
                page.rows.set_row_data(row, data);
            }
        }
    }

    /// Who may vote on the page's playlist: 1 everyone, 2 collaborators
    /// only, 3 no one.
    pub(crate) fn set_vote_permission(self: &Rc<Self>, permission: u8) {
        let Some(playlist_id) = self.page_playlist_id() else { return };
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.set_vote_permission(&playlist_id, permission);
            on_ui(move |app| match result {
                Ok(()) => {
                    let name = collab::VOTE_CHOICES.iter().find(|c| c.0 == permission).map_or("", |c| c.1);
                    app.toast(format!("Voting: {name}"));
                    app.reload_page();
                }
                Err(message) => app.toast(message),
            });
        });
    }

    // ---------------------------------------------------------- invites

    /// An invite link (pasted in search, say): its invite, or the playlist
    /// when there is nothing to join.
    pub(crate) fn open_invite_link(self: &Rc<Self>, link: String) {
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.open_invite(&link);
            on_ui(move |app| match result {
                Ok((Some(invite), _, _)) => app.show_invite(invite),
                Ok((None, id, params)) => app.open(Route::Browse { id, params }, true),
                Err(message) => app.toast(message),
            });
        });
    }

    fn show_invite(self: &Rc<Self>, invite: Invite) {
        let ui = &self.ui;
        ui.set_invite_headline(invite.headline.as_str().into());
        ui.set_invite_message(invite.message.as_str().into());
        ui.set_invite_join_label(invite.join_label.as_str().into());
        ui.set_invite_decline_label(invite.decline_label.as_str().into());
        ui.set_invite_busy(false);
        ui.set_invite_has_avatar(false);
        if let Some(url) = invite.avatars.first() {
            if let Some(image) = self.thumb(url, 56, Target::Invite) {
                self.place_collab_thumb(&Target::Invite, image);
            }
        }
        self.collab.borrow_mut().invite = Some(invite);
        ui.set_invite_open(true);
    }

    /// Join on an invite: the server's own Join, then the playlist.
    pub(crate) fn invite_join(self: &Rc<Self>) {
        let invite = self.collab.borrow().invite.clone();
        let Some(invite) = invite else { return };
        let Some(command) = invite.join.clone() else { return };
        self.ui.set_invite_busy(true);
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.run(&command);
            on_ui(move |app| {
                app.ui.set_invite_busy(false);
                match result {
                    Ok(ran) if ran.needs_channel => app.toast(
                        "Joining needs a YouTube channel. Make one on youtube.com, then open the link again.".to_string(),
                    ),
                    Ok(_) => {
                        app.ui.set_invite_open(false);
                        app.open(Route::Browse { id: invite.browse_id.clone(), params: invite.browse_params.clone() }, true);
                    }
                    Err(message) => app.toast(message),
                }
            });
        });
    }
}

/// Whether search text is an invite link to open rather than search for.
pub fn is_invite(text: &str) -> bool {
    collab::is_invite_link(text)
}
