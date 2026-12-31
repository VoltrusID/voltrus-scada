mod crypto;
mod handlers;
mod providers;
mod session;
mod token;
mod two_step;
mod users;

#[cfg(test)]
mod tests;

pub use crypto::*;
pub use handlers::*;
pub use providers::*;
pub use session::*;
pub use token::*;
pub use two_step::*;
pub use users::*;

use crate::models::*;

use super::{AppError, AppState};

const ACCESS_TOKEN_EXPIRY_MS: u64 = 15 * 60 * 1000; // 15 minutes
const REFRESH_TOKEN_EXPIRY_SECS: i64 = 7 * 24 * 60 * 60; // 7 days
