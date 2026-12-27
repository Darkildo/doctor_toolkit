//! Reader and writer for the game file formats of the EARS engine
//! (EA Redwood Shores / Visceral Games).
//!
//! The crate is organised in four layers; dependencies only point downwards:
//!
//! | Layer | Modules | Knows about |
//! |---|---|---|
//! | L0 | [`io`], [`hash`], [`compress`], [`atomic`] | bytes and crash-safe file replacement |
//! | L1 | [`container`], [`toc`], [`profile`] | blocks and resources as typed byte blobs |
//! | L2 | [`resource`], [`export`] | the contents of resource types, conversion to common formats |
//! | L3 | [`game`], [`character`], [`create`], [`workspace`], [`mods`], [`navigation`], [`external`], [`level`], [`logic_graph`], [`game_types`], [`report`], [`kb`] | a game directory: streams, tables of contents, indexes; new resources and streams; edits kept on disk; mods; search, references, unpack and pack; editing in other programs; levels; the logic graph of missions; typed messages, attributes and value lists; logs and error hints; the knowledge base `docs/kb/` |
//!
//! Every parser returns [`Error`] on malformed input and never panics.

pub mod anim_edit;
pub mod apx_edit;
pub mod asset_catalog;
pub mod asset_db;
pub mod atomic;
pub mod balance;
pub mod bridge;
pub mod car;
pub mod character;
pub mod compress;
pub mod container;
pub mod crash;
pub mod create;
pub mod cutscene;
pub mod dialogue;
pub mod edition;
pub mod error;
pub mod export;
pub mod external;
pub mod fault;
pub mod game;
pub mod game_types;
pub mod hash;
pub mod identity;
pub mod import;
pub mod install;
pub mod io;
pub mod kb;
pub mod level;
pub mod level_sound;
pub mod line_times;
pub mod live;
pub mod logic_graph;
pub mod missing;
pub mod mission;
pub mod mods;
pub mod movie_subtitles;
pub mod music;
pub mod navigation;
pub mod npc;
pub mod outfit;
pub mod parity;
pub mod path_limit;
pub mod play;
pub mod profile;
pub mod project;
pub mod release;
pub mod report;
pub mod resource;
pub mod restore;
pub mod retexture;
pub mod save;
pub mod scene;
pub mod screens;
pub mod script;
pub mod sound;
pub mod sound_edit;
pub mod sound_import;
pub mod state_ops;
pub mod stream_bank;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod text;
pub mod time_of_day;
pub mod toc;
pub mod tunables;
pub mod validate;
pub mod voice;
pub mod voice_table;
pub mod work;
pub mod workspace;
pub mod world_settings;
pub mod zone_ops;

pub use error::{Error, Result};
