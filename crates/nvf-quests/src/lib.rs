//! The online server's quests: what the quest editor (`nvf-editor`) and the server
//! (`engine/nvforever`, `online/server/quests.rs`) both do with them.
//!
//! - `model`: a quest and an NPC, and quests sent between authors.
//! - `graph`: a quest or a dialogue drawn as nodes and wires. `points`: places marked in
//!   the game.
//! - `rows`: the server's rules an author changes too: loot, merchants, events, safe zones,
//!   respawn points.
//! - `terms`: who may take a quest, alone or with a party, and when again.
//! - `dungeon`: a closed dungeon, a quest's kind. `sites`: the places they are in.
//! - `chests`: containers put into the world, and the loot preset each is filled by.
//! - `items`: items of the authors' own, for quests to ask for and give.
//! - `folder`: the files, and saving beside another author.
//! - `talk`: what their people say. `plugin`: the bytes of the plugin with the NPCs and
//!   the items of the editor's own. `check`: what is wrong.
//! - `data`: the game's NPCs, creatures and items to pick from (the editor's: it sets the
//!   process's code page, so the server never calls it).
//! - `wire`: what the editor and the server say to each other, and how it is signed.
//! - `merge`: the server's quests and an author's put together.
//! - `authors`: the server's list of authors and their keys. `host`: its answers.

pub mod authors;
pub mod check;
pub mod chests;
pub mod data;
pub mod dungeon;
pub mod folder;
pub mod graph;
pub mod host;
pub mod items;
pub mod merge;
pub mod model;
pub mod plugin;
pub mod points;
pub mod rows;
pub mod sites;
pub mod talk;
pub mod terms;
pub mod wire;
