use std::env;

#[derive(Clone)]
pub struct SolanaConfig {
    pub rpc_url: String,
    pub fee_payer_keypair: String,
    pub merkle_tree: String,
    pub tree_config: String,
    pub metadata_base_uri: String,
    pub core_collection: Option<String>,
}

#[derive(Clone)]
pub struct Config {
    pub bind_addr: String,
    pub supabase_url: String,
    pub supabase_service_key: String,
    pub supabase_anon_key: String,
    pub qr_signing_key: String,
    pub payment_webhook_secret: String,
    pub mock_payments: bool,
    pub solana: Option<SolanaConfig>,
    pub das_mode: String,
    pub das_url: Option<String>,
    pub helius_api_key: Option<String>,
    pub das_strict: bool,
    pub das_max_depth: u32,
    pub soulbound: bool,
    pub offline_qr_ttl_secs: i64,
    /// Orígenes permitidos por CORS (`CHULLA_CORS_ORIGINS`, separados por coma; `*` = todos).
    pub cors_origins: Vec<String>,
    /// Wallet de la plataforma que recibe los pagos en SOL (`CHULLA_PAYMENT_RECEIVER`).
    pub payment_receiver: Option<String>,
    /// RPC donde se verifican las transferencias (`CHULLA_PAYMENT_RPC_URL`; por defecto devnet).
    pub payment_rpc_url: String,
    /// Precio de referencia de 1 SOL en USD (`CHULLA_SOL_USD_RATE`). Debe coincidir con la app.
    pub sol_usd_rate: f64,
    /// Simula la verificación on-chain de pagos (`CHULLA_MOCK_CHAIN=true`): confirm acepta
    /// cualquier firma no repetida. Solo para pruebas end-to-end sin SOL real.
    pub mock_chain: bool,
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let required = |name: &str| env::var(name).map_err(|_| format!("missing env var {name}"));
        let optional = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        let flag = |name: &str| {
            env::var(name)
                .map(|value| value == "true" || value == "1")
                .unwrap_or(false)
        };
        let number = |name: &str, default: i64| {
            env::var(name)
                .ok()
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(default)
        };

        let bind_addr = env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:3000".to_string());
        let mock_payments = flag("CHULLA_MOCK_PAYMENTS");

        let solana = match (
            env::var("SOLANA_RPC_URL"),
            env::var("SOLANA_FEE_PAYER_KEYPAIR"),
            env::var("CHULLA_MERKLE_TREE"),
            env::var("CHULLA_TREE_CONFIG"),
        ) {
            (Ok(rpc_url), Ok(fee_payer_keypair), Ok(merkle_tree), Ok(tree_config)) => {
                Some(SolanaConfig {
                    rpc_url,
                    fee_payer_keypair,
                    merkle_tree,
                    tree_config,
                    metadata_base_uri: env::var("CHULLA_METADATA_BASE_URI")
                        .unwrap_or_else(|_| "https://example.com/tickets".to_string()),
                    core_collection: optional("CHULLA_CORE_COLLECTION"),
                })
            }
            _ => None,
        };

        Ok(Self {
            bind_addr,
            supabase_url: required("SUPABASE_URL")?.trim_end_matches('/').to_string(),
            supabase_service_key: required("SUPABASE_SERVICE_KEY")?,
            supabase_anon_key: required("SUPABASE_ANON_KEY")?,
            qr_signing_key: required("CHULLA_QR_SIGNING_KEY")?,
            payment_webhook_secret: required("CHULLA_PAYMENT_WEBHOOK_SECRET")?,
            mock_payments,
            solana,
            das_mode: env::var("DAS_MODE").unwrap_or_else(|_| "mock".to_string()),
            das_url: optional("DAS_URL"),
            helius_api_key: optional("HELIUS_API_KEY"),
            das_strict: flag("DAS_STRICT"),
            das_max_depth: number("DAS_MAX_DEPTH", 20) as u32,
            soulbound: flag("CHULLA_SOULBOUND"),
            offline_qr_ttl_secs: number("CHULLA_OFFLINE_QR_TTL_SECS", 86400),
            cors_origins: optional("CHULLA_CORS_ORIGINS")
                .map(|value| {
                    value
                        .split(',')
                        .map(|origin| origin.trim().to_string())
                        .filter(|origin| !origin.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            payment_receiver: optional("CHULLA_PAYMENT_RECEIVER"),
            payment_rpc_url: optional("CHULLA_PAYMENT_RPC_URL")
                .unwrap_or_else(|| String::from("https://api.devnet.solana.com")),
            sol_usd_rate: optional("CHULLA_SOL_USD_RATE")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|rate| *rate > 0.0)
                .unwrap_or(180.0),
            mock_chain: flag("CHULLA_MOCK_CHAIN"),
        })
    }
}
