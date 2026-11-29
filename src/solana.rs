use crate::{
    das::AssetProofData,
    error::{ApiError, ApiResult},
};
use borsh::BorshDeserialize;
use mpl_account_compression::state::{
    CONCURRENT_MERKLE_TREE_HEADER_SIZE_V1, ConcurrentMerkleTreeHeader, merkle_tree_get_size,
};
use mpl_bubblegum::{
    accounts::TreeConfig,
    instructions::{CreateTreeConfigV2Builder, MintV2Builder, SetNonTransferableV2Builder},
    types::{MetadataArgsV2, TokenStandard},
};
use mpl_core::{
    instructions::CreateCollectionV2Builder,
    types::{BubblegumV2, PermanentFreezeDelegate, Plugin, PluginAuthority, PluginAuthorityPair},
};
use serde::Serialize;
use solana_client::rpc_client::RpcClient;
use solana_commitment_config::CommitmentConfig;
use solana_program3::{
    instruction::Instruction as LegacyInstruction, pubkey::Pubkey as LegacyPubkey,
};
use solana_sdk::{
    instruction::{AccountMeta, Instruction},
    pubkey::Pubkey,
    signature::Keypair,
    signer::Signer,
    transaction::Transaction,
};
use std::str::FromStr;

/// Placeholder para las claves que los comandos de administración no usan.
const UNSET_PUBKEY: &str = "11111111111111111111111111111111";

/// Configuración de Solana: RPC, wallet que paga las transacciones y árbol/colección
/// donde se mintean los boletos.
#[derive(Clone)]
pub struct SolanaConfig {
    pub rpc_url: String,
    pub fee_payer_keypair: String,
    pub merkle_tree: String,
    pub tree_config: String,
    pub metadata_base_uri: String,
    pub core_collection: Option<String>,
}

impl SolanaConfig {
    /// Configuración del servidor. `None` si falta alguna variable: la app arranca sin minteo.
    pub fn from_env() -> Option<Self> {
        let optional = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());

        match (
            std::env::var("SOLANA_RPC_URL"),
            std::env::var("SOLANA_FEE_PAYER_KEYPAIR"),
            std::env::var("CHULLA_MERKLE_TREE"),
            std::env::var("CHULLA_TREE_CONFIG"),
        ) {
            (Ok(rpc_url), Ok(fee_payer_keypair), Ok(merkle_tree), Ok(tree_config)) => Some(Self {
                rpc_url,
                fee_payer_keypair,
                merkle_tree,
                tree_config,
                metadata_base_uri: std::env::var("CHULLA_METADATA_BASE_URI")
                    .unwrap_or_else(|_| "https://example.com/tickets".to_string()),
                core_collection: optional("CHULLA_CORE_COLLECTION"),
            }),
            _ => None,
        }
    }

    /// Configuración mínima para los comandos de administración (`--create-tree`,
    /// `--create-collection`): solo necesitan RPC y wallet pagadora.
    fn admin_from_env() -> Result<Self, String> {
        Ok(Self {
            rpc_url: std::env::var("SOLANA_RPC_URL")
                .map_err(|_| String::from("missing SOLANA_RPC_URL"))?,
            fee_payer_keypair: std::env::var("SOLANA_FEE_PAYER_KEYPAIR")
                .map_err(|_| String::from("missing SOLANA_FEE_PAYER_KEYPAIR"))?,
            merkle_tree: UNSET_PUBKEY.to_string(),
            tree_config: UNSET_PUBKEY.to_string(),
            metadata_base_uri: String::new(),
            core_collection: None,
        })
    }
}

/// Comando `--create-tree`: crea el árbol de Merkle y muestra sus claves.
pub fn run_create_tree() -> Result<(), String> {
    let minter = Minter::new(&SolanaConfig::admin_from_env()?)?;
    let (tree, tree_config) = minter.create_tree(20, 256)?;
    println!("CHULLA_MERKLE_TREE={tree}");
    println!("CHULLA_TREE_CONFIG={tree_config}");
    Ok(())
}

/// Comando `--create-collection`: crea la colección Core y muestra su clave.
pub fn run_create_collection() -> Result<(), String> {
    let minter = Minter::new(&SolanaConfig::admin_from_env()?)?;
    let collection = minter.create_collection()?;
    println!("CHULLA_CORE_COLLECTION={collection}");
    Ok(())
}

pub struct Minter {
    rpc: RpcClient,
    fee_payer: Keypair,
    fee_payer_legacy: LegacyPubkey,
    merkle_tree: LegacyPubkey,
    tree_config: LegacyPubkey,
    metadata_base_uri: String,
    core_collection: Option<LegacyPubkey>,
}

impl Minter {
    pub fn new(config: &SolanaConfig) -> Result<Self, String> {
        let fee_payer = Keypair::try_from_base58_string(&config.fee_payer_keypair)
            .map_err(|err| format!("invalid fee payer keypair: {err}"))?;
        let fee_payer_legacy = legacy_pubkey(&fee_payer.pubkey().to_string())?;
        let merkle_tree = legacy_pubkey(&config.merkle_tree)?;
        let tree_config = legacy_pubkey(&config.tree_config)?;
        let core_collection = config
            .core_collection
            .as_deref()
            .map(legacy_pubkey)
            .transpose()?;

        Ok(Self {
            rpc: RpcClient::new(config.rpc_url.clone()),
            fee_payer,
            fee_payer_legacy,
            merkle_tree,
            tree_config,
            metadata_base_uri: config.metadata_base_uri.clone(),
            core_collection,
        })
    }

    pub fn create_tree(
        &self,
        max_depth: u32,
        max_buffer_size: u32,
    ) -> Result<(String, String), String> {
        let tree = Keypair::new();
        let tree_key = legacy_pubkey(&tree.pubkey().to_string())?;
        let (tree_config, _) = TreeConfig::find_pda(&tree_key);

        let legacy_ix = CreateTreeConfigV2Builder::new()
            .tree_config(tree_config)
            .merkle_tree(tree_key)
            .payer(self.fee_payer_legacy)
            .tree_creator(Some(self.fee_payer_legacy))
            .max_depth(max_depth)
            .max_buffer_size(max_buffer_size)
            .public(true)
            .instruction();

        let mut header = ConcurrentMerkleTreeHeader::try_from_slice(&[0u8; 56])
            .map_err(|err| format!("merkle header failed: {err}"))?;
        header.initialize(max_depth, max_buffer_size, &tree_config, 0);
        let tree_size = merkle_tree_get_size(&header)
            .map_err(|err| format!("merkle tree size failed: {err}"))?;
        let canopy_nodes = 2u64.pow(max_depth.saturating_sub(17) + 1) - 2;
        let space =
            CONCURRENT_MERKLE_TREE_HEADER_SIZE_V1 + tree_size + (canopy_nodes as usize) * 32;

        let payer_pubkey = self.fee_payer.pubkey();
        let lamports = self
            .rpc
            .get_minimum_balance_for_rent_exemption(space)
            .map_err(|err| format!("rent failed: {err}"))?;
        let compression_program =
            modern_pubkey(legacy_pubkey(&mpl_account_compression::id().to_string())?);
        let data = bincode::serialize(&SystemInstruction::CreateAccount {
            lamports,
            space: space as u64,
            owner: compression_program,
        })
        .map_err(|err| format!("create account data failed: {err}"))?;
        let create_ix = Instruction {
            program_id: modern_pubkey(legacy_pubkey("11111111111111111111111111111111")?),
            accounts: vec![
                AccountMeta::new(payer_pubkey, true),
                AccountMeta::new(tree.pubkey(), true),
            ],
            data,
        };
        let blockhash = self
            .rpc
            .get_latest_blockhash()
            .map_err(|err| format!("blockhash failed: {err}"))?;
        let mut transaction = Transaction::new_with_payer(
            &[create_ix, convert_instruction(legacy_ix)],
            Some(&payer_pubkey),
        );
        transaction
            .try_partial_sign(&[&self.fee_payer, &tree], blockhash)
            .map_err(|err| format!("sign failed: {err}"))?;
        self.send_and_confirm(&transaction)
            .map_err(|err| format!("create tree failed: {}", err.message))?;

        Ok((tree.pubkey().to_string(), tree_config.to_string()))
    }

    pub fn create_collection(&self) -> Result<String, String> {
        let collection = Keypair::new();
        let collection_key = legacy_pubkey(&collection.pubkey().to_string())?;
        let plugins = vec![
            PluginAuthorityPair {
                plugin: Plugin::BubblegumV2(BubblegumV2 {}),
                authority: Some(PluginAuthority::UpdateAuthority),
            },
            PluginAuthorityPair {
                plugin: Plugin::PermanentFreezeDelegate(PermanentFreezeDelegate { frozen: false }),
                authority: Some(PluginAuthority::Address {
                    address: self.fee_payer_legacy,
                }),
            },
        ];
        let legacy_ix = CreateCollectionV2Builder::new()
            .collection(collection_key)
            .update_authority(Some(self.fee_payer_legacy))
            .payer(self.fee_payer_legacy)
            .name(String::from("Chulla Tickets"))
            .uri(String::from("https://example.com/chulla/collection.json"))
            .plugins(plugins)
            .instruction();

        let payer_pubkey = self.fee_payer.pubkey();
        let blockhash = self
            .rpc
            .get_latest_blockhash()
            .map_err(|err| format!("blockhash failed: {err}"))?;
        let mut transaction =
            Transaction::new_with_payer(&[convert_instruction(legacy_ix)], Some(&payer_pubkey));
        transaction
            .try_partial_sign(&[&self.fee_payer, &collection], blockhash)
            .map_err(|err| format!("sign failed: {err}"))?;
        self.send_and_confirm(&transaction)
            .map_err(|err| format!("create collection failed: {}", err.message))?;

        Ok(collection.pubkey().to_string())
    }

    pub async fn mint_ticket(
        &self,
        ticket_number: &str,
        owner_wallet: &str,
        event_name: &str,
        mint_nonce: u64,
    ) -> ApiResult<(String, String)> {
        let owner = legacy_pubkey(owner_wallet)
            .map_err(|err| ApiError::bad_request(format!("invalid owner wallet: {err}")))?;
        let asset_id = mpl_bubblegum::utils::get_asset_id(&self.merkle_tree, mint_nonce);

        let metadata = MetadataArgsV2 {
            name: truncate_utf8(&format!("Chulla #{} - {}", ticket_number, event_name), 32),
            symbol: String::from("CHULLA"),
            uri: format!(
                "{}/{}.json",
                self.metadata_base_uri.trim_end_matches('/'),
                ticket_number
            ),
            seller_fee_basis_points: 0,
            primary_sale_happened: true,
            is_mutable: false,
            token_standard: Some(TokenStandard::NonFungible),
            creators: Vec::new(),
            collection: self.core_collection,
        };

        let mut builder = MintV2Builder::new();
        builder
            .tree_config(self.tree_config)
            .payer(self.fee_payer_legacy)
            .tree_creator_or_delegate(Some(self.fee_payer_legacy))
            .leaf_owner(owner)
            .leaf_delegate(Some(owner))
            .merkle_tree(self.merkle_tree)
            .metadata(metadata);
        if self.core_collection.is_some() {
            builder
                .core_collection(self.core_collection)
                .collection_authority(Some(self.fee_payer_legacy));
        }
        let legacy_ix = builder.instruction();

        let payer_pubkey = self.fee_payer.pubkey();
        let blockhash = self
            .rpc
            .get_latest_blockhash()
            .map_err(|err| ApiError::internal(format!("solana blockhash failed: {err}")))?;
        let mut transaction =
            Transaction::new_with_payer(&[convert_instruction(legacy_ix)], Some(&payer_pubkey));
        transaction
            .try_partial_sign(&[&self.fee_payer], blockhash)
            .map_err(|err| ApiError::internal(format!("solana sign failed: {err}")))?;

        let signature = self.send_and_confirm(&transaction)?;
        Ok((signature.to_string(), asset_id.to_string()))
    }

    pub fn set_non_transferable(
        &self,
        owner_wallet: &str,
        proof: AssetProofData,
    ) -> ApiResult<String> {
        let collection = self
            .core_collection
            .ok_or_else(|| ApiError::bad_request("CHULLA_CORE_COLLECTION is not configured"))?;
        let owner = legacy_pubkey(owner_wallet)
            .map_err(|err| ApiError::bad_request(format!("invalid owner wallet: {err}")))?;
        if proof.owner != owner.to_string() {
            return Err(ApiError::bad_request(
                "DAS proof owner does not match ticket owner",
            ));
        }
        if proof.tree != self.merkle_tree.to_string() {
            return Err(ApiError::bad_request(
                "DAS proof tree does not match configured tree",
            ));
        }
        let mut builder = SetNonTransferableV2Builder::new();
        builder
            .tree_config(self.tree_config)
            .payer(self.fee_payer_legacy)
            .authority(Some(self.fee_payer_legacy))
            .leaf_owner(owner)
            .leaf_delegate(Some(owner))
            .merkle_tree(self.merkle_tree)
            .core_collection(collection)
            .root(proof.root)
            .data_hash(proof.data_hash)
            .creator_hash(proof.creator_hash)
            .nonce(proof.nonce)
            .index(proof.index);
        if let Some(hash) = proof.asset_data_hash {
            builder.asset_data_hash(hash);
        }
        if let Some(flags) = proof.flags {
            builder.flags(flags);
        }

        let legacy_ix = builder.instruction();
        let payer_pubkey = self.fee_payer.pubkey();
        let blockhash = self
            .rpc
            .get_latest_blockhash()
            .map_err(|err| ApiError::internal(format!("solana blockhash failed: {err}")))?;
        let mut transaction =
            Transaction::new_with_payer(&[convert_instruction(legacy_ix)], Some(&payer_pubkey));
        transaction
            .try_partial_sign(&[&self.fee_payer], blockhash)
            .map_err(|err| ApiError::internal(format!("solana sign failed: {err}")))?;

        let signature = self.send_and_confirm(&transaction)?;
        Ok(signature.to_string())
    }

    fn send_and_confirm(
        &self,
        transaction: &Transaction,
    ) -> ApiResult<solana_sdk::signature::Signature> {
        let signature = self
            .rpc
            .send_transaction(transaction)
            .map_err(|err| ApiError::internal(format!("solana send failed: {err}")))?;
        let commitment = CommitmentConfig::confirmed();
        self.rpc
            .poll_for_signature_with_commitment(&signature, commitment)
            .map_err(|err| ApiError::internal(format!("solana confirm failed: {err}")))?;
        match self
            .rpc
            .get_signature_status_with_commitment(&signature, commitment)
        {
            Ok(Some(Ok(()))) => Ok(signature),
            Ok(Some(Err(err))) => Err(ApiError::internal(format!(
                "solana transaction failed: {err}"
            ))),
            Ok(None) => Err(ApiError::internal("solana transaction was not confirmed")),
            Err(err) => Err(ApiError::internal(format!("solana confirm failed: {err}"))),
        }
    }
}

fn convert_instruction(legacy_ix: LegacyInstruction) -> Instruction {
    Instruction {
        program_id: modern_pubkey(legacy_ix.program_id),
        accounts: legacy_ix
            .accounts
            .into_iter()
            .map(|account| AccountMeta {
                pubkey: modern_pubkey(account.pubkey),
                is_signer: account.is_signer,
                is_writable: account.is_writable,
            })
            .collect(),
        data: legacy_ix.data,
    }
}

#[derive(Serialize)]
enum SystemInstruction {
    CreateAccount {
        lamports: u64,
        space: u64,
        owner: Pubkey,
    },
}

fn legacy_pubkey(value: &str) -> Result<LegacyPubkey, String> {
    LegacyPubkey::from_str(value).map_err(|err| format!("invalid solana pubkey: {err}"))
}

fn modern_pubkey(value: LegacyPubkey) -> Pubkey {
    Pubkey::from(value.to_bytes())
}

fn truncate_utf8(value: &str, max_bytes: usize) -> String {
    if value.len() <= max_bytes {
        return value.to_string();
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_string()
}
