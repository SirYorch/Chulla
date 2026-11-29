mod auth;
mod config;
mod das;
mod error;
mod payments;
mod routes;
mod solana;
mod state;
mod supabase;

use axum::{Router, http::HeaderValue};
use config::Config;
use ed25519_dalek::SigningKey;
use solana::Minter;
use solana_sdk::{signature::Keypair, signer::Signer};
use state::{AppState, SharedState};
use std::sync::Arc;
use tower_http::{
    cors::{AllowOrigin, Any, CorsLayer},
    services::ServeDir,
    trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer},
};
use tracing::Level;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

/// CORS solo si hay orígenes configurados. `*` permite cualquier origen (desarrollo).
fn cors_layer(origins: &[String]) -> Option<CorsLayer> {
    if origins.is_empty() {
        return None;
    }
    let layer = CorsLayer::new().allow_methods(Any).allow_headers(Any);
    if origins.iter().any(|origin| origin == "*") {
        return Some(layer.allow_origin(AllowOrigin::any()));
    }
    let values: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| origin.parse().ok())
        .collect();
    Some(layer.allow_origin(AllowOrigin::list(values)))
}

#[tokio::main]
async fn main() -> Result<(), String> {
    // Carga .env si existe. No sobrescribe variables ya exportadas en la shell.
    let _ = dotenvy::dotenv();
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(tracing_subscriber::fmt::layer())
        .init();

    if std::env::args().skip(1).any(|arg| arg == "--generate-keys") {
        let fee_payer = Keypair::new();
        let qr_seed = *Keypair::new().secret_bytes();
        println!(
            "SOLANA_FEE_PAYER_KEYPAIR={}",
            bs58::encode(fee_payer.to_bytes()).into_string()
        );
        println!("FEE_PAYER_PUBKEY={}", fee_payer.pubkey());
        println!(
            "CHULLA_QR_SIGNING_KEY={}",
            bs58::encode(qr_seed).into_string()
        );
        return Ok(());
    }

    if std::env::args().skip(1).any(|arg| arg == "--create-tree") {
        let config = config::SolanaConfig {
            rpc_url: std::env::var("SOLANA_RPC_URL")
                .map_err(|_| String::from("missing SOLANA_RPC_URL"))?,
            fee_payer_keypair: std::env::var("SOLANA_FEE_PAYER_KEYPAIR")
                .map_err(|_| String::from("missing SOLANA_FEE_PAYER_KEYPAIR"))?,
            merkle_tree: String::from("11111111111111111111111111111111"),
            tree_config: String::from("11111111111111111111111111111111"),
            metadata_base_uri: String::new(),
            core_collection: None,
        };
        let minter = Minter::new(&config)?;
        let (tree, tree_config) = minter.create_tree(20, 256)?;
        println!("CHULLA_MERKLE_TREE={tree}");
        println!("CHULLA_TREE_CONFIG={tree_config}");
        return Ok(());
    }

    if std::env::args()
        .skip(1)
        .any(|arg| arg == "--create-collection")
    {
        let config = config::SolanaConfig {
            rpc_url: std::env::var("SOLANA_RPC_URL")
                .map_err(|_| String::from("missing SOLANA_RPC_URL"))?,
            fee_payer_keypair: std::env::var("SOLANA_FEE_PAYER_KEYPAIR")
                .map_err(|_| String::from("missing SOLANA_FEE_PAYER_KEYPAIR"))?,
            merkle_tree: String::from("11111111111111111111111111111111"),
            tree_config: String::from("11111111111111111111111111111111"),
            metadata_base_uri: String::new(),
            core_collection: None,
        };
        let minter = Minter::new(&config)?;
        let collection = minter.create_collection()?;
        println!("CHULLA_CORE_COLLECTION={collection}");
        return Ok(());
    }

    let config = Config::from_env()?;
    let bind_addr = config.bind_addr.clone();
    let cors_origins = config.cors_origins.clone();

    let key_bytes = bs58::decode(&config.qr_signing_key)
        .into_vec()
        .map_err(|err| format!("invalid QR signing key: {err}"))?;
    let key_array: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| String::from("QR signing key must be 32 bytes"))?;
    let signing_key = SigningKey::from_bytes(&key_array);

    let minter = match &config.solana {
        Some(solana_config) => Some(Minter::new(solana_config)?),
        None => None,
    };

    let supabase = supabase::Supabase::new(
        config.supabase_url.clone(),
        config.supabase_service_key.clone(),
        config.supabase_anon_key.clone(),
    );
    let das = das::DasClient::from_config(&config);
    let state: SharedState = Arc::new(AppState {
        config,
        supabase,
        signing_key,
        minter,
        das,
    });

    let mut app = Router::new()
        .nest_service("/scanner", ServeDir::new("web/scanner"))
        .merge(routes::router())
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .with_state(state);
    if let Some(cors) = cors_layer(&cors_origins) {
        app = app.layer(cors);
    }
    let listener = tokio::net::TcpListener::bind(&bind_addr)
        .await
        .map_err(|err| format!("failed to bind {bind_addr}: {err}"))?;

    axum::serve(listener, app)
        .await
        .map_err(|err| format!("server failed: {err}"))
}
