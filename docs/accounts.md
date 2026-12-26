# Tonearm and Google accounts

One Tonearm account can go with several Google accounts: a school laptop
signed in to YouTube Music with one, the phone with another. The code is
`tonearm_core::youtube_account`, shared by both apps.

## What belongs to which

| Belongs to the Google account | Belongs to the Tonearm account |
| --- | --- |
| Likes, playlists, library | Listening stats |
| YouTube Music's Home, its picks in Quick access | Tonearm DJ, Tonearm Mixes, search ranking |
| Plays sent to YouTube Music's history | Jump back in |
| Pairs with Spotify playlists | Your name and picture, pins, settings, mixes |

Another Google account signing in on a device drops the first column's things
there. The pairs are set aside instead, each marked with its account, and are
back when that account is. Plays still owed to the old account's history go.
Until YouTube Music has said who signed in, nothing is sent or synced.

## Between devices

Each device keeps two settings of its own in the account's settings, which
older versions leave alone:

- `youtube/<device id>`: which Google account it uses, by name, handle,
  picture and a fingerprint of its id. Never the sign in: one session can't be
  shared, as Tonearm changes its cookies while it is used.
- `opened/<device id>`: the last 12 pages opened, for Jump back in. A playlist
  is only taken by a device on the same Google account.

Plays reach the other devices with the listening stats. Each device adds them
to its own history once (`history::elsewhere`), the last 90 days' the first
time.

## What the apps say

- Signed out of YouTube Music, or on another account than the rest: "Your
  other devices use Eli (@eli)." in Settings and on the setup screen.
- On another account: asked once which to use here. Staying is remembered, and
  no other device is asked about this one.
- A playlist that opens with nothing in it is only taken as deleted when a
  single Google account is in play. Otherwise it may be private to another.

## You

The account button, the side menu, the profile page and a Party show the
Tonearm profile, or the YouTube Music account without one. Using the YouTube
Music picture copies it to the profile, so changing Google accounts changes
nothing. Settings' YouTube Music page shows the Google account itself.
