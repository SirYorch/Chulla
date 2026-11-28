use crate::{
    config::Config,
    error::{ApiError, ApiResult},
};
use axum::http::StatusCode;
use reqwest::Client;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[derive(Clone)]
pub struct DasClient {
    mode: String,
    url: Option<String>,
    api_key: Option<String>,
    strict: bool,
    max_depth: u32,
    client: Client,
}

#[derive(Clone, Debug)]
pub struct AssetVerification {
    pub source: String,
    pub asset_id: String,
    pub owner: String,
    pub tree: String,
    pub leaf_index: u64,
    pub warning: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AssetProofData {
    pub owner: String,
    pub tree: String,
    pub root: [u8; 32],
    pub data_hash: [u8; 32],
    pub creator_hash: [u8; 32],
    pub asset_data_hash: Option<[u8; 32]>,
    pub flags: Option<u8>,
    pub nonce: u64,
    pub index: u32,
}

#[derive(Deserialize)]
struct RpcError {
    message: String,
}

#[derive(Deserialize)]
struct RpcEnvelope<T> {
    result: Option<T>,
    error: Option<RpcError>,
}

#[derive(Deserialize, Clone)]
struct DasOwnership {
    owner: String,
}

#[derive(Deserialize, Clone)]
struct DasCompression {
    tree: String,
    data_hash: String,
    creator_hash: String,
    asset_data_hash: Option<String>,
    flags: Option<u8>,
    leaf_id: u64,
    burnt: Option<bool>,
}

#[derive(Deserialize, Clone)]
struct DasAsset {
    id: String,
    ownership: DasOwnership,
    compression: DasCompression,
}

#[derive(Deserialize, Clone)]
struct DasProof {
    root: String,
    tree_id: String,
    node_index: u64,
}

impl DasClient {
    pub fn from_config(config: &Config) -> Self {
        Self {
            mode: config.das_mode.to_lowercase(),
            url: config.das_url.clone(),
            api_key: config.helius_api_key.clone(),
            strict: config.das_strict,
            max_depth: config.das_max_depth,
            client: Client::new(),
        }
    }

    pub async fn verify(&self, ticket: &Value) -> ApiResult<AssetVerification> {
        if self.mode == "helius" {
            return self.verify_helius(ticket).await;
        }

        let asset_id = ticket["asset_id"].as_str().unwrap_or("").to_string();
        let owner = ticket["owner_wallet"].as_str().unwrap_or("").to_string();
        let tree = ticket["merkle_tree"].as_str().unwrap_or("").to_string();
        let leaf_index = ticket["mint_nonce"].as_i64().unwrap_or(0).max(0) as u64;
        let warning = if asset_id.is_empty() || tree.is_empty() {
            Some(String::from("mock DAS: ticket has no minted asset data"))
        } else {
            None
        };

        if self.strict && warning.is_some() {
            return Err(ApiError::conflict(
                "asset cannot be verified with mock DAS in strict mode",
            ));
        }

        Ok(AssetVerification {
            source: String::from("mock"),
            asset_id,
            owner,
            tree,
            leaf_index,
            warning,
        })
    }

    pub async fn fetch_proof(&self, asset_id: &str) -> ApiResult<AssetProofData> {
        if self.mode != "helius" {
            return Err(ApiError::bad_request(
                "set DAS_MODE=helius to fetch merkle proofs",
            ));
        }

        let asset: DasAsset = self.rpc("getAsset", json!({ "id": asset_id })).await?;
        let proof: DasProof = self.rpc("getAssetProof", json!({ "id": asset_id })).await?;
        let index = proof
            .node_index
            .checked_sub(1u64 << self.max_depth)
            .ok_or_else(|| ApiError::internal("invalid DAS node index"))?;

        Ok(AssetProofData {
            owner: asset.ownership.owner,
            tree: asset.compression.tree,
            root: decode_hash(&proof.root)?,
            data_hash: decode_hash(&asset.compression.data_hash)?,
            creator_hash: decode_hash(&asset.compression.creator_hash)?,
            asset_data_hash: asset
                .compression
                .asset_data_hash
                .as_deref()
                .map(decode_hash)
                .transpose()?,
            flags: asset.compression.flags,
            nonce: asset.compression.leaf_id,
            index: index
                .try_into()
                .map_err(|_| ApiError::internal("invalid DAS leaf index"))?,
        })
    }

    async fn verify_helius(&self, ticket: &Value) -> ApiResult<AssetVerification> {
        let asset_id = ticket["asset_id"].as_str().unwrap_or("");
        if asset_id.is_empty() {
            return Err(ApiError::conflict("ticket has no asset id"));
        }

        let asset: DasAsset = self.rpc("getAsset", json!({ "id": asset_id })).await?;
        let proof: DasProof = self.rpc("getAssetProof", json!({ "id": asset_id })).await?;
        let owner = ticket["owner_wallet"].as_str().unwrap_or("");
        let tree = ticket["merkle_tree"].as_str().unwrap_or("");
        let mut warnings = Vec::new();

        self.check(
            asset.ownership.owner == owner,
            "DAS owner does not match ticket owner",
            &mut warnings,
        )?;
        self.check(
            asset.compression.tree == tree,
            "DAS tree does not match ticket tree",
            &mut warnings,
        )?;
        self.check(
            proof.tree_id == tree,
            "DAS proof tree does not match ticket tree",
            &mut warnings,
        )?;
        self.check(
            asset.compression.burnt != Some(true),
            "DAS asset is burnt",
            &mut warnings,
        )?;

        if let Some(nonce) = ticket["mint_nonce"].as_i64() {
            self.check(
                asset.compression.leaf_id == nonce.max(0) as u64,
                "DAS leaf index does not match ticket mint nonce",
                &mut warnings,
            )?;
        }

        let index = proof
            .node_index
            .checked_sub(1u64 << self.max_depth)
            .ok_or_else(|| ApiError::internal("invalid DAS node index"))?;
        self.check(
            index == asset.compression.leaf_id,
            "DAS proof index does not match asset leaf index",
            &mut warnings,
        )?;

        Ok(AssetVerification {
            source: String::from("helius"),
            asset_id: asset.id,
            owner: asset.ownership.owner,
            tree: asset.compression.tree,
            leaf_index: asset.compression.leaf_id,
            warning: if warnings.is_empty() {
                None
            } else {
                Some(warnings.join("; "))
            },
        })
    }

    fn check(&self, condition: bool, message: &str, warnings: &mut Vec<String>) -> ApiResult<()> {
        if condition {
            return Ok(());
        }
        if self.strict {
            return Err(ApiError::conflict(message));
        }
        warnings.push(message.to_string());
        Ok(())
    }

    async fn rpc<T: DeserializeOwned>(&self, method: &str, params: Value) -> ApiResult<T> {
        let url = self
            .url
            .clone()
            .ok_or_else(|| ApiError::internal("missing DAS_URL for Helius mode"))?;
        let mut request = self.client.post(url).json(&json!({
            "jsonrpc": "2.0",
            "id": "1",
            "method": method,
            "params": params,
        }));
        if let Some(api_key) = &self.api_key {
            request = request.query(&[("api-key", api_key)]);
        }

        let response = request
            .send()
            .await
            .map_err(|err| ApiError::internal(format!("DAS request failed: {err}")))?;
        let envelope: RpcEnvelope<T> = response
            .json()
            .await
            .map_err(|err| ApiError::internal(format!("invalid DAS response: {err}")))?;

        if let Some(error) = envelope.error {
            return Err(ApiError::upstream(StatusCode::BAD_GATEWAY, error.message));
        }

        envelope
            .result
            .ok_or_else(|| ApiError::internal("DAS response had no result"))
    }
}

fn decode_hash(value: &str) -> ApiResult<[u8; 32]> {
    let bytes = bs58::decode(value)
        .into_vec()
        .map_err(|_| ApiError::internal("invalid DAS hash encoding"))?;
    bytes
        .try_into()
        .map_err(|_| ApiError::internal("invalid DAS hash length"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(das_strict: bool) -> Config {
        Config {
            bind_addr: String::from("127.0.0.1:3000"),
            supabase_url: String::from("https://example.supabase.co"),
            supabase_service_key: String::from("key"),
            supabase_anon_key: String::from("anon"),
            qr_signing_key: String::from("seed"),
            payment_webhook_secret: String::from("secret"),
            mock_payments: true,
            solana: None,
            das_mode: String::from("mock"),
            das_url: Some(String::from("https://example.com")),
            helius_api_key: None,
            das_strict,
            das_max_depth: 20,
            soulbound: false,
            offline_qr_ttl_secs: 86400,
            payment_receiver: None,
            payment_rpc_url: String::from("https://api.devnet.solana.com"),
            sol_usd_rate: 180.0,
            mock_chain: true,
            cors_origins: Vec::new(),
        }
    }

    #[tokio::test]
    async fn mock_das_verifies_minted_ticket() {
        let client = DasClient::from_config(&config(false));
        let ticket = json!({
            "asset_id": "asset-1",
            "owner_wallet": "owner-1",
            "merkle_tree": "tree-1",
            "mint_nonce": 7,
        });
        let result = client.verify(&ticket).await.unwrap();
        assert_eq!(result.source, "mock");
        assert_eq!(result.asset_id, "asset-1");
        assert_eq!(result.leaf_index, 7);
        assert!(result.warning.is_none());
    }

    #[tokio::test]
    async fn strict_mock_das_rejects_unminted_ticket() {
        let client = DasClient::from_config(&config(true));
        let ticket = json!({
            "asset_id": null,
            "owner_wallet": "owner-1",
            "merkle_tree": null,
            "mint_nonce": 0,
        });
        assert!(client.verify(&ticket).await.is_err());
    }

    #[tokio::test]
    async fn fetch_proof_requires_helius_mode() {
        let client = DasClient::from_config(&config(false));
        assert!(client.fetch_proof("asset-1").await.is_err());
    }
}
