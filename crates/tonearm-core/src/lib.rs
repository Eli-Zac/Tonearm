//! Everything in Tonearm that is not the window: YouTube Music, playback
//! and mixing, downloads, the library, Spotify sync, Last.fm and casting.
//! The desktop app draws it; another app (Android, say) could too.
//!
//! Background work reports through listeners the app sets at start
//! (`offline::listen`, `analysis::listen`), never by reaching for a window.

pub mod account;
pub mod analysis;
pub mod analysis_share;
pub mod bones;
pub mod mix_lessons;
pub mod mix_library;
pub mod animated_art;
pub mod audio;
pub mod artist_mix;
pub mod backdrop;
#[cfg(feature = "beat-model")]
pub mod beat_model;
pub mod cast;
pub mod captions;
pub mod card_line;
pub mod chapters;
pub mod collab;
pub mod connect;
pub mod connect_link;
pub mod daytime;
pub mod decode;
pub mod dj;
pub mod dj_cover;
pub mod dj_scenes;
pub mod equaliser;
pub mod explicit;
pub mod explore;
pub mod friends;
pub mod fix_check;
pub mod fmp4;
pub mod history;
pub mod home;
pub mod hook;
pub mod innertube;
pub mod karaoke;
mod voice_share;
#[cfg(all(not(target_os = "android"), feature = "voice-model"))]
pub mod lab;
pub mod kept;
pub mod library;
#[cfg(any(feature = "beat-model", feature = "voice-model"))]
mod onnx;
pub mod list_order;
pub mod listen;
pub mod listening;
pub mod local_library;
pub mod log_pipe;
pub mod lastfm_stats;
pub mod library_search;
pub mod liked_by;
pub mod my_playlists;
pub mod your_songs;
pub mod library_share;
pub mod lyrics;
pub mod lyrics_saved;
pub mod lyrics_share;
pub mod menu;
pub mod mix;
pub mod plain;
/// UI-agnostic editor state and picture data for playlist transitions.
pub mod mix_editor;
pub mod mix_report;
pub mod next_song;
pub mod offline;
pub mod outbox;
pub mod song_marks;
pub mod sound_sync;
pub mod onboarding;
pub mod live;
pub mod party;
pub mod party_karaoke;
pub mod party_list;
pub mod party_mode;
pub mod party_people;
pub mod party_swap;
pub mod party_sync;
pub mod party_turns;
pub mod party_votes;
pub mod now_panel;
pub mod play_status;
pub mod playing_from;
pub mod pool;
pub mod put_back;
pub mod queue;
pub mod queue_log;
pub mod quick_access;
pub mod recognise;
pub mod recommend;
pub mod releases;
pub mod reorder;
pub mod resolver;
pub mod search_results;
pub mod season;
pub mod undo;
#[cfg(target_os = "android")]
mod discord_android;
pub mod discord_link;
pub mod services;
pub mod session;
pub mod settings;
pub mod settings_sync;
pub mod sleep;
pub mod stealth;
pub mod song_sort;
pub mod song_version;
pub mod spotify;
pub mod spotify_jam;
pub mod spotify_token;
pub mod store;
pub mod structure;
pub mod suggest;
pub mod sync;
pub mod syncing;
pub mod transition;
pub mod transition_share;
pub mod upcoming;
pub mod video_sync;
pub mod vocals;
pub mod voice;
pub mod words;
pub mod youtube_account;
pub mod youtube_songs;
