//! Lets Claude Code look at the recorded requests and make mocks. Off until the user turns it on,
//! and only for programs on this Mac that know the token.

mod mask;
mod protocol;
mod server;
mod tools;

pub use server::{Call, Server};
pub use tools::call;

/// The group of the mocks that Claude makes, so that they can be switched off at once.
pub const GROUP: &str = "Claude";
