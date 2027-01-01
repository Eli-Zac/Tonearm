//! Collaborative playlists on the desktop: the New playlist dialog with
//! Collaborate, the Collaborate panel, invites from links, who may vote and
//! votes on songs. The calls are the core's (`tonearm_core::collab`); see
//! docs/collab-playlists.md.

use crate::innertube::model::{Header, Item, Page, Vote, VoteMine};
use crate::{on_ui, App, CollabMember, Place, Route, SongPerson, Target};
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
    /// The page header's listener avatars (a Blend), filled as they load.
    pub header_listeners: Rc<VecModel<Image>>,
    /// The people card's people, and which opening it is for.
    pub people: Rc<VecModel<SongPerson>>,
    pub people_generation: u64,
    /// Edit playlist: the playlist and what it was as the dialog opened,
    /// so Save sends only what changed.
    pub edit: Option<EditStart>,
}

/// A playlist as Edit playlist found it.
#[derive(Clone)]
pub struct EditStart {
    pub playlist_id: String,
    pub title: String,
    pub description: String,
    /// 0 public, 1 unlisted, 2 private; None when the page didn't say.
    pub privacy: Option<u8>,
    /// 1 everyone, 2 collaborators only, 3 no one; None without voting.
    pub vote: Option<u8>,
}

const PRIVACY_STATUS: [&str; 3] = ["PUBLIC", "UNLISTED", "PRIVATE"];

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
        if let (false, Some(Target::Page { generation, id })) = (item.added_by.is_empty(), target) {
            // Up to three faces, overlapping: who added it, or who a Blend
            // has it for.
            let urls: Vec<&String> = item.added_by.iter().take(3).collect();
            let faces: Vec<Image> = urls
                .iter()
                .enumerate()
                .map(|(index, url)| self.thumb(url, 22, Target::AddedBy { generation, id, index }).unwrap_or_default())
                .collect();
            data.has_added_by = true;
            data.added_by = faces.first().cloned().unwrap_or_default();
            data.faces = ModelRc::new(VecModel::from(faces));
        }
    }

    /// Whether the page's songs have a column for who added them, with
    /// `more` just come: other people's songs may only be further down.
    pub(crate) fn people_column(&self, more: &Page) {
        let shown = {
            let page = self.page.borrow();
            let Some(header) = page.header.as_ref() else { return };
            let items = page.items.iter().chain(more.shelves.iter().flat_map(|s| &s.items));
            collab::shows_adders(header.members.len(), header.listeners.len(), items.flat_map(|i| i.adders()))
        };
        let mut data = self.ui.get_header();
        if data.people != shown {
            data.people = shown;
            self.ui.set_header(data);
        }
    }

    /// The header's listener avatars (a Blend, a Taste match), as a model
    /// filled as they load.
    pub(crate) fn header_listeners(self: &Rc<Self>, generation: u64, urls: &[String]) -> ModelRc<Image> {
        let model: Rc<VecModel<Image>> = Rc::new(VecModel::from(vec![Image::default(); urls.len()]));
        self.collab.borrow_mut().header_listeners = model.clone();
        for (index, url) in urls.iter().enumerate() {
            // Sharp at any screen scale, drawn 17 px across.
            if let Some(image) = self.thumb(url, 64, Target::HeaderListener { generation, index }) {
                model.set_row_data(index, image);
            }
        }
        model.into()
    }

    /// A song's faces clicked: its people card, as Spotify's, with the
    /// cover, the song, and each person with what they did.
    pub(crate) fn show_song_people(self: &Rc<Self>, id: usize) {
        let Some(item) = self.page.borrow().items.get(id).cloned() else { return };
        if item.added_by.is_empty() {
            return;
        }
        let generation = {
            let mut ui = self.collab.borrow_mut();
            ui.people_generation += 1;
            ui.people_generation
        };
        let people: Vec<SongPerson> = item
            .added_by
            .iter()
            .enumerate()
            .map(|(index, url)| SongPerson {
                face: self.thumb(url, 104, Target::People { generation, index: Some(index) }).unwrap_or_default(),
                name: item.added_by_names.get(index).cloned().unwrap_or_default().into(),
                // Spotify says why for each ("Listened to this artist"); a
                // collaborative playlist's people added it.
                note: item
                    .added_by_notes
                    .get(index)
                    .filter(|n| !n.is_empty())
                    .map(String::as_str)
                    .unwrap_or("Added this song")
                    .into(),
            })
            .collect();
        let model = Rc::new(VecModel::from(people));
        self.collab.borrow_mut().people = model.clone();
        let cover = self.thumb(&item.thumb, 56, Target::People { generation, index: None });
        self.ui.set_people_cover(cover.unwrap_or_default());
        self.ui.set_people_title(item.title.as_str().into());
        let artists = item.artists.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ");
        let album = item.album.as_ref().map(|(name, _)| name.as_str()).unwrap_or_default();
        let line = [artists.as_str(), album].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" \u{2022} ");
        self.ui.set_people_line(line.into());
        self.ui.set_people_list(model.into());
        self.ui.set_people_open(true);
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
            Target::AddedBy { generation, id, index } => {
                let page = self.page.borrow();
                if page.generation == generation {
                    if let Some(Place::Row(row) | Place::Extra(row)) = page.places.get(id) {
                        if let Some(mut data) = page.rows.row_data(*row) {
                            // A new list of faces, not a change to the old one: a row
                            // on screen kept drawing grey circles until scrolled away.
                            let mut faces: Vec<Image> = data.item.faces.iter().collect();
                            if let Some(face) = faces.get_mut(index) {
                                *face = image.clone();
                            }
                            data.item.faces = ModelRc::new(VecModel::from(faces));
                            if index == 0 {
                                data.item.added_by = image;
                                data.item.has_added_by = true;
                            }
                            page.rows.set_row_data(*row, data);
                        }
                    }
                }
            }
            Target::HeaderListener { generation, index } => {
                if self.page.borrow().generation == generation {
                    let model = self.collab.borrow().header_listeners.clone();
                    if index < model.row_count() {
                        model.set_row_data(index, image);
                    }
                }
            }
            Target::People { generation, index } => {
                let ui = self.collab.borrow();
                if ui.people_generation == generation {
                    match index {
                        None => self.ui.set_people_cover(image),
                        Some(index) => {
                            if let Some(mut person) = ui.people.row_data(index) {
                                person.face = image;
                                ui.people.set_row_data(index, person);
                            }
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
        let with = self.collab.borrow().new_with.clone();
        let Some(doing) = self.begin("playlist-create") else { return };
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
            drop(doing);
            on_ui(move |app| match result {
                // A collaborative playlist opens, ready to invite people to,
                // as YouTube Music does.
                Ok(id) if collaborate => {
                    app.ui.set_np_open(false);
                    app.toast_icon(crate::ToastIcon::Playlist, format!("Made {title}"));
                    app.open(Route::Browse { id: format!("VL{id}"), params: None }, true);
                }
                Ok(_) => {
                    app.ui.set_np_open(false);
                    app.toast(match &with {
                        Some(song) => format!("Added {} to {title}", song.title),
                        None => format!("Made {title}"),
                    });
                    if app.on_library_page() {
                        app.reload_page();
                    }
                }
                Err(message) => app.toast_problem(message),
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
        // A private playlist can't be made collaborative, and its panel
        // doesn't say so: YouTube refuses the switch with HTTP 400.
        let private = self.page.borrow().header.as_ref().is_some_and(|h| h.privacy == Some(2));
        ui.set_collab_private(private && !panel.collaborate.on);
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
            Some(link) if crate::party::copy_text(&link) => self.toast_icon(crate::ToastIcon::Link, "Invite link copied".to_string()),
            Some(_) => self.toast_problem("Couldn't copy the invite link".to_string()),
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
        self.forget_open_page();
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

    // ----------------------------------------------------- edit playlist

    /// Opens Edit playlist, filled from the page's header: the title,
    /// description and visibility, voting on a collaborative playlist, and
    /// Collaborate when the playlist offers it.
    pub(crate) fn edit_playlist_show(self: &Rc<Self>) {
        let Some(header) = self.page.borrow().header.clone() else { return };
        self.edit_playlist_with(header);
    }

    /// Edit playlist for a playlist in a list, by its browse id: its page
    /// loads first, for what the dialog starts from. One that turns out not
    /// to be the user's own says so.
    pub(crate) fn edit_playlist_of(self: &Rc<Self>, browse_id: String) {
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.browse(&browse_id, None);
            on_ui(move |app| match result.map(|page| page.header) {
                Ok(Some(header)) if header.editable && header.playlist_id.is_some() => {
                    crate::menu::remember_own(&browse_id);
                    app.edit_playlist_with(header);
                }
                Ok(_) => app.toast_problem("Only playlists you made can be edited"),
                Err(message) => app.toast_problem(message),
            });
        });
    }

    fn edit_playlist_with(self: &Rc<Self>, header: Header) {
        let Some(playlist_id) = header.playlist_id.clone() else { return };
        self.ui.set_ep_title(header.title.as_str().into());
        self.ui.set_ep_description(header.about.as_str().into());
        self.ui.set_ep_privacy(header.privacy.unwrap_or(0) as i32);
        self.ui.set_ep_spotify(tonearm_core::spotify::playlist_id_of(&playlist_id).is_some());
        // A collaborative playlist shows its members in place of the
        // owner's name. YouTube sends a voting choice for any playlist of
        // the user's, but voting means something only on a collaborative
        // one, which can't be made private.
        let collaborative = !header.members.is_empty();
        let vote = header.vote_permission.filter(|_| collaborative);
        self.ui.set_ep_collaborative(collaborative);
        self.ui.set_ep_vote(vote.map_or(-1, |v| v as i32 - 1));
        self.ui.set_ep_can_collaborate(header.collaboration_settings);
        self.collab.borrow_mut().edit = Some(EditStart {
            playlist_id,
            title: header.title.clone(),
            description: header.about.clone(),
            privacy: header.privacy,
            vote,
        });
        self.ui.set_ep_open(true);
    }

    /// Edit playlist's Save: `privacy` 0 public, 1 unlisted, 2 private;
    /// `vote` 0 everyone, 1 collaborators only, 2 no one, -1 none.
    pub(crate) fn edit_playlist_save(self: &Rc<Self>, title: String, description: String, privacy: i32, vote: i32) {
        let Some(start) = self.collab.borrow().edit.clone() else { return };
        let title = title.trim().to_string();
        if title.is_empty() {
            return;
        }
        let description = description.trim().to_string();
        let new_title = (title != start.title).then_some(title.clone());
        let new_description = (description != start.description).then_some(description);
        let privacy = privacy.clamp(0, 2) as u8;
        let spotify = tonearm_core::spotify::playlist_id_of(&start.playlist_id).is_some();
        let new_privacy = (!spotify && Some(privacy) != start.privacy).then(|| PRIVACY_STATUS[privacy as usize]);
        let vote = (vote >= 0).then(|| vote as u8 + 1);
        let new_vote = vote.filter(|v| Some(*v) != start.vote);
        if new_title.is_none() && new_description.is_none() && new_privacy.is_none() && new_vote.is_none() {
            return self.ui.set_ep_open(false);
        }
        let Some(doing) = self.begin("playlist-save") else { return };
        let client = self.client.clone();
        self.api.run(move || {
            let result = client
                .edit_playlist_details(&start.playlist_id, new_title.as_deref(), new_description.as_deref(), new_privacy)
                .and_then(|()| match new_vote {
                    Some(v) => client.set_vote_permission(&start.playlist_id, v),
                    None => Ok(()),
                });
            drop(doing);
            on_ui(move |app| match result {
                Ok(()) => {
                    app.ui.set_ep_open(false);
                    app.toast_icon(crate::ToastIcon::Done, format!("Saved {title}"));
                    app.reload_page();
                }
                Err(message) => app.toast_problem(message),
            });
        });
    }

    /// Edit playlist's Delete: asks first, as before.
    pub(crate) fn edit_playlist_delete(self: &Rc<Self>) {
        let Some(start) = self.collab.borrow_mut().edit.take() else { return };
        self.ask_delete_playlist(start.playlist_id, start.title);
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
                Err(message) => app.toast_problem(message),
            });
        });
    }

    fn show_invite(self: &Rc<Self>, invite: Invite) {
        let ui = &self.ui;
        ui.set_invite_headline(invite.headline.as_str().into());
        ui.set_invite_message(invite.message.as_str().into());
        ui.set_invite_join_label(invite.join_label.as_str().into());
        ui.set_invite_decline_label(invite.decline_label.as_str().into());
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
        let Some(doing) = self.begin("collab-join") else { return };
        let client = self.client.clone();
        self.api.run(move || {
            let result = client.run(&command);
            on_ui(move |app| {
                drop(doing);
                match result {
                    Ok(ran) if ran.needs_channel => app.toast(
                        "Joining needs a YouTube channel. Make one on youtube.com, then open the link again.".to_string(),
                    ),
                    Ok(_) => {
                        app.ui.set_invite_open(false);
                        app.open(Route::Browse { id: invite.browse_id.clone(), params: invite.browse_params.clone() }, true);
                    }
                    Err(message) => app.toast_problem(message),
                }
            });
        });
    }
}

/// Whether search text is an invite link to open rather than search for.
pub fn is_invite(text: &str) -> bool {
    collab::is_invite_link(text)
}
