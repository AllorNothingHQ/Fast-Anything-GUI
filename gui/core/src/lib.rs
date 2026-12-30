//! Shared core of the Fast Anything GUIs. It never reimplements the engine: it
//! builds the same argument list a terminal user would type and runs the real CLI.

mod catalog;
mod job;

pub use catalog::{Catalog, Command, Flag, Request, split_words};
pub use job::{Job, Line, Span, cli_path};
