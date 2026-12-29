//! What Heron knows about messages and conversations. Nothing here uses the network, the database, or the window.

mod body;
mod clean;
mod conversation;
mod growth;
mod message;

pub use body::{body, Body};
pub use clean::{clean, text_to_html, Cleaned, Link, Picture, Pictures};
pub use conversation::{conversation_for, Lookup, Placement};
pub use message::{content, parse, rebuild, text, Attachment, Parsed, Part, Stored, Text};
