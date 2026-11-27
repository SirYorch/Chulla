use crate::{config::Config, solana::Minter, supabase::Supabase};
use ed25519_dalek::SigningKey;
use std::sync::Arc;

pub struct AppState {
    pub config: Config,
    pub supabase: Supabase,
    pub signing_key: SigningKey,
    pub minter: Option<Minter>,
}

pub type SharedState = Arc<AppState>;
