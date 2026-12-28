//! Collaborative playlists, as YouTube Music has them: making one, its
//! Collaborate panel (the two switches, the invite link, the members),
//! joining from an invite link, who may vote, and votes on songs. Both apps
//! use this; see docs/collab-playlists.md.
//!
//! What the panel, the invite and a member's menu offer comes with the
//! server's own commands, and those are run as sent (`run`), so Tonearm
//! keeps doing what YouTube Music does when they change.

use crate::innertube::model::Vote;
use crate::innertube::parse::find;
use crate::innertube::Client;
use serde_json::{json, Value};

/// The Collaborate panel's id, which a collaborative playlist's member
/// avatars open.
pub const PANEL_ID: &str = "PAplaylist_collaborate";

/// The create params YouTube Music gives for a collaborative playlist, for
/// when the dialog that carries them can't be had.
const COLLABORATIVE_PARAMS: &str = "KAE%3D";

/// Who may vote on a collaborative playlist's songs, as the edit page
/// offers it, in its order: its value, name and line.
pub const VOTE_CHOICES: [(u8, &str, &str); 3] = [
    (1, "Everyone", "Anyone can vote"),
    (2, "Collaborators only", "Only collaborators can vote"),
    (3, "Voting off", "No one can vote"),
];

/// A playlist's visibility, as the create dialog names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Privacy {
    Public,
    Unlisted,
    Private,
}

impl Privacy {
    fn status(self) -> &'static str {
        match self {
            Privacy::Public => "PUBLIC",
            Privacy::Unlisted => "UNLISTED",
            Privacy::Private => "PRIVATE",
        }
    }
}

/// Why a collaborative playlist can't be private, in YouTube Music's words.
pub const PRIVATE_REFUSED: &str = "Change privacy to allow collaboration.";

/// Something a member's row or the panel offers: its words and the
/// server's command behind it.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub title: String,
    pub command: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub name: String,
    /// "Owner", or what the server says under the name.
    pub role: String,
    pub avatar: String,
    pub channel_id: Option<String>,
    /// What the member's menu offers besides View channel, such as Remove.
    pub actions: Vec<Action>,
}

/// A question the panel asks before a switch is turned off.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    pub title: String,
    pub text: String,
    pub button: String,
    pub command: Value,
}

/// A switch on the Collaborate panel.
#[derive(Clone, Debug, PartialEq)]
pub struct Switch {
    pub title: String,
    pub line: String,
    pub on: bool,
    pub on_command: Option<Value>,
    pub off_command: Option<Value>,
}

/// The Collaborate panel of a playlist the user owns.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub playlist_id: String,
    pub collaborate: Switch,
    pub allow_new: Switch,
    /// Asked before Collaborate is turned off.
    pub turn_off: Option<Confirm>,
    pub invite_link: Option<String>,
    pub members: Vec<Member>,
}

/// What opening an invite link shows: who invites, to what, and the
/// server's Join. None of it when the link is the user's own playlist or
/// they are in it already, and the playlist simply opens.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub playlist_id: String,
    /// The playlist's page, with the invite's params, for opening it.
    pub browse_id: String,
    pub browse_params: Option<String>,
    /// "Collaborate on <title>".
    pub headline: String,
    /// "You are invited to collaborate on a playlist with <owner>."
    pub message: String,
    pub avatars: Vec<String>,
    pub join_label: String,
    pub decline_label: String,
    pub join: Option<Value>,
}

/// What came of running a server command.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ran {
    /// A new invite link the answer carried.
    pub invite_link: Option<String>,
    /// The user has no YouTube channel, which joining needs.
    pub needs_channel: bool,
}

/// The playlist id in an invite link (or a plain playlist link), and its
/// invite token when there is one.
pub fn link_parts(link: &str) -> Option<(String, Option<String>)> {
    let query = link.trim().split_once('?')?.1;
    let mut list = None;
    let mut token = None;
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("list", v)) if !v.is_empty() => list = Some(v.to_string()),
            Some(("jct", v)) if !v.is_empty() => token = Some(v.to_string()),
            _ => {}
        }
    }
    Some((list?, token))
}

/// Whether text is a YouTube Music (or YouTube) link.
fn is_youtube_link(text: &str) -> bool {
    ["https://music.youtube.com/", "https://www.youtube.com/", "https://youtube.com/", "https://youtu.be/"]
        .iter()
        .any(|start| text.trim().starts_with(start))
}

/// Whether text is a YouTube Music (or YouTube) invite link to a playlist.
pub fn is_invite_link(text: &str) -> bool {
    is_youtube_link(text) && link_parts(text.trim()).is_some_and(|(_, token)| token.is_some())
}

/// The Collaborate panel's params: `{138: {1: playlist id}}`, base64.
fn panel_params(playlist_id: &str) -> String {
    let inner_len = 2 + playlist_id.len();
    let mut bytes = vec![0xd2, 0x08, inner_len as u8, 0x0a, playlist_id.len() as u8];
    bytes.extend_from_slice(playlist_id.as_bytes());
    crate::services::base64(&bytes).trim_end_matches('=').to_string()
}

fn content(v: Option<&Value>) -> String {
    v.and_then(|v| v.get("content")).and_then(Value::as_str).unwrap_or("").to_string()
}

fn switch(v: &Value) -> Option<Switch> {
    let s = v.get("switchListItemViewModel")?;
    let command = |key: &str| s.get(key).cloned();
    Some(Switch {
        title: content(s.get("title")),
        line: content(s.get("attributedSubtitle")),
        on: s.get("switchedOnByDefault").and_then(Value::as_bool).unwrap_or(false),
        on_command: command("switchOnCommand"),
        off_command: command("switchOffCommand"),
    })
}

/// The actions a member's row carries, besides opening their channel:
/// any button or menu entry with a title and a command.
fn member_actions(row: &Value) -> Vec<Action> {
    let mut found = Vec::new();
    fn walk(v: &Value, out: &mut Vec<Action>) {
        match v {
            Value::Object(map) => {
                if let Some(b) = map.get("buttonViewModel").or(map.get("listItemViewModel")) {
                    let title = b
                        .get("title")
                        .and_then(|t| t.as_str().map(str::to_string).or_else(|| t.get("content")?.as_str().map(str::to_string)))
                        .or_else(|| b.get("accessibilityText")?.as_str().map(str::to_string));
                    let command = b.get("onTap").or_else(|| find(b, "onTap")).cloned();
                    if let (Some(title), Some(command)) = (title, command) {
                        if !title.is_empty() {
                            out.push(Action { title, command });
                        }
                    }
                }
                for (key, child) in map {
                    // The row's own tap opens the channel; not an action.
                    if key != "rendererContext" {
                        walk(child, out);
                    }
                }
            }
            Value::Array(list) => list.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    walk(row, &mut found);
    found
}

fn member(v: &Value) -> Option<Member> {
    let row = v.get("contentListItemViewModel")?;
    let avatar = find(row.get("avatar")?, "sources")
        .and_then(Value::as_array)
        .and_then(|s| s.last())
        .and_then(|s| s.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let role = row
        .get("metadata")
        .and_then(|m| find(m, "metadataParts"))
        .and_then(Value::as_array)
        .map(|parts| parts.iter().map(|p| content(p.get("text"))).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" • "))
        .unwrap_or_default();
    let channel_id = row
        .get("rendererContext")
        .and_then(|c| find(c, "browseEndpoint"))
        .and_then(|b| b.get("browseId"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Some(Member { name: content(row.get("title")), role, avatar, channel_id, actions: member_actions(row) })
}

fn confirm(dialog: &Value) -> Option<Confirm> {
    let d = dialog.get("dialogViewModel")?;
    let primary = find(d.get("footer")?, "primaryButton")?.get("buttonViewModel")?;
    let text = d
        .get("content")
        .and_then(|c| find(c, "paragraphs"))
        .and_then(Value::as_array)
        .map(|ps| ps.iter().map(|p| content(p.get("text"))).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();
    Some(Confirm {
        title: d.get("header").and_then(|h| find(h, "headline")).map(|h| content(Some(h))).unwrap_or_default(),
        text,
        button: primary.get("title").and_then(Value::as_str).unwrap_or("Turn off").to_string(),
        command: primary.get("onTap")?.clone(),
    })
}

/// Reads the Collaborate panel from `get_panel`'s answer.
pub fn parse_panel(playlist_id: &str, answer: &Value) -> Option<Panel> {
    let vm = find(answer, "playlistCollaborationViewModel")?;
    Some(Panel {
        playlist_id: playlist_id.to_string(),
        collaborate: switch(vm.get("collaboratePlaylistCollaborationSetting")?)?,
        allow_new: switch(vm.get("allowNewCollaboratorsPlaylistCollaborationSetting")?)?,
        turn_off: vm.get("turnOffCollaborationDialog").and_then(confirm),
        invite_link: vm
            .get("copyLinkButton")
            .and_then(|b| find(b, "copyLinkCommand"))
            .and_then(|c| c.get("shortUrl"))
            .and_then(Value::as_str)
            .map(str::to_string),
        members: vm
            .get("playlistCollaborators")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(member)
            .collect(),
    })
}

/// Reads the invite a playlist page opened from a link carries.
pub fn parse_invite(playlist_id: &str, browse_id: &str, params: Option<String>, page: &Value) -> Option<Invite> {
    // The invite is the dialog holding the invite message.
    fn dialogs<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
        match v {
            Value::Object(map) => {
                for (k, child) in map {
                    if k == "dialogViewModel" {
                        out.push(child);
                    }
                    dialogs(child, out);
                }
            }
            Value::Array(list) => list.iter().for_each(|c| dialogs(c, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    dialogs(page, &mut found);
    let d = found.into_iter().find(|d| find(d, "collaborativePlaylistInviteMessageViewModel").is_some())?;
    let message = find(d, "inviteMessage").map(|m| content(Some(m))).unwrap_or_default();
    let footer = d.get("footer");
    let button = |key: &str| footer.and_then(|f| find(f, key)).and_then(|b| b.get("buttonViewModel"));
    let primary = button("primaryButton");
    let label = |b: Option<&Value>, or: &str| b.and_then(|b| b.get("title")).and_then(Value::as_str).unwrap_or(or).to_string();
    let avatars = d
        .get("header")
        .and_then(|h| find(h, "avatarStackViewModel"))
        .and_then(|s| s.get("avatars"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|a| find(a, "sources")?.as_array()?.last()?.get("url")?.as_str().map(str::to_string))
        .collect();
    Some(Invite {
        playlist_id: playlist_id.to_string(),
        browse_id: browse_id.to_string(),
        browse_params: params,
        headline: d.get("header").and_then(|h| find(h, "headline")).map(|h| content(Some(h))).unwrap_or_default(),
        message,
        avatars,
        join_label: label(primary, "Join"),
        decline_label: label(button("secondaryButton"), "Decline"),
        join: primary.and_then(|b| b.get("onTap")).cloned(),
    })
}

impl Client {
    /// Makes a collaborative playlist, as YouTube Music's New playlist
    /// dialog does with Collaborate on, and gives its id. It can't be
    /// private (`PRIVATE_REFUSED`).
    pub fn create_collaborative(&self, title: &str, privacy: Privacy) -> Result<String, String> {
        if privacy == Privacy::Private {
            return Err(PRIVATE_REFUSED.into());
        }
        // The params come with the create dialog in the "Save to playlist"
        // answer; YouTube Music's own value stands in when it can't be had.
        let params = self
            .post("playlist/get_add_to_playlist", json!({"videoIds": []}))
            .ok()
            .and_then(|v| find(&v, "createPlaylistParamsCollaborationEnabled").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| COLLABORATIVE_PARAMS.to_string());
        let answer = self.post(
            "playlist/create",
            json!({"title": title, "privacyStatus": privacy.status(), "params": params}),
        )?;
        answer["playlistId"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "YouTube Music made no playlist".to_string())
    }

    /// The Collaborate panel of a playlist the user owns.
    pub fn collab_panel(&self, playlist_id: &str) -> Result<Panel, String> {
        let answer = self.post("get_panel", json!({"panelId": PANEL_ID, "params": panel_params(playlist_id)}))?;
        parse_panel(playlist_id, &answer).ok_or_else(|| "This playlist has no collaboration settings".to_string())
    }

    /// Who may vote on the playlist's songs: 1 everyone, 2 collaborators
    /// only, 3 no one.
    pub fn set_vote_permission(&self, playlist_id: &str, permission: u8) -> Result<(), String> {
        self.post(
            "browse/edit_playlist",
            json!({"playlistId": playlist_id, "actions": [
                {"action": "ACTION_SET_ALLOW_ITEM_VOTE", "itemVotePermission": permission}
            ]}),
        )
        .map(|_| ())
    }

    /// Votes a song up (`up` true) or down, or takes the vote back when it
    /// is the one already cast. Gives the vote as it now stands.
    /// The page shows the new count only some seconds later, so the app
    /// shows the vote given here meanwhile.
    pub fn vote(&self, vote: &Vote, up: bool) -> Result<Vote, String> {
        let answer = self.post("feedback", json!({"feedbackTokens": [vote.token(up)]}))?;
        let processed = answer["feedbackResponses"][0]["isProcessed"].as_bool().unwrap_or(false);
        if !processed {
            return Err("YouTube Music didn't take the vote".into());
        }
        Ok(vote.pressed(up))
    }

    /// What an invite link opens: the invite, or None when the playlist
    /// simply opens (the user's own, or one they are in), with its page.
    /// An album's or an artist's link opens its page the same way.
    pub fn open_invite(&self, link: &str) -> Result<(Option<Invite>, String, Option<String>), String> {
        if !is_youtube_link(link) {
            return Err("Tonearm opens links from YouTube Music".into());
        }
        let list = link_parts(link).map(|(list, _)| list).unwrap_or_default();
        let resolved = self.post("navigation/resolve_url", json!({"url": link.trim()}))?;
        // A youtu.be link only leads to its long form.
        if link.trim().starts_with("https://youtu.be/") || find(&resolved, "watchEndpoint").is_some() {
            return Err("Tonearm can't open a song's link. Search for the song instead.".into());
        }
        let browse = find(&resolved, "browseEndpoint").ok_or("YouTube Music couldn't open that link")?;
        let browse_id = browse.get("browseId").and_then(Value::as_str).unwrap_or("").to_string();
        // One deleted or private leads to Home.
        if browse_id == "FEmusic_home" {
            return Err(crate::upcoming::GONE.into());
        }
        let params = browse.get("params").and_then(Value::as_str).map(str::to_string);
        let mut body = json!({"browseId": browse_id});
        if let Some(p) = &params {
            body["params"] = json!(p);
        }
        let page = self.post("browse", body)?;
        Ok((parse_invite(&list, &browse_id, params.clone(), &page), browse_id, params))
    }

    /// Runs a command the server sent (a switch, Join, a member's action),
    /// as YouTube Music would.
    pub fn run(&self, command: &Value) -> Result<Ran, String> {
        let mut ran = Ran::default();
        self.run_into(command, &mut ran)?;
        Ok(ran)
    }

    fn run_into(&self, command: &Value, ran: &mut Ran) -> Result<(), String> {
        let Some(map) = command.as_object() else { return Ok(()) };
        for (key, inner) in map {
            match key.as_str() {
                "innertubeCommand" | "command" | "onTap" => self.run_into(inner, ran)?,
                "commandExecutorCommand" | "parallelCommand" => {
                    for c in inner.get("commands").and_then(Value::as_array).into_iter().flatten() {
                        self.run_into(c, ran)?;
                    }
                }
                "playlistEditEndpoint" => {
                    let answer = self.post("browse/edit_playlist", inner.clone())?;
                    if let Some(link) = find(&answer, "collaborationInviteLink").and_then(Value::as_str) {
                        ran.invite_link = Some(link.to_string());
                    }
                }
                "feedbackEndpoint" => {
                    let token = inner.get("feedbackToken").cloned().unwrap_or(Value::Null);
                    self.post("feedback", json!({"feedbackTokens": [token]}))?;
                }
                "channelCreationFormEndpoint" => ran.needs_channel = true,
                // Closing a dialog, logging and the like are the app's own.
                _ => {}
            }
        }
        Ok(())
    }
}

/// Whether a playlist's songs show who added them: only where that could be
/// more than one person. `adders`: who added each song, by name or picture.
pub fn shows_adders<'a>(members: usize, listeners: usize, mut adders: impl Iterator<Item = &'a str>) -> bool {
    adders.next().is_some_and(|first| members > 1 || listeners > 1 || adders.any(|other| other != first))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run by hand: it goes to YouTube Music.
    #[test]
    fn faces_show_only_where_more_than_one_person_adds() {
        assert!(!shows_adders(2, 0, [].into_iter()));
        assert!(!shows_adders(1, 0, ["Me", "Me"].into_iter()));
        assert!(!shows_adders(0, 1, ["Me"].into_iter()));
        assert!(shows_adders(2, 0, ["Me", "Me"].into_iter()));
        assert!(shows_adders(0, 2, ["Me"].into_iter()));
        // Someone who has left, but whose songs are still in it.
        assert!(shows_adders(1, 0, ["Me", "Me", "Sam"].into_iter()));
    }

    #[test]
    #[ignore]
    fn a_link_to_a_deleted_playlist_says_so() {
        let open = |list: &str| Client::new().open_invite(&format!("https://music.youtube.com/playlist?list={list}")).map(|opened| opened.1);
        assert_eq!(open("PLnotarealplaylist000").err().as_deref(), Some(crate::upcoming::GONE));
        assert!(open("RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs").unwrap().starts_with("VL"));
    }

    /// Run by hand: it goes to YouTube Music.
    #[test]
    #[ignore]
    fn album_and_artist_links_open_and_a_songs_says_why_not() {
        let open = |link: &str| Client::new().open_invite(link).map(|opened| opened.1);
        assert!(open("https://music.youtube.com/channel/UCr_iyUANcn9OX_yy9piYoLw?si=x").unwrap().starts_with("UC"));
        assert!(open("https://music.youtube.com/browse/MPREb_1Oxd5mFoEZJ").unwrap().starts_with("MPREb"));
        for song in ["https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=x", "https://youtu.be/dQw4w9WgXcQ"] {
            assert_eq!(open(song).err().as_deref(), Some("Tonearm can't open a song's link. Search for the song instead."));
        }
        assert_eq!(open("https://example.com/a").err().as_deref(), Some("Tonearm opens links from YouTube Music"));
    }

    #[test]
    fn panel_params_match_youtube_musics() {
        assert_eq!(panel_params("PLafl8j5u1AVQ"), "0ggPCg1QTGFmbDhqNXUxQVZR");
    }

    #[test]
    fn invite_links_are_told_apart() {
        let link = "https://music.youtube.com/playlist?list=PLabc&jct=TOKEN";
        assert_eq!(link_parts(link), Some(("PLabc".into(), Some("TOKEN".into()))));
        assert!(is_invite_link(link));
        assert!(!is_invite_link("https://music.youtube.com/playlist?list=PLabc"));
        assert!(!is_invite_link("https://example.com/playlist?list=PLabc&jct=x"));
    }

    #[test]
    fn reads_the_collaborate_panel() {
        let edit = |action: &str| json!({"innertubeCommand": {"playlistEditEndpoint": {"actions": [{"action": action}], "playlistId": "PL1"}}});
        let answer = json!({"content": {"engagementPanelSectionListRenderer": {"content": {"playlistCollaborationViewModel": {
            "collaboratePlaylistCollaborationSetting": {"switchListItemViewModel": {
                "title": {"content": "Collaborate"}, "attributedSubtitle": {"content": "Collaborators can add videos"},
                "switchedOnByDefault": true, "switchOnCommand": edit("ACTION_CREATE_COLLABORATION_INVITE_LINK"),
                "switchOffCommand": edit("ACTION_SET_CLOSED_TO_CONTRIBUTIONS")}},
            "allowNewCollaboratorsPlaylistCollaborationSetting": {"switchListItemViewModel": {
                "title": {"content": "Allow new collaborators"}, "switchedOnByDefault": false,
                "switchOffCommand": edit("ACTION_REVOKE_COLLABORATION_TOKENS")}},
            "copyLinkButton": {"buttonViewModel": {"onTap": {"innertubeCommand": {"copyLinkCommand": {"shortUrl": "https://music.youtube.com/playlist?list=PL1&jct=T"}}}}},
            "playlistCollaborators": [{"contentListItemViewModel": {
                "title": {"content": "Eli"},
                "avatar": {"avatarViewModel": {"image": {"sources": [{"url": "https://a/1"}]}}},
                "metadata": {"contentMetadataViewModel": {"metadataRows": [{"metadataParts": [{"text": {"content": "Owner"}}]}]}},
                "rendererContext": {"commandContext": {"onTap": {"innertubeCommand": {"browseEndpoint": {"browseId": "UC1"}}}}}
            }}],
            "turnOffCollaborationDialog": {"dialogViewModel": {
                "header": {"dialogHeaderViewModel": {"headline": {"content": "Turn off collaboration?"}}},
                "content": {"basicContentViewModel": {"paragraphs": [{"text": {"content": "Collaborators will be removed."}}]}},
                "footer": {"panelFooterViewModel": {"primaryButton": {"buttonViewModel": {"title": "Turn off", "onTap": edit("ACTION_SET_CLOSED_TO_CONTRIBUTIONS")}}}}
            }}
        }}}}});
        let panel = parse_panel("PL1", &answer).unwrap();
        assert!(panel.collaborate.on && !panel.allow_new.on);
        assert_eq!(panel.collaborate.line, "Collaborators can add videos");
        assert_eq!(panel.invite_link.as_deref(), Some("https://music.youtube.com/playlist?list=PL1&jct=T"));
        assert_eq!(panel.members.len(), 1);
        let owner = &panel.members[0];
        assert_eq!((owner.name.as_str(), owner.role.as_str(), owner.channel_id.as_deref()), ("Eli", "Owner", Some("UC1")));
        assert!(owner.actions.is_empty(), "the row's own tap is not an action");
        let confirm = panel.turn_off.unwrap();
        assert_eq!((confirm.title.as_str(), confirm.button.as_str()), ("Turn off collaboration?", "Turn off"));
    }

    #[test]
    fn reads_an_invite() {
        let page = json!({"overlay": {"dialogViewModel": {
            "customContent": {"collaborativePlaylistInviteMessageViewModel": {"inviteMessage": {"content": "You are invited to collaborate on a playlist with Eli."}}},
            "header": {"dialogHeaderViewModel": {"headline": {"content": "Collaborate on mix"},
                "customBanner": {"avatarStackViewModel": {"avatars": [{"avatarViewModel": {"image": {"sources": [{"url": "https://a/1"}]}}}]}}}},
            "footer": {"panelFooterViewModel": {
                "primaryButton": {"buttonViewModel": {"title": "Join", "onTap": {"innertubeCommand": {"playlistEditEndpoint": {"playlistId": "PL1"}}}}},
                "secondaryButton": {"buttonViewModel": {"title": "Decline"}}}}
        }}});
        let invite = parse_invite("PL1", "VLPL1", None, &page).unwrap();
        assert_eq!(invite.headline, "Collaborate on mix");
        assert_eq!(invite.message, "You are invited to collaborate on a playlist with Eli.");
        assert_eq!(invite.avatars, vec!["https://a/1"]);
        assert_eq!((invite.join_label.as_str(), invite.decline_label.as_str()), ("Join", "Decline"));
        assert!(invite.join.is_some());
        assert!(parse_invite("PL1", "VLPL1", None, &json!({})).is_none());
    }
}
