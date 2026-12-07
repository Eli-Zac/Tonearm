//! Collaborative playlists on the phone, as on the desktop: making one, the
//! Collaborate sheet (the two switches, the invite link, the members),
//! invites from links, who may vote and votes on songs. The calls are the
//! core's (`tonearm_core::collab`); see docs/collab-playlists.md.
//!
//! The server's commands behind the sheet's switches, a member's menu and
//! an invite's Join stay here, so Kotlin only names which to run.

use crate::{PlaylistPrivacy, Tonearm, TonearmError};
use std::sync::Mutex;
use tonearm_core::collab::{self, Invite, Panel, Privacy};
use tonearm_core::innertube::model;

/// A song's vote on a collaborative playlist: its count, how this user
/// voted, and the tokens that cast or take back each vote.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct SongVote {
    pub votes: i64,
    pub mine: VoteMine,
    pub up: String,
    pub up_undo: String,
    pub down: String,
    pub down_undo: String,
}

#[derive(uniffi::Enum, Clone, Copy, PartialEq, Debug)]
pub enum VoteMine {
    None,
    Up,
    Down,
}

pub fn song_vote(v: &model::Vote) -> SongVote {
    SongVote {
        votes: v.votes,
        mine: match v.mine {
            model::VoteMine::None => VoteMine::None,
            model::VoteMine::Up => VoteMine::Up,
            model::VoteMine::Down => VoteMine::Down,
        },
        up: v.up.clone(),
        up_undo: v.up_undo.clone(),
        down: v.down.clone(),
        down_undo: v.down_undo.clone(),
    }
}

fn core_vote(v: &SongVote) -> model::Vote {
    model::Vote {
        votes: v.votes,
        mine: match v.mine {
            VoteMine::None => model::VoteMine::None,
            VoteMine::Up => model::VoteMine::Up,
            VoteMine::Down => model::VoteMine::Down,
        },
        up: v.up.clone(),
        up_undo: v.up_undo.clone(),
        down: v.down.clone(),
        down_undo: v.down_undo.clone(),
    }
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct CollabSwitch {
    pub title: String,
    pub line: String,
    pub on: bool,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct CollabMember {
    pub name: String,
    /// "Owner", or what the server says under the name.
    pub role: String,
    pub avatar: String,
    pub channel_id: Option<String>,
    /// What the member's menu offers besides View channel, such as Remove.
    pub actions: Vec<String>,
}

/// The question asked before Collaborate is turned off.
#[derive(uniffi::Record, Clone, Debug)]
pub struct CollabConfirm {
    pub title: String,
    pub text: String,
    pub button: String,
}

/// The Collaborate sheet of a playlist the user owns.
#[derive(uniffi::Record, Clone, Debug)]
pub struct CollabPanel {
    pub playlist_id: String,
    pub collaborate: CollabSwitch,
    pub allow_new: CollabSwitch,
    pub turn_off: Option<CollabConfirm>,
    pub invite_link: Option<String>,
    pub members: Vec<CollabMember>,
}

/// What opening an invite link shows.
#[derive(uniffi::Record, Clone, Debug)]
pub struct CollabInvite {
    /// "Collaborate on <title>".
    pub headline: String,
    /// "You are invited to collaborate on a playlist with <owner>."
    pub message: String,
    pub avatar: Option<String>,
    pub join_label: String,
    pub decline_label: String,
    pub can_join: bool,
}

/// What an invite link opened: the invite, or None when the playlist simply
/// opens; and the playlist's page either way.
#[derive(uniffi::Record, Clone, Debug)]
pub struct InviteOpened {
    pub invite: Option<CollabInvite>,
    pub browse_id: String,
    pub params: Option<String>,
}

/// One of the voting choices, as the playlist's edit page offers them.
#[derive(uniffi::Record, Clone, Debug)]
pub struct VoteChoice {
    pub value: u8,
    pub name: String,
    pub line: String,
}

/// The panel and invite last shown, with the server's commands.
static PANEL: Mutex<Option<Panel>> = Mutex::new(None);
static INVITE: Mutex<Option<Invite>> = Mutex::new(None);

fn https(url: &str) -> String {
    if url.starts_with("//") {
        format!("https:{url}")
    } else {
        url.to_string()
    }
}

fn panel(p: &Panel) -> CollabPanel {
    let switch = |s: &collab::Switch| CollabSwitch { title: s.title.clone(), line: s.line.clone(), on: s.on };
    CollabPanel {
        playlist_id: p.playlist_id.clone(),
        collaborate: switch(&p.collaborate),
        allow_new: switch(&p.allow_new),
        turn_off: p.turn_off.as_ref().map(|c| CollabConfirm {
            title: c.title.clone(),
            text: c.text.clone(),
            button: c.button.clone(),
        }),
        invite_link: p.invite_link.clone(),
        members: p
            .members
            .iter()
            .map(|m| CollabMember {
                name: m.name.clone(),
                role: m.role.clone(),
                avatar: https(&m.avatar),
                channel_id: m.channel_id.clone(),
                actions: m.actions.iter().map(|a| a.title.clone()).collect(),
            })
            .collect(),
    }
}

/// Whether text (pasted in search, or a link the phone opened) is an invite
/// to a collaborative playlist.
#[uniffi::export]
pub fn is_invite_link(text: String) -> bool {
    collab::is_invite_link(&text)
}

/// Who may vote, in the edit page's order.
#[uniffi::export]
pub fn vote_choices() -> Vec<VoteChoice> {
    collab::VOTE_CHOICES
        .iter()
        .map(|(value, name, line)| VoteChoice { value: *value, name: name.to_string(), line: line.to_string() })
        .collect()
}

/// Why Collaborate refuses a private playlist, in YouTube Music's words.
#[uniffi::export]
pub fn private_refused() -> String {
    collab::PRIVATE_REFUSED.to_string()
}

#[uniffi::export]
impl Tonearm {
    /// Makes a collaborative playlist and gives its id. Never private.
    /// Blocks on the network.
    pub fn create_collaborative(&self, name: String, privacy: PlaylistPrivacy) -> Result<String, TonearmError> {
        let privacy = match privacy {
            PlaylistPrivacy::Public => Privacy::Public,
            PlaylistPrivacy::Unlisted => Privacy::Unlisted,
            PlaylistPrivacy::Private => Privacy::Private,
        };
        Ok(self.client.create_collaborative(&name, privacy)?)
    }

    /// The Collaborate sheet of one of the user's playlists. Blocks.
    pub fn collab_panel(&self, playlist_id: String) -> Result<CollabPanel, TonearmError> {
        let found = self.client.collab_panel(&playlist_id)?;
        let shown = panel(&found);
        *PANEL.lock().unwrap() = Some(found);
        Ok(shown)
    }

    /// A switch on the sheet: 0 Collaborate, 1 Allow new collaborators.
    /// The app asks first before Collaborate goes off (`turn_off`), and
    /// sends that through `collab_turn_off`. Gives the sheet as it now is.
    pub fn collab_switch(&self, which: u32, on: bool) -> Result<CollabPanel, TonearmError> {
        let command = {
            let held = PANEL.lock().unwrap();
            let p = held.as_ref().ok_or("The Collaborate settings aren't open".to_string())?;
            let switch = if which == 0 { &p.collaborate } else { &p.allow_new };
            let command = if on { &switch.on_command } else { &switch.off_command };
            (command.clone(), p.playlist_id.clone())
        };
        self.collab_run(command)
    }

    /// The turn-off question's button.
    pub fn collab_turn_off(&self) -> Result<CollabPanel, TonearmError> {
        let command = {
            let held = PANEL.lock().unwrap();
            let p = held.as_ref().ok_or("The Collaborate settings aren't open".to_string())?;
            (p.turn_off.as_ref().map(|c| c.command.clone()), p.playlist_id.clone())
        };
        self.collab_run(command)
    }

    /// One of a member's actions (Remove, say), by their places.
    pub fn collab_member_action(&self, member: u32, action: u32) -> Result<CollabPanel, TonearmError> {
        let command = {
            let held = PANEL.lock().unwrap();
            let p = held.as_ref().ok_or("The Collaborate settings aren't open".to_string())?;
            let command = p.members.get(member as usize).and_then(|m| m.actions.get(action as usize)).map(|a| a.command.clone());
            (command, p.playlist_id.clone())
        };
        self.collab_run(command)
    }

    /// Up (`up` true) or down on a song, or the vote taken back when it is
    /// the one cast. Gives the vote as it now stands. Blocks.
    pub fn vote(&self, vote: SongVote, up: bool) -> Result<SongVote, TonearmError> {
        Ok(song_vote(&self.client.vote(&core_vote(&vote), up)?))
    }

    /// The vote as it stands once pressed, to show at once.
    pub fn vote_pressed(&self, vote: SongVote, up: bool) -> SongVote {
        song_vote(&core_vote(&vote).pressed(up))
    }

    /// Who may vote on a playlist: 1 everyone, 2 collaborators only, 3 no
    /// one. Gives what to tell the user. Blocks.
    pub fn set_vote_permission(&self, playlist_id: String, permission: u8) -> Result<String, TonearmError> {
        self.client.set_vote_permission(&playlist_id, permission)?;
        let name = collab::VOTE_CHOICES.iter().find(|c| c.0 == permission).map_or("", |c| c.1);
        Ok(format!("Voting: {name}"))
    }

    /// Edit playlist's Save: the title, description and visibility given, in
    /// one edit; those left None stay as they are. Blocks.
    pub fn edit_playlist_details(
        &self,
        playlist_id: String,
        title: Option<String>,
        description: Option<String>,
        privacy: Option<PlaylistPrivacy>,
    ) -> Result<(), TonearmError> {
        let privacy = privacy.map(|p| match p {
            PlaylistPrivacy::Public => "PUBLIC",
            PlaylistPrivacy::Unlisted => "UNLISTED",
            PlaylistPrivacy::Private => "PRIVATE",
        });
        Ok(self.client.edit_playlist_details(&playlist_id, title.as_deref(), description.as_deref(), privacy)?)
    }

    /// Deletes one of the user's playlists. Blocks.
    pub fn delete_playlist(&self, playlist_id: String) -> Result<(), TonearmError> {
        self.client.delete_playlist(&playlist_id)?;
        self.forget_page(&playlist_id);
        Ok(())
    }

    /// What an invite link opens. Blocks.
    pub fn open_invite(&self, link: String) -> Result<InviteOpened, TonearmError> {
        let (invite, browse_id, params) = self.client.open_invite(&link)?;
        let shown = invite.as_ref().map(|i| CollabInvite {
            headline: i.headline.clone(),
            message: i.message.clone(),
            avatar: i.avatars.first().map(|a| https(a)),
            join_label: i.join_label.clone(),
            decline_label: i.decline_label.clone(),
            can_join: i.join.is_some(),
        });
        *INVITE.lock().unwrap() = invite;
        Ok(InviteOpened { invite: shown, browse_id, params })
    }

    /// Join on the invite last opened: the server's own Join. Fails saying
    /// so when the user needs a YouTube channel first. Blocks.
    pub fn invite_join(&self) -> Result<(), TonearmError> {
        let command = INVITE.lock().unwrap().as_ref().and_then(|i| i.join.clone());
        let command = command.ok_or("This invite can't be joined".to_string())?;
        let ran = self.client.run(&command)?;
        if ran.needs_channel {
            return Err("Joining needs a YouTube channel. Make one on youtube.com, then open the link again."
                .to_string()
                .into());
        }
        Ok(())
    }
}

impl Tonearm {
    /// Runs one of the sheet's commands, then reads the sheet again.
    fn collab_run(&self, (command, playlist_id): (Option<serde_json::Value>, String)) -> Result<CollabPanel, TonearmError> {
        if let Some(command) = command {
            self.client.run(&command)?;
        }
        self.collab_panel(playlist_id)
    }
}
