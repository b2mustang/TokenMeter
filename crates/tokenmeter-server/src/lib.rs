//! The report server for a company's closed network. It is a program of its own,
//! so that the desktop never listens on the network. It accepts reports over TLS
//! from people who have a personal key, and keeps them in the same form as a
//! shared folder. It can also stand in front of the company's own model server
//! and count what each person uses there.
mod data;
mod models;
mod server;

pub use data::{Data, ModelProvider, ModelSettings, Person, Protection, ServerError};
pub use models::ModelServer;
pub use server::{MAX_COMPUTERS, Server};
