# Collaborative playlists

Library > New > Collaborative playlist, and everything that comes with a
collaborative playlist, on both apps, as YouTube Music has them.

## What YouTube Music does (seen 2026-12-01)

On the phone app, with a test playlist that was deleted after:

- **Making one.** Collaborative playlist opens the ordinary New playlist
  dialog (Title, Visibility, Collaborate switch) with Collaborate on.
  Private is refused while Collaborate is on: the field turns red, "Change
  privacy to allow collaboration.", the switch hides and Create stays grey.
- **Its page.** Under the title, the members' avatars and a "•••" bubble
  where a playlist names its owner. Tapping them opens Collaborate.
- **Edit.** Title, description, visibility, and two collaborative settings:
  voting (Everyone "Anyone can vote", Collaborators only "Only
  collaborators can vote", the default, Voting off "No one can vote") and
  comments (on, off, paused; phone app only, see below).
- **Collaborate.** "Collaborate / Collaborators can add videos", "Allow new
  collaborators / Turn off to prevent new people from adding videos",
  Invite collaborators (shares "Let's make a playlist together. Join to add
  songs: <title> <link>"), and the members: name, Owner or not, a menu.
- **Joining.** Opening an invite link shows "Collaborate on <title>",
  "You are invited to collaborate on a playlist with <owner>.", the owner's
  avatar, Join and Decline.
- **Songs.** Each song shows who added it and, while voting is on, up and
  down arrows with the count.

## How it works underneath

All through the web client Tonearm already speaks as (WEB_REMIX), signed in
with the user's cookie. Found in YouTube Music's web player and its answers:

| What | Call |
| --- | --- |
| Create | `playlist/create` with `params` = the "Save to playlist" answer's `createPlaylistParamsCollaborationEnabled` (`KAE%3D` today) |
| Collaborate panel | `get_panel` with `panelId: "PAplaylist_collaborate"` and `params` = base64 of `{138: {1: playlistId}}` |
| Collaborate on, Allow new on | `browse/edit_playlist` `ACTION_CREATE_COLLABORATION_INVITE_LINK` (the panel sends these as commands) |
| Collaborate off | `ACTION_SET_CLOSED_TO_CONTRIBUTIONS` `closedToContributions: true`, after "Turn off collaboration? Collaborators will be removed from the playlist. Any videos they added will remain." |
| Allow new off | `ACTION_REVOKE_COLLABORATION_TOKENS` |
| Invite link | the panel's `copyLinkButton` `copyLinkCommand.shortUrl` (`…/playlist?list=<id>&jct=<token>`), or an edit answer's `collaborationInviteLink` |
| Voting setting | `browse/edit_playlist` `ACTION_SET_ALLOW_ITEM_VOTE` `itemVotePermission` 1, 2 or 3, from the edit header's `voteDropdown` |
| A vote | `feedback` with the row's `votingViewModel` tokens (up, down, and each undone) |
| Who added a song | the row's `contributorsAvatars` |
| Members on the page | the header's `facepile` |
| Joining | `navigation/resolve_url` on the link gives the playlist's browse with `params`; that page carries the invite `dialogViewModel`, whose Join runs a server command |

Tonearm runs the server's own commands (the panel's switches, Join, a
member's menu) rather than building them, so it keeps working when they
change: `playlistEditEndpoint`, `feedbackEndpoint`, `commandExecutorCommand`,
`parallelCommand`; `dismissDialogEndpoint` does nothing;
`channelCreationFormEndpoint` (no YouTube channel yet) says to make one.

## Where it lives

- Core: `crates/tonearm-core/src/collab.rs`; rows and headers read in
  `innertube/parse.rs` (`added_by`, `vote`, `members`, `vote_permission`,
  `collaboration_settings`).
- Desktop: `src/collab.rs` and `ui/app.slint`.
- Phone: `crates/tonearm-android/src/collab.rs` (keeps the server's
  commands; Kotlin names which to run), `CollabSheet.kt` (Collaborate
  sheet, invite dialog, `InviteLinks`), `NewSheet.kt` (the dialog's
  Collaborate switch), `Ui.kt` (`MemberStack`, `VoteArrows`), `SongMenu.kt`
  (Collaborate and Voting in the playlist's menu). Invite links reach the
  phone pasted in search, shared to Tonearm, or opened as a
  `music.youtube.com/playlist` link (not verified for us, so Android only
  offers Tonearm when the user picks it).

## Not possible: comments

Playlist comments are only in YouTube Music's phone app. The web player,
YouTube's website and their answers have no comments for a playlist, and
the phone app's own client refuses the website sign in Tonearm has. They
would need Google's app sign in, which Tonearm doesn't do.

## Not seen yet

Needs a second account: what a member's menu offers (Remove, presumably)
and what Join sends for a signed-in user with a channel. Both are run as
the server sends them, untested.
