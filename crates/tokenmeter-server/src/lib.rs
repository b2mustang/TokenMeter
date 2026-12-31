//! The report server for a company's closed network. It is a program of its own,
//! so that the desktop never listens on the network. It accepts reports over TLS
//! from people who have a personal key, and keeps them in the same form as a
//! shared folder.
mod data;
mod server;

pub use data::{Data, Person, ServerError};
pub use server::{MAX_COMPUTERS, Server};
