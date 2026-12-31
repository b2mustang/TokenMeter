//! The way from a desktop to the report server of a company's closed network.
//! A person gets one connection code. It names the server, the only certificate
//! to accept and a personal key, so nothing ever crosses the network unprotected.
mod client;
mod connection;

pub use client::{
    Client, Identity, PERSON_PATH, REPORT_PATH, REPORTS_PATH, RemoteError, cryptography,
};
pub use connection::{Address, Connection, Fingerprint, Key};
