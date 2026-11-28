use crate::{
    auth::{AdminUser, AuthUser},
    error::{ApiError, ApiResult},
    state::SharedState,
    supabase::{eq, first_row},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
pub struct CheckoutRequest {
    pub event_id: String,
    pub idempotency_key: String,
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
}

#[derive(Deserialize)]
pub struct CheckinRequest {
    pub qr: String,
}

#[derive(Serialize, Deserialize)]
struct QrPayload {
    t: String,
    e: String,
    ts: i64,
    n: u64,
}

pub async fn checkout(
    State(state): State<SharedState>,
    user: AuthUser,
    Json(body): Json<CheckoutRequest>,
) -> ApiResult<Json<Value>> {
    if body.idempotency_key.trim().is_empty() || body.idempotency_key.len() > 128 {
        return Err(ApiError::bad_request("invalid idempotency_key"));
    }

    let event = first_row(
        state
            .supabase
            .query("events", &[eq("id", &body.event_id)])
            .await?,
    )
    .await?;
    let status = event["status"].as_str().unwrap_or("");
    if status != "on_sale" && status != "active" {
        return Err(ApiError::bad_request("event is not on sale"));
    }

    let capacity = event["capacity"].as_i64().unwrap_or(0);
    let sold = event["tickets_total"].as_i64().unwrap_or(0);
    if sold >= capacity {
        return Err(ApiError::conflict("event is sold out"));
    }

    let existing = state
        .supabase
        .query("payments", &[eq("idempotency_key", &body.idempotency_key)])
        .await?;
    if let Some(payment) = existing.first() {
        return checkout_response(&state, payment).await;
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
    let payment = state
        .supabase
        .insert(
            "payments",
            &json!({
                "provider": "chulla",
                "idempotency_key": body.idempotency_key,
                "amount_cents": price_cents,
                "currency": currency,
                "status": "pending"
            }),
        )
        .await?;
    let payment_id = payment["id"]
        .as_str()
        .ok_or_else(|| ApiError::internal("payment id missing"))?
        .to_string();
    let ticket_number = format!("CH-{}", &payment_id[..8.min(payment_id.len())]);

    let ticket = state
        .supabase
        .insert(
            "tickets",
            &json!({
                "ticket_number": ticket_number,
                "event_id": body.event_id,
                "owner_id": user.id,
                "owner_wallet": wallet,
                "state": "issued",
                "price_cents": price_cents,
                "currency": currency,
                "payment_id": payment_id
            }),
        )
        .await?;

    let _ = state
        .supabase
        .update(
            "events",
            &[eq("id", &body.event_id)],
            &json!({ "tickets_total": sold + 1 }),
        )
        .await?;

    state
        .supabase
        .insert_many(
            "audit_logs",
            &[json!({
                "event_id": body.event_id,
                "ticket_id": ticket["id"],
                "actor_id": user.id,
                "action": "checkout",
                "result": "ok"
            })],
        )
        .await?;

    if state.config.mock_payments {
        finalize_payment(&state, &payment_id, None).await?;
    }

    checkout_response(&state, &payment).await
}

async fn checkout_response(state: &SharedState, payment: &Value) -> ApiResult<Json<Value>> {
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
    Ok(Json(json!({ "ticket": ticket, "payment": payment })))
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

        if let Some(minter) = &state.minter {
            let event_id = ticket["event_id"].as_str().unwrap_or("");
            let event = first_row(
                state
                    .supabase
                    .query("events", &[eq("id", event_id)])
                    .await?,
            )
            .await?;
            let (signature, asset_id) = minter
                .mint_ticket(
                    ticket["ticket_number"].as_str().unwrap_or("ticket"),
                    ticket["owner_wallet"].as_str().unwrap_or(""),
                    event["name"].as_str().unwrap_or("event"),
                )
                .await?;
            ticket_patch["asset_id"] = json!(asset_id);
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
                    "metadata": { "signature": mint_signature }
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

pub async fn my_tickets(
    State(state): State<SharedState>,
    user: AuthUser,
) -> ApiResult<Json<Value>> {
    let tickets = state
        .supabase
        .query("tickets", &[eq("owner_id", &user.id)])
        .await?;
    Ok(Json(json!(tickets)))
}

pub async fn get_ticket(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ticket = first_row(state.supabase.query("tickets", &[eq("id", &id)]).await?).await?;
    if ticket["owner_id"].as_str() != Some(&user.id) && user.role != "admin" {
        return Err(ApiError::forbidden("ticket belongs to another user"));
    }
    Ok(Json(ticket))
}

pub async fn sign_qr(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<QrRequest>,
) -> ApiResult<Json<Value>> {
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

    let payload = QrPayload {
        t: id,
        e: ticket["event_id"].as_str().unwrap_or("").to_string(),
        ts: body.ts,
        n: body.nonce,
    };
    let bytes = serde_json::to_vec(&payload)
        .map_err(|err| ApiError::internal(format!("failed to encode qr payload: {err}")))?;
    let signature = state.signing_key.sign(&bytes);
    let qr = format!(
        "chulla:v1:{}.{}",
        bs58::encode(&bytes).into_string(),
        bs58::encode(signature.to_bytes()).into_string()
    );

    Ok(Json(json!({ "qr": qr, "valid_until": body.ts + 60 })))
}

pub async fn qr_public_key(State(state): State<SharedState>) -> Json<Value> {
    let public_key = state.signing_key.verifying_key();
    Json(json!({
        "version": 1,
        "public_key": bs58::encode(public_key.to_bytes()).into_string()
    }))
}

pub async fn checkin(
    State(state): State<SharedState>,
    AdminUser(user): AdminUser,
    Json(body): Json<CheckinRequest>,
) -> ApiResult<Json<Value>> {
    let payload = parse_qr(&state.signing_key, &body.qr)?;
    if (now_secs() - payload.ts).abs() > 60 {
        return Err(ApiError::bad_request("qr code expired"));
    }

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
    if ticket["qr_nonce"]
        .as_i64()
        .is_some_and(|last| payload.n <= last as u64)
    {
        return Err(ApiError::conflict("qr nonce already used"));
    }

    let ticket_id = ticket["id"].as_str().unwrap_or("");
    let _ = state
        .supabase
        .update(
            "tickets",
            &[eq("id", ticket_id)],
            &json!({ "state": "used", "qr_nonce": payload.n, "used_by_device": null }),
        )
        .await?;
    state
        .supabase
        .insert_many(
            "audit_logs",
            &[json!({
                "event_id": ticket["event_id"],
                "ticket_id": ticket_id,
                "actor_id": user.id,
                "action": "checkin",
                "result": "ok",
                "metadata": { "ts": payload.ts, "nonce": payload.n }
            })],
        )
        .await?;

    Ok(Json(json!({
        "ok": true,
        "ticket_number": ticket["ticket_number"],
        "event_id": ticket["event_id"]
    })))
}

fn parse_qr(signing_key: &SigningKey, qr: &str) -> ApiResult<QrPayload> {
    let data = qr
        .strip_prefix("chulla:v1:")
        .ok_or_else(|| ApiError::bad_request("unsupported qr format"))?;
    let (payload_part, signature_part) = data
        .split_once('.')
        .ok_or_else(|| ApiError::bad_request("malformed qr code"))?;

    let bytes = bs58::decode(payload_part)
        .into_vec()
        .map_err(|_| ApiError::bad_request("invalid qr payload encoding"))?;
    let signature_bytes = bs58::decode(signature_part)
        .into_vec()
        .map_err(|_| ApiError::bad_request("invalid qr signature encoding"))?;
    let signature_array: [u8; 64] = signature_bytes
        .try_into()
        .map_err(|_| ApiError::bad_request("invalid qr signature length"))?;
    let signature = Signature::from_bytes(&signature_array);

    let verifying_key: VerifyingKey = signing_key.verifying_key();
    verifying_key
        .verify_strict(&bytes, &signature)
        .map_err(|_| ApiError::unauthorized("invalid qr signature"))?;

    serde_json::from_slice(&bytes)
        .map_err(|err| ApiError::bad_request(format!("invalid qr payload: {err}")))
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn signed_qr(key: &SigningKey, nonce: u64) -> String {
        let payload = QrPayload {
            t: String::from("ticket-id"),
            e: String::from("event-id"),
            ts: now_secs(),
            n: nonce,
        };
        let bytes = serde_json::to_vec(&payload).unwrap();
        let signature = key.sign(&bytes);
        format!(
            "chulla:v1:{}.{}",
            bs58::encode(&bytes).into_string(),
            bs58::encode(signature.to_bytes()).into_string()
        )
    }

    #[test]
    fn signed_qr_is_accepted() {
        let key = test_key();
        let parsed = parse_qr(&key, &signed_qr(&key, 42)).unwrap();
        assert_eq!(parsed.t, "ticket-id");
        assert_eq!(parsed.e, "event-id");
        assert_eq!(parsed.n, 42);
    }

    #[test]
    fn tampered_qr_is_rejected() {
        let key = test_key();
        let qr = signed_qr(&key, 42);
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
        let qr = signed_qr(&other_key, 42);
        assert!(parse_qr(&key, &qr).is_err());
    }
}
