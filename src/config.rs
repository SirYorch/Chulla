use std::env;

#[derive(Clone)]
pub struct SolanaConfig {
    pub rpc_url: String,
    pub fee_payer_keypair: String,
    pub merkle_tree: String,
    pub tree_config: String,
    pub metadata_base_uri: String,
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
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        let required = |name: &str| env::var(name).map_err(|_| format!("missing env var {name}"));

        let bind_addr = env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:3000".to_string());
        let mock_payments = env::var("CHULLA_MOCK_PAYMENTS")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);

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
        })
    }
}
