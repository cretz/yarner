//! The yarner engine: a story graph of beats the LLM writes, generated ahead of every
//! player, with playthroughs, versioned prompts and edits.
//!
//! - [`model`]: records and the graph they fold into.
//! - [`contract`]: what the LLM returns, its schema, the engine prompt, tools.
//! - [`context`]: what the LLM sees for one generation.
//! - [`script`]: a scene written out moment by moment before it's played.
//! - [`backend`]: the generator interface (thinfer-serve or a mock).
//! - [`engine`]: scheduling, generation, playthroughs, edits.
//! - [`movie`]: movie mode (one video clip after another, no choices).
//! - [`chat`]: chats with a scenario's cast.
//! - [`plays`], [`view`]: game state and client views.

pub mod backend;
pub mod chat;
pub mod context;
pub mod contract;
#[cfg(feature = "runtime")]
pub mod engine;
pub mod model;
pub mod movie;
pub mod plays;
pub mod radio;
pub mod script;
pub mod shot;
pub mod view;

#[cfg(feature = "runtime")]
pub use engine::{Advance, Config, Engine, EngineError, Event, Sending, TextStat, TextSummary};
