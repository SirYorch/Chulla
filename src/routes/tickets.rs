use crate::{
    auth::AuthUser,
    error::{ApiError, ApiResult},
    payments,
    routes::events::{ensure_organizer, load_event},
    state::SharedState,
    supabase::{eq, first_row},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

/// Máximo de boletos por compra en una sola petición.
const MAX_CHECKOUT_QUANTITY: u32 = 10;

#[derive(Deserialize)]
pub struct CheckoutRequest {
    pub event_id: String,
    pub idempotency_key: String,
    /// Cantidad de boletos (1..=10). Ausente = 1.
    #[serde(default)]
    pub quantity: Option<u32>,
}

#[derive(Deserialize)]
pub struct PaymentWebhook {
    pub idempotency_key: String,
    pub external_id: Option<String>,
    pub status: String,
    pub amount_cents: i64,
    pub currency: String,
}

#[derive(Deserialize)]
pub struct QrRequest {
    pub ts: i64,
    pub nonce: u64,
    #[serde(default)]
    pub ttl_seconds: Option<i64>,
}

#[derive(Deserialize)]
pub struct CheckinRequest {
    pub qr: String,
}

#[derive(Deserialize)]
pub struct SnapshotQuery {
    event_id: String,
}

#[derive(Deserialize)]
pub struct ScannerDeviceRequest {
    event_id: String,
    label: String,
    public_key: String,
}

#[derive(Deserialize)]
struct OfflineCheckinRequest {
    device_id: String,
    event_id: String,
    snapshot_version: String,
    results: Vec<OfflineCheckinItem>,
}

#[derive(Deserialize)]
struct OfflineCheckinItem {
    ticket_id: String,
    qr: String,
}

#[derive(Serialize, Deserialize)]
struct QrPayload {
    t: String,
    e: String,
    ts: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exp: Option<i64>,
    n: u64,
}

#[derive(Serialize, Deserialize)]
struct SnapshotTicket {
    id: String,
    ticket_number: String,
    event_id: String,
    owner_wallet: String,
    asset_id: Option<String>,
    mint_nonce: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct SnapshotPayload {
    v: u8,
    event_id: String,
    generated_at: i64,
    tickets: Vec<SnapshotTicket>,
}

pub async fn checkout(
    State(state): State<SharedState>,
    user: AuthUser,
    Json(body): Json<CheckoutRequest>,
) -> ApiResult<Json<Value>> {
    if body.idempotency_key.trim().is_empty() || body.idempotency_key.len() > 128 {
        return Err(ApiError::bad_request("invalid idempotency_key"));
    }
    let quantity = body.quantity.unwrap_or(1);
    if !(1..=MAX_CHECKOUT_QUANTITY).contains(&quantity) {
        return Err(ApiError::bad_request(format!(
            "quantity must be between 1 and {MAX_CHECKOUT_QUANTITY}"
        )));
    }

    let event = load_event(&state, &body.event_id).await?;
    let status = event["status"].as_str().unwrap_or("");
    if status != "on_sale" && status != "active" {
        return Err(ApiError::bad_request("event is not on sale"));
    }

    let profile = first_row(
        state
            .supabase
            .query("profiles", &[eq("id", &user.id)])
            .await?,
    )
    .await?;
    let wallet = profile["wallet_address"].as_str().unwrap_or("").to_string();
    if state.minter.is_some() && wallet.is_empty() {
        return Err(ApiError::bad_request("user has no linked wallet"));
    }

    let price_cents = event["price_cents"].as_i64().unwrap_or(0);
    let currency = event["currency"].as_str().unwrap_or("USD").to_string();

    // Con pagos reales el usuario paga desde su wallet: necesita wallet vinculada y
    // la plataforma necesita su wallet receptora configurada.
    let receiver =
        if state.config.mock_payments {
            None
        } else {
            if wallet.is_empty() {
                return Err(ApiError::bad_request("link a Solana wallet before buying"));
            }
            Some(
                state.config.payment_receiver.clone().ok_or_else(|| {
                    ApiError::internal("CHULLA_PAYMENT_RECEIVER is not configured")
                })?,
            )
        };

    // Cada unidad tiene su propia clave derivada: reintentar la compra completa
    // devuelve los mismos boletos (idempotente).
    let mut tickets = Vec::with_capacity(quantity as usize);
    let mut payments = Vec::with_capacity(quantity as usize);
    for index in 0..quantity {
        let key = if index == 0 {
            body.idempotency_key.clone()
        } else {
            format!("{}#{index}", body.idempotency_key)
        };
        let issued = issue_one(
            &state,
            &body.event_id,
            &user.id,
            &wallet,
            &key,
            price_cents,
            &currency,
        )
        .await?;
        tickets.push(issued["ticket"].clone());
        payments.push(issued["payment"].clone());
    }

    // Con pagos reales, la app manda una sola transferencia por el total y luego
    // confirma su firma con POST /api/v1/payments/confirm.
    let payment_request = match receiver {
        None => Value::Null,
        Some(receiver) => {
            let mut lamports = 0u64;
            let mut payment_ids = Vec::with_capacity(payments.len());
            for payment in &payments {
                let cents = payment["amount_cents"].as_i64().unwrap_or(0);
                lamports += payments::lamports_for_cents(cents, state.config.sol_usd_rate);
                payment_ids.push(payment["id"].clone());
            }
            json!({
                "receiver": receiver,
                "amount_lamports": lamports,
                "amount_sol": payments::sol_string(lamports),
                "payment_ids": payment_ids,
            })
        }
    };

    Ok(Json(json!({
        "ticket": tickets.first().cloned().unwrap_or(Value::Null),
        "payment": payments.first().cloned().unwrap_or(Value::Null),
        "tickets": tickets,
        "payments": payments,
        "payment_request": payment_request,
    })))
}

#[derive(Deserialize)]
pub struct ConfirmPaymentsRequest {
    pub payment_ids: Vec<String>,
    /// Firma de la transacción de transferencia en Solana.
    pub signature: String,
}

/// Verifica en la cadena la transferencia de SOL que cubre los pagos pendientes y los
/// marca como pagados. Solo acepta transferencias firmadas por la wallet vinculada.
pub async fn confirm_payments(
    State(state): State<SharedState>,
    user: AuthUser,
    Json(body): Json<ConfirmPaymentsRequest>,
) -> ApiResult<Json<Value>> {
    if body.payment_ids.is_empty() || body.payment_ids.len() > MAX_CHECKOUT_QUANTITY as usize {
        return Err(ApiError::bad_request("payment_ids must have 1 to 10 items"));
    }
    let signature = body.signature.trim();
    if signature.is_empty() || signature.len() > 128 {
        return Err(ApiError::bad_request("invalid transaction signature"));
    }
    let receiver = state
        .config
        .payment_receiver
        .clone()
        .ok_or_else(|| ApiError::internal("CHULLA_PAYMENT_RECEIVER is not configured"))?;

    let profile = first_row(
        state
            .supabase
            .query("profiles", &[eq("id", &user.id)])
            .await?,
    )
    .await?;
    let wallet = profile["wallet_address"].as_str().unwrap_or("").to_string();
    if wallet.is_empty() {
        return Err(ApiError::bad_request("link a Solana wallet before paying"));
    }

    // Revisa que cada pago sea del usuario y siga pendiente; suma lo que debe pagarse.
    let mut total_lamports = 0u64;
    for payment_id in &body.payment_ids {
        let payment = first_row(
            state
                .supabase
                .query("payments", &[eq("id", payment_id)])
                .await?,
        )
        .await?;
        let ticket = first_row(
            state
                .supabase
                .query("tickets", &[eq("payment_id", payment_id)])
                .await?,
        )
        .await?;
        if ticket["owner_id"].as_str() != Some(user.id.as_str()) {
            return Err(ApiError::forbidden("payment belongs to another user"));
        }
        if payment["status"].as_str() != Some("pending") {
            return Err(ApiError::conflict("payment is not pending"));
        }
        let cents = payment["amount_cents"].as_i64().unwrap_or(0);
        total_lamports += payments::lamports_for_cents(cents, state.config.sol_usd_rate);
    }

    // Una firma solo puede usarse una vez.
    let used = state
        .supabase
        .query("payments", &[eq("external_id", signature)])
        .await?;
    if !used.is_empty() {
        return Err(ApiError::conflict("transaction signature already used"));
    }

    if !state.config.mock_chain {
        let transaction =
            payments::fetch_transaction(&state.config.payment_rpc_url, signature).await?;
        payments::check_transfer(&transaction, &wallet, &receiver, total_lamports)?;
    }

    let mut confirmed = Vec::with_capacity(body.payment_ids.len());
    for payment_id in &body.payment_ids {
        confirmed.push(finalize_payment(&state, payment_id, Some(signature.to_string())).await?);
    }
    Ok(Json(json!({ "payments": confirmed })))
}

async fn issue_one(
    state: &SharedState,
    event_id: &str,
    owner_id: &str,
    wallet: &str,
    idempotency_key: &str,
    price_cents: i64,
    currency: &str,
) -> ApiResult<Value> {
    let digest = Sha256::digest(idempotency_key.as_bytes());
    let ticket_number = format!("CH-{}", &hex(&digest)[..8]);
    let result = state
        .supabase
        .rpc(
            "issue_ticket",
            &json!({
                "p_event_id": event_id,
                "p_owner_id": owner_id,
                "p_owner_wallet": wallet,
                "p_payment_id": null,
                "p_idempotency_key": idempotency_key,
                "p_ticket_number": ticket_number,
                "p_price_cents": price_cents,
                "p_currency": currency,
            }),
        )
        .await
        .map_err(map_rpc_error)?;
    let payment_id = result["payment"]["id"]
        .as_str()
        .ok_or_else(|| ApiError::internal("payment id missing"))?
        .to_string();

    if state.config.mock_payments {
        finalize_payment(state, &payment_id, None).await?;
    }

    checkout_response(state, &result["payment"]).await
}

async fn checkout_response(state: &SharedState, payment: &Value) -> ApiResult<Value> {
    let payment_id = payment["id"].as_str().unwrap_or("");
    let payment = first_row(
        state
            .supabase
            .query("payments", &[eq("id", payment_id)])
            .await?,
    )
    .await?;
    let tickets = state
        .supabase
        .query("tickets", &[eq("payment_id", payment_id)])
        .await?;
    let ticket = first_row(tickets).await?;
    Ok(json!({ "ticket": ticket, "payment": payment }))
}

pub async fn payment_webhook(
    State(state): State<SharedState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let provided = headers
        .get("x-chulla-signature")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("missing webhook signature"))?;
    let mut mac = Hmac::<Sha256>::new_from_slice(state.config.payment_webhook_secret.as_bytes())
        .map_err(|_| ApiError::internal("invalid webhook secret"))?;
    mac.update(&body);
    let expected = hex(&mac.finalize().into_bytes());
    if provided != expected {
        return Err(ApiError::unauthorized("invalid webhook signature"));
    }

    let payload: PaymentWebhook = serde_json::from_slice(&body)
        .map_err(|err| ApiError::bad_request(format!("invalid webhook payload: {err}")))?;
    if !matches!(payload.status.as_str(), "paid" | "failed" | "refunded") {
        return Err(ApiError::bad_request("unsupported payment status"));
    }

    let payment = first_row(
        state
            .supabase
            .query(
                "payments",
                &[eq("idempotency_key", &payload.idempotency_key)],
            )
            .await?,
    )
    .await?;
    if payment["amount_cents"].as_i64() != Some(payload.amount_cents)
        || payment["currency"].as_str() != Some(payload.currency.as_str())
    {
        return Err(ApiError::bad_request("payment amount or currency mismatch"));
    }

    let payment_id = payment["id"]
        .as_str()
        .ok_or_else(|| ApiError::internal("payment id missing"))?
        .to_string();

    match payload.status.as_str() {
        "paid" => {
            finalize_payment(&state, &payment_id, payload.external_id).await?;
        }
        "failed" | "refunded" => {
            let _ = state
                .supabase
                .update(
                    "payments",
                    &[eq("id", &payment_id)],
                    &json!({ "status": payload.status }),
                )
                .await?;
            let _ = state
                .supabase
                .update(
                    "tickets",
                    &[eq("payment_id", &payment_id)],
                    &json!({ "state": "cancelled" }),
                )
                .await?;
        }
        _ => unreachable!(),
    }

    Ok(Json(json!({ "ok": true })))
}

async fn finalize_payment(
    state: &SharedState,
    payment_id: &str,
    external_id: Option<String>,
) -> ApiResult<Value> {
    let ticket = first_row(
        state
            .supabase
            .query("tickets", &[eq("payment_id", payment_id)])
            .await?,
    )
    .await?;
    let ticket_id = ticket["id"].as_str().unwrap_or("").to_string();
    if ticket["state"].as_str() == Some("issued") {
        let mut ticket_patch = json!({ "state": "valid" });
        let mut mint_signature = None;
        let mut soulbound_signature = None;

        if let Some(minter) = &state.minter {
            let event_id = ticket["event_id"].as_str().unwrap_or("");
            let event = first_row(
                state
                    .supabase
                    .query("events", &[eq("id", event_id)])
                    .await?,
            )
            .await?;
            let owner_wallet = ticket["owner_wallet"].as_str().unwrap_or("");
            let mint_nonce = ticket["mint_nonce"].as_i64().unwrap_or(0).max(0) as u64;
            let (signature, asset_id) = minter
                .mint_ticket(
                    ticket["ticket_number"].as_str().unwrap_or("ticket"),
                    owner_wallet,
                    event["name"].as_str().unwrap_or("event"),
                    mint_nonce,
                )
                .await?;
            if state.config.soulbound {
                if state.config.das_mode.to_lowercase() != "helius" {
                    return Err(ApiError::bad_request(
                        "CHULLA_SOULBOUND requires DAS_MODE=helius",
                    ));
                }
                let proof = state.das.fetch_proof(&asset_id).await?;
                soulbound_signature = Some(minter.set_non_transferable(owner_wallet, proof)?);
                ticket_patch["asset_id_source"] = json!("bubblegum-v2");
            } else {
                ticket_patch["asset_id_source"] = json!("derived");
            }
            ticket_patch["asset_id"] = json!(asset_id);
            ticket_patch["mint_nonce"] = json!(mint_nonce);
            ticket_patch["mint_tx_signature"] = json!(signature);
            ticket_patch["merkle_tree"] = json!(
                state
                    .config
                    .solana
                    .as_ref()
                    .map(|config| config.merkle_tree.clone())
            );
            mint_signature = Some(signature);
        }

        let _ = state
            .supabase
            .update("tickets", &[eq("id", &ticket_id)], &ticket_patch)
            .await?;
        state
            .supabase
            .insert_many(
                "audit_logs",
                &[json!({
                    "event_id": ticket["event_id"],
                    "ticket_id": ticket_id,
                    "action": if mint_signature.is_some() { "mint" } else { "issue" },
                    "result": "ok",
                    "metadata": {
                        "signature": mint_signature,
                        "soulbound_signature": soulbound_signature
                    }
                })],
            )
            .await?;
    }

    let mut patch = json!({ "status": "paid" });
    if let Some(external_id) = external_id {
        patch["external_id"] = json!(external_id);
    }
    let updated_payment = first_row(
        state
            .supabase
            .update("payments", &[eq("id", payment_id)], &patch)
            .await?,
    )
    .await?;

    Ok(updated_payment)
}

/// Boletos del usuario con el evento embebido (nombre, recinto, banner, fechas).
pub async fn my_tickets(
    State(state): State<SharedState>,
    user: AuthUser,
) -> ApiResult<Json<Value>> {
    let tickets = state
        .supabase
        .query(
            "tickets",
            &[
                eq("owner_id", &user.id),
                ("select", String::from("*,events(*)")),
                ("order", String::from("created_at.desc")),
            ],
        )
        .await?;
    Ok(Json(json!(tickets)))
}

pub async fn get_ticket(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ticket = first_row(
        state
            .supabase
            .query(
                "tickets",
                &[eq("id", &id), ("select", String::from("*,events(*)"))],
            )
            .await?,
    )
    .await?;
    if ticket["owner_id"].as_str() != Some(&user.id) && user.role != "admin" {
        return Err(ApiError::forbidden("ticket belongs to another user"));
    }
    Ok(Json(ticket))
}

/// Solicitud de pago de un boleto pendiente: la app la usa para pagar desde el detalle
/// del boleto. Solo el dueño puede verla; si el pago ya está hecho responde 409.
pub async fn payment_request_for_ticket(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let receiver = state
        .config
        .payment_receiver
        .clone()
        .ok_or_else(|| ApiError::internal("CHULLA_PAYMENT_RECEIVER is not configured"))?;
    let ticket = first_row(state.supabase.query("tickets", &[eq("id", &id)]).await?).await?;
    if ticket["owner_id"].as_str() != Some(user.id.as_str()) {
        return Err(ApiError::forbidden("ticket belongs to another user"));
    }
    let payment_id = ticket["payment_id"]
        .as_str()
        .ok_or_else(|| ApiError::bad_request("ticket has no payment"))?
        .to_string();
    let payment = first_row(
        state
            .supabase
            .query("payments", &[eq("id", &payment_id)])
            .await?,
    )
    .await?;
    if payment["status"].as_str() != Some("pending") {
        return Err(ApiError::conflict("payment is not pending"));
    }
    let cents = payment["amount_cents"].as_i64().unwrap_or(0);
    let lamports = payments::lamports_for_cents(cents, state.config.sol_usd_rate);
    Ok(Json(json!({
        "receiver": receiver,
        "amount_lamports": lamports,
        "amount_sol": payments::sol_string(lamports),
        "payment_ids": [payment_id],
    })))
}

pub async fn sign_qr(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<QrRequest>,
) -> ApiResult<Json<Value>> {
    let ttl = body.ttl_seconds.unwrap_or(60);
    if ttl <= 0 || ttl > state.config.offline_qr_ttl_secs {
        return Err(ApiError::bad_request("unsupported ttl_seconds"));
    }
    if (now_secs() - body.ts).abs() > 60 {
        return Err(ApiError::bad_request("timestamp outside accepted window"));
    }

    let ticket = first_row(state.supabase.query("tickets", &[eq("id", &id)]).await?).await?;
    if ticket["owner_id"].as_str() != Some(&user.id) {
        return Err(ApiError::forbidden("ticket belongs to another user"));
    }
    if ticket["state"].as_str() != Some("valid") {
        return Err(ApiError::conflict("ticket is not valid"));
    }

    let exp = (ttl > 60).then_some(body.ts + ttl);
    let version = if exp.is_some() { "v2" } else { "v1" };
    let payload = QrPayload {
        t: id,
        e: ticket["event_id"].as_str().unwrap_or("").to_string(),
        ts: body.ts,
        exp,
        n: body.nonce,
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|err| ApiError::internal(format!("failed to encode qr payload: {err}")))?;
    let signature = state.signing_key.sign(&bytes);
    let qr = format!(
        "chulla:{version}:{}.{}",
        bs58::encode(&bytes).into_string(),
        bs58::encode(signature.to_bytes()).into_string()
    );

    Ok(Json(json!({ "qr": qr, "valid_until": body.ts + ttl })))
}

pub async fn qr_public_key(State(state): State<SharedState>) -> Json<Value> {
    let public_key = state.signing_key.verifying_key();
    Json(json!({
        "version": 1,
        "public_key": bs58::encode(public_key.to_bytes()).into_string()
    }))
}

pub async fn checkin_snapshot(
    State(state): State<SharedState>,
    user: AuthUser,
    Query(query): Query<SnapshotQuery>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &query.event_id).await?;
    ensure_organizer(&event, &user)?;
    let rows = state
        .supabase
        .query(
            "tickets",
            &[eq("event_id", &query.event_id), eq("state", "valid")],
        )
        .await?;
    let generated_at = now_secs();
    let tickets = rows
        .iter()
        .map(|ticket| SnapshotTicket {
            id: ticket["id"].as_str().unwrap_or("").to_string(),
            ticket_number: ticket["ticket_number"].as_str().unwrap_or("").to_string(),
            event_id: ticket["event_id"].as_str().unwrap_or("").to_string(),
            owner_wallet: ticket["owner_wallet"].as_str().unwrap_or("").to_string(),
            asset_id: ticket["asset_id"].as_str().map(str::to_string),
            mint_nonce: ticket["mint_nonce"].as_i64(),
        })
        .collect();
    let payload = SnapshotPayload {
        v: 1,
        event_id: query.event_id,
        generated_at,
        tickets,
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|err| ApiError::internal(format!("failed to encode snapshot: {err}")))?;
    let signature = state.signing_key.sign(&bytes);
    let snapshot = format!(
        "chulla-snapshot:v1:{}.{}",
        bs58::encode(&bytes).into_string(),
        bs58::encode(signature.to_bytes()).into_string()
    );

    Ok(Json(json!({
        "version": 1,
        "generated_at": generated_at,
        "ticket_count": payload.tickets.len(),
        "snapshot": snapshot
    })))
}

pub async fn register_scanner(
    State(state): State<SharedState>,
    user: AuthUser,
    Json(body): Json<ScannerDeviceRequest>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &body.event_id).await?;
    ensure_organizer(&event, &user)?;
    if body.label.trim().is_empty() || body.label.len() > 128 {
        return Err(ApiError::bad_request("invalid device label"));
    }
    let key_bytes = bs58::decode(&body.public_key)
        .into_vec()
        .map_err(|_| ApiError::bad_request("invalid device public key encoding"))?;
    let key_array: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| ApiError::bad_request("invalid device public key length"))?;
    VerifyingKey::from_bytes(&key_array)
        .map_err(|_| ApiError::bad_request("invalid device public key"))?;

    let device = state
        .supabase
        .insert(
            "scanner_devices",
            &json!({
                "event_id": body.event_id,
                "label": body.label,
                "public_key": body.public_key,
            }),
        )
        .await?;
    Ok(Json(device))
}

pub async fn checkin(
    State(state): State<SharedState>,
    user: AuthUser,
    Json(body): Json<CheckinRequest>,
) -> ApiResult<Json<Value>> {
    let payload = parse_qr(&state.signing_key, &body.qr)?;
    validate_qr_window(&payload)?;
    let event = load_event(&state, &payload.e).await?;
    ensure_organizer(&event, &user)?;

    let ticket = first_row(
        state
            .supabase
            .query("tickets", &[eq("id", &payload.t)])
            .await?,
    )
    .await?;
    if ticket["event_id"].as_str() != Some(payload.e.as_str()) {
        return Err(ApiError::bad_request("qr event mismatch"));
    }
    if ticket["state"].as_str() != Some("valid") {
        return Err(ApiError::conflict("ticket already used or cancelled"));
    }
    let verification = state.das.verify(&ticket).await?;
    let metadata = json!({
        "ts": payload.ts,
        "nonce": payload.n,
        "das_source": verification.source,
        "das_asset_id": verification.asset_id,
        "das_owner": verification.owner,
        "das_tree": verification.tree,
        "das_leaf_index": verification.leaf_index,
        "das_warning": verification.warning,
        "offline": false,
    });
    let result = state
        .supabase
        .rpc(
            "claim_ticket",
            &json!({
                "p_ticket_id": payload.t,
                "p_event_id": payload.e,
                "p_qr_nonce": payload.n as i64,
                "p_device_id": null,
                "p_snapshot_version": null,
                "p_metadata": metadata,
            }),
        )
        .await
        .map_err(map_rpc_error)?;

    Ok(Json(json!({
        "ok": true,
        "ticket_number": result["ticket_number"],
        "event_id": result["event_id"],
        "nonce": result["nonce"],
    })))
}

pub async fn offline_checkin(
    State(state): State<SharedState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let provided = headers
        .get("x-chulla-device-signature")
        .and_then(|value| value.to_str().ok());
    let request: OfflineCheckinRequest = serde_json::from_slice(&body)
        .map_err(|err| ApiError::bad_request(format!("invalid offline check-in body: {err}")))?;
    let device = first_row(
        state
            .supabase
            .query("scanner_devices", &[eq("id", &request.device_id)])
            .await?,
    )
    .await?;
    let public_key = device["public_key"].as_str().unwrap_or("");
    verify_device_signature(public_key, &body, provided)?;
    if device["event_id"].as_str() != Some(request.event_id.as_str()) {
        return Err(ApiError::forbidden("device is assigned to another event"));
    }

    let mut results = Vec::new();
    for item in &request.results {
        let outcome = process_offline_item(&state, &request, item).await;
        results.push(match outcome {
            Ok(value) => value,
            Err(error) => json!({
                "ticket_id": item.ticket_id,
                "ok": false,
                "error": error.message,
            }),
        });
    }

    Ok(Json(json!({ "ok": true, "results": results })))
}

async fn process_offline_item(
    state: &SharedState,
    request: &OfflineCheckinRequest,
    item: &OfflineCheckinItem,
) -> ApiResult<Value> {
    let payload = parse_qr(&state.signing_key, &item.qr)?;
    validate_qr_window(&payload)?;
    if payload.t != item.ticket_id {
        return Err(ApiError::bad_request("qr ticket id mismatch"));
    }
    if payload.e != request.event_id {
        return Err(ApiError::bad_request("qr event mismatch"));
    }

    let ticket = first_row(
        state
            .supabase
            .query("tickets", &[eq("id", &payload.t)])
            .await?,
    )
    .await?;
    let verification = state.das.verify(&ticket).await?;
    let metadata = json!({
        "ts": payload.ts,
        "nonce": payload.n,
        "das_source": verification.source,
        "das_asset_id": verification.asset_id,
        "das_owner": verification.owner,
        "das_tree": verification.tree,
        "das_leaf_index": verification.leaf_index,
        "das_warning": verification.warning,
        "offline": true,
    });
    let result = state
        .supabase
        .rpc(
            "claim_ticket",
            &json!({
                "p_ticket_id": payload.t,
                "p_event_id": payload.e,
                "p_qr_nonce": payload.n as i64,
                "p_device_id": request.device_id,
                "p_snapshot_version": request.snapshot_version,
                "p_metadata": metadata,
            }),
        )
        .await
        .map_err(map_rpc_error)?;

    Ok(json!({
        "ticket_id": payload.t,
        "ok": true,
        "ticket_number": result["ticket_number"],
        "event_id": result["event_id"],
        "nonce": result["nonce"],
    }))
}

fn verify_device_signature(public_key: &str, body: &[u8], provided: Option<&str>) -> ApiResult<()> {
    let provided = provided.ok_or_else(|| ApiError::unauthorized("missing device signature"))?;
    let signature_bytes = bs58::decode(provided)
        .into_vec()
        .map_err(|_| ApiError::unauthorized("invalid device signature encoding"))?;
    let signature_array: [u8; 64] = signature_bytes
        .try_into()
        .map_err(|_| ApiError::unauthorized("invalid device signature length"))?;
    let signature = Signature::from_bytes(&signature_array);

    let key_bytes = bs58::decode(public_key)
        .into_vec()
        .map_err(|_| ApiError::internal("invalid stored device public key"))?;
    let key_array: [u8; 32] = key_bytes
        .try_into()
        .map_err(|_| ApiError::internal("invalid stored device public key length"))?;
    let verifying_key = VerifyingKey::from_bytes(&key_array)
        .map_err(|_| ApiError::internal("invalid stored device public key"))?;
    verifying_key
        .verify_strict(body, &signature)
        .map_err(|_| ApiError::unauthorized("invalid device signature"))
}

fn parse_signed_payload(signing_key: &SigningKey, value: &str, prefix: &str) -> ApiResult<Vec<u8>> {
    let data = value
        .strip_prefix(prefix)
        .ok_or_else(|| ApiError::bad_request("unsupported signed payload format"))?;
    let (payload_part, signature_part) = data
        .split_once('.')
        .ok_or_else(|| ApiError::bad_request("malformed signed payload"))?;
    let bytes = bs58::decode(payload_part)
        .into_vec()
        .map_err(|_| ApiError::bad_request("invalid payload encoding"))?;
    let signature_bytes = bs58::decode(signature_part)
        .into_vec()
        .map_err(|_| ApiError::bad_request("invalid signature encoding"))?;
    let signature_array: [u8; 64] = signature_bytes
        .try_into()
        .map_err(|_| ApiError::bad_request("invalid signature length"))?;
    let signature = Signature::from_bytes(&signature_array);
    signing_key
        .verifying_key()
        .verify_strict(&bytes, &signature)
        .map_err(|_| ApiError::unauthorized("invalid signature"))?;
    Ok(bytes)
}

fn parse_qr(signing_key: &SigningKey, qr: &str) -> ApiResult<QrPayload> {
    if qr.starts_with("chulla:v2:") {
        let bytes = parse_signed_payload(signing_key, qr, "chulla:v2:")?;
        return serde_json::from_slice(&bytes)
            .map_err(|err| ApiError::bad_request(format!("invalid qr payload: {err}")));
    }
    let bytes = parse_signed_payload(signing_key, qr, "chulla:v1:")?;
    serde_json::from_slice(&bytes)
        .map_err(|err| ApiError::bad_request(format!("invalid qr payload: {err}")))
}

#[cfg(test)]
fn parse_snapshot(signing_key: &SigningKey, snapshot: &str) -> ApiResult<SnapshotPayload> {
    let bytes = parse_signed_payload(signing_key, snapshot, "chulla-snapshot:v1:")?;
    serde_json::from_slice(&bytes)
        .map_err(|err| ApiError::bad_request(format!("invalid snapshot payload: {err}")))
}

fn validate_qr_window(payload: &QrPayload) -> ApiResult<()> {
    let now = now_secs();
    if let Some(exp) = payload.exp {
        if payload.ts - now > 300 {
            return Err(ApiError::bad_request("qr timestamp is in the future"));
        }
        if exp + 300 < now {
            return Err(ApiError::bad_request("qr code expired"));
        }
        return Ok(());
    }
    if (now - payload.ts).abs() > 60 {
        return Err(ApiError::bad_request("qr code expired"));
    }
    Ok(())
}

fn map_rpc_error(error: ApiError) -> ApiError {
    let message = error.message.to_lowercase();
    if message.contains("sold out")
        || message.contains("already")
        || message.contains("nonce")
        || message.contains("used")
    {
        return ApiError::conflict(error.message);
    }
    if message.contains("mismatch")
        || message.contains("not found")
        || message.contains("not on sale")
    {
        return ApiError::bad_request(error.message);
    }
    error
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn sign_payload(key: &SigningKey, bytes: &[u8], prefix: &str) -> String {
        let signature = key.sign(bytes);
        format!(
            "{prefix}{}.{}",
            bs58::encode(bytes).into_string(),
            bs58::encode(signature.to_bytes()).into_string()
        )
    }

    fn signed_qr(key: &SigningKey, nonce: u64, exp: Option<i64>) -> String {
        let payload = QrPayload {
            t: String::from("ticket-id"),
            e: String::from("event-id"),
            ts: now_secs(),
            exp,
            n: nonce,
        };
        let bytes = serde_json::to_vec(&payload).unwrap();
        let prefix = if exp.is_some() {
            "chulla:v2:"
        } else {
            "chulla:v1:"
        };
        sign_payload(key, &bytes, prefix)
    }

    fn signed_snapshot(key: &SigningKey) -> String {
        let payload = SnapshotPayload {
            v: 1,
            event_id: String::from("event-id"),
            generated_at: now_secs(),
            tickets: vec![SnapshotTicket {
                id: String::from("ticket-id"),
                ticket_number: String::from("CH-test"),
                event_id: String::from("event-id"),
                owner_wallet: String::from("wallet"),
                asset_id: None,
                mint_nonce: Some(0),
            }],
        };
        let bytes = serde_json::to_vec(&payload).unwrap();
        sign_payload(key, &bytes, "chulla-snapshot:v1:")
    }

    #[test]
    fn signed_qr_is_accepted() {
        let key = test_key();
        let parsed = parse_qr(&key, &signed_qr(&key, 42, None)).unwrap();
        assert_eq!(parsed.t, "ticket-id");
        assert_eq!(parsed.e, "event-id");
        assert_eq!(parsed.n, 42);
        assert!(validate_qr_window(&parsed).is_ok());
    }

    #[test]
    fn offline_qr_window_is_accepted() {
        let key = test_key();
        let now = now_secs();
        let qr = signed_qr(&key, 42, Some(now + 3600));
        let parsed = parse_qr(&key, &qr).unwrap();
        assert_eq!(parsed.exp, Some(now + 3600));
        assert!(validate_qr_window(&parsed).is_ok());
    }

    #[test]
    fn expired_offline_qr_is_rejected() {
        let key = test_key();
        let now = now_secs();
        let bytes = serde_json::to_vec(&QrPayload {
            t: String::from("ticket-id"),
            e: String::from("event-id"),
            ts: now - 5000,
            exp: Some(now - 3600),
            n: 42,
        })
        .unwrap();
        let qr = sign_payload(&key, &bytes, "chulla:v2:");
        let parsed = parse_qr(&key, &qr).unwrap();
        assert!(validate_qr_window(&parsed).is_err());
    }

    #[test]
    fn tampered_qr_is_rejected() {
        let key = test_key();
        let qr = signed_qr(&key, 42, None);
        let (payload, signature) = qr.rsplit_once('.').unwrap();
        let mut tampered = payload.to_string();
        let replacement = if tampered.starts_with('1') { '2' } else { '1' };
        tampered.replace_range(0..1, &replacement.to_string());
        let bad_qr = format!("chulla:v1:{tampered}.{signature}");
        assert!(parse_qr(&key, &bad_qr).is_err());
    }

    #[test]
    fn qr_from_another_key_is_rejected() {
        let key = test_key();
        let other_key = SigningKey::from_bytes(&[9u8; 32]);
        let qr = signed_qr(&other_key, 42, None);
        assert!(parse_qr(&key, &qr).is_err());
    }

    #[test]
    fn signed_snapshot_is_accepted() {
        let key = test_key();
        let snapshot = signed_snapshot(&key);
        let parsed = parse_snapshot(&key, &snapshot).unwrap();
        assert_eq!(parsed.event_id, "event-id");
        assert_eq!(parsed.tickets.len(), 1);
    }

    #[test]
    fn tampered_snapshot_is_rejected() {
        let key = test_key();
        let snapshot = signed_snapshot(&key);
        let (payload, signature) = snapshot.rsplit_once('.').unwrap();
        let mut tampered = payload.to_string();
        let replacement = if tampered.starts_with('1') { '2' } else { '1' };
        tampered.replace_range(0..1, &replacement.to_string());
        let bad_snapshot = format!("chulla-snapshot:v1:{tampered}.{signature}");
        assert!(parse_snapshot(&key, &bad_snapshot).is_err());
    }

    #[test]
    fn offline_device_signature_is_verified() {
        let key = test_key();
        let body = br#"{"event_id":"event-id"}"#;
        let signature = key.sign(body);
        let public_key = bs58::encode(key.verifying_key().to_bytes()).into_string();
        let provided = bs58::encode(signature.to_bytes()).into_string();
        assert!(verify_device_signature(&public_key, body, Some(&provided)).is_ok());

        let mut tampered = provided.clone();
        let replacement = if tampered.starts_with('1') { '2' } else { '1' };
        tampered.replace_range(0..1, &replacement.to_string());
        assert!(verify_device_signature(&public_key, body, Some(&tampered)).is_err());
    }
}
