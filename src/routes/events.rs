use crate::{
    auth::AuthUser,
    error::{ApiError, ApiResult},
    routes::tickets::hex,
    state::SharedState,
    supabase::{eq, first_row},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, header::CONTENT_TYPE},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::hash_map::RandomState,
    hash::{BuildHasher, Hasher},
    time::{SystemTime, UNIX_EPOCH},
};

/// Categorías que muestra la app (`EventCategory` en Flutter).
const CATEGORIES: [&str; 4] = ["musica", "tech", "conferencias", "festivales"];
const STATUSES: [&str; 5] = ["draft", "on_sale", "active", "completed", "cancelled"];
const MAX_RAFFLE_POOL_FILTER: usize = 500;

#[derive(Deserialize)]
pub struct CreateEvent {
    pub name: String,
    pub venue: String,
    pub timezone: String,
    pub starts_at: String,
    pub ends_at: String,
    pub capacity: i64,
    pub price_cents: i64,
    pub currency: Option<String>,
    pub sale_starts_at: Option<String>,
    pub sale_ends_at: Option<String>,
    pub refund_policy: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tier_name: Option<String>,
    pub banner_url: Option<String>,
    pub qr_ttl_seconds: Option<i64>,
}

#[derive(Deserialize, Serialize)]
pub struct UpdateEvent {
    pub name: Option<String>,
    pub venue: Option<String>,
    pub timezone: Option<String>,
    pub starts_at: Option<String>,
    pub ends_at: Option<String>,
    pub capacity: Option<i64>,
    pub price_cents: Option<i64>,
    pub currency: Option<String>,
    pub sale_starts_at: Option<String>,
    pub sale_ends_at: Option<String>,
    pub status: Option<String>,
    pub refund_policy: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tier_name: Option<String>,
    pub banner_url: Option<String>,
    pub qr_ttl_seconds: Option<i64>,
}

#[derive(Deserialize)]
pub struct CancelEvent {
    pub reason: String,
}

#[derive(Deserialize)]
pub struct ListQuery {
    pub category: Option<String>,
    pub q: Option<String>,
}

#[derive(Deserialize)]
pub struct RaffleRequest {
    #[serde(default)]
    pub ticket_ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub struct AnnouncementRequest {
    pub title: String,
    pub content: String,
    #[serde(default)]
    pub is_poap: bool,
}

pub async fn create(
    State(state): State<SharedState>,
    user: AuthUser,
    Json(body): Json<CreateEvent>,
) -> ApiResult<Json<Value>> {
    if body.name.trim().is_empty()
        || body.venue.trim().is_empty()
        || body.timezone.trim().is_empty()
    {
        return Err(ApiError::bad_request(
            "name, venue and timezone are required",
        ));
    }
    if body.capacity <= 0 {
        return Err(ApiError::bad_request("capacity must be positive"));
    }
    if body.price_cents < 0 {
        return Err(ApiError::bad_request("price_cents cannot be negative"));
    }
    if body.ends_at <= body.starts_at {
        return Err(ApiError::bad_request("ends_at must be after starts_at"));
    }
    if let Some(category) = &body.category {
        validate_category(category)?;
    }
    if let Some(ttl) = body.qr_ttl_seconds {
        validate_qr_ttl(ttl)?;
    }

    let payload = json!({
        "name": body.name,
        "organizer_id": user.id,
        "venue": body.venue,
        "timezone": body.timezone,
        "starts_at": body.starts_at,
        "ends_at": body.ends_at,
        "sale_starts_at": body.sale_starts_at,
        "sale_ends_at": body.sale_ends_at,
        "capacity": body.capacity,
        "tickets_total": 0,
        "price_cents": body.price_cents,
        "currency": body.currency.unwrap_or_else(|| String::from("USD")),
        "status": "draft",
        "refund_policy": body.refund_policy,
        "description": body.description,
        "category": body.category,
        "tier_name": body.tier_name,
        "banner_url": body.banner_url,
        "qr_ttl_seconds": body.qr_ttl_seconds.unwrap_or(30),
    });

    let event = state.supabase.insert("events", &payload).await?;
    Ok(Json(event))
}

/// Eventos públicos a la venta. Acepta `category` y `q` (nombre o recinto).
pub async fn list(
    State(state): State<SharedState>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let mut params: Vec<(&str, String)> = vec![
        ("order", String::from("starts_at.asc")),
        ("status", String::from("in.(on_sale,active)")),
    ];
    if let Some(category) = query.category.as_deref().filter(|c| !c.is_empty()) {
        validate_category(category)?;
        params.push(eq("category", category));
    }
    if let Some(term) = query.q.as_deref() {
        // Solo letras, números y espacios: el término se inserta en un filtro PostgREST.
        let term: String = term
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == ' ')
            .take(60)
            .collect();
        let term = term.trim();
        if !term.is_empty() {
            params.push(("or", format!("(name.ilike.*{term}*,venue.ilike.*{term}*)")));
        }
    }

    let events = state.supabase.query("events", &params).await?;
    Ok(Json(json!(events)))
}

/// Eventos creados por el usuario autenticado (pestaña Gestión).
pub async fn mine(State(state): State<SharedState>, user: AuthUser) -> ApiResult<Json<Value>> {
    let events = state
        .supabase
        .query(
            "events",
            &[
                eq("organizer_id", &user.id),
                ("order", String::from("starts_at.desc")),
            ],
        )
        .await?;
    Ok(Json(json!(events)))
}

pub async fn get(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &id).await?;
    Ok(Json(event))
}

pub async fn update(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<UpdateEvent>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &id).await?;
    ensure_organizer(&event, &user)?;

    if body
        .status
        .as_deref()
        .is_some_and(|status| !STATUSES.contains(&status))
    {
        return Err(ApiError::bad_request("unsupported event status"));
    }
    if let Some(category) = &body.category {
        validate_category(category)?;
    }
    if let Some(ttl) = body.qr_ttl_seconds {
        validate_qr_ttl(ttl)?;
    }

    let value = serde_json::to_value(body)
        .map_err(|err| ApiError::internal(format!("failed to serialize event update: {err}")))?;
    let patch = remove_nulls(value);
    if patch.as_object().is_some_and(|object| object.is_empty()) {
        return Err(ApiError::bad_request("no fields to update"));
    }

    let rows = state
        .supabase
        .update("events", &[eq("id", &id)], &patch)
        .await?;
    let updated = first_row(rows).await?;
    Ok(Json(updated))
}

pub async fn cancel(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<CancelEvent>,
) -> ApiResult<Json<Value>> {
    if body.reason.trim().is_empty() {
        return Err(ApiError::bad_request("cancellation reason is required"));
    }
    let event = load_event(&state, &id).await?;
    ensure_organizer(&event, &user)?;

    let rows = state
        .supabase
        .update(
            "events",
            &[eq("id", &id)],
            &json!({
                "status": "cancelled",
                "cancellation_reason": body.reason
            }),
        )
        .await?;
    let cancelled = first_row(rows).await?;
    Ok(Json(cancelled))
}

/// Asistentes con boleto válido o ya usado, con el nombre visible del perfil.
pub async fn attendees(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &id).await?;
    ensure_organizer(&event, &user)?;

    let rows = state
        .supabase
        .query(
            "tickets",
            &[
                eq("event_id", &id),
                ("state", String::from("in.(valid,used)")),
                (
                    "select",
                    String::from(
                        "id,ticket_number,state,owner_wallet,used_at,profiles(display_name)",
                    ),
                ),
                ("order", String::from("ticket_number.asc")),
            ],
        )
        .await?;
    Ok(Json(json!(rows)))
}

pub async fn stats(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &id).await?;
    ensure_organizer(&event, &user)?;

    let tickets = state
        .supabase
        .query(
            "tickets",
            &[
                eq("event_id", &id),
                ("state", String::from("in.(valid,used)")),
                ("select", String::from("state,price_cents")),
            ],
        )
        .await?;
    let sold = tickets.len() as i64;
    let checked_in = tickets
        .iter()
        .filter(|ticket| ticket["state"].as_str() == Some("used"))
        .count() as i64;
    let revenue_cents: i64 = tickets
        .iter()
        .map(|ticket| ticket["price_cents"].as_i64().unwrap_or(0))
        .sum();
    let capacity = event["capacity"].as_i64().unwrap_or(0);

    Ok(Json(json!({
        "event_id": id,
        "capacity": capacity,
        "sold": sold,
        "available": (capacity - sold).max(0),
        "checked_in": checked_in,
        "revenue_cents": revenue_cents,
        "currency": event["currency"],
    })))
}

/// Sorteo aleatorio entre boletos válidos/usados. Queda registrado en `raffle_draws`.
pub async fn raffle(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<RaffleRequest>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &id).await?;
    ensure_organizer(&event, &user)?;

    let mut params = vec![
        eq("event_id", &id),
        ("state", String::from("in.(valid,used)")),
        (
            "select",
            String::from("id,ticket_number,owner_wallet,profiles(display_name)"),
        ),
    ];
    if let Some(ids) = body.ticket_ids.as_ref().filter(|ids| !ids.is_empty()) {
        if ids.len() > MAX_RAFFLE_POOL_FILTER {
            return Err(ApiError::bad_request("too many ticket_ids"));
        }
        if !ids.iter().all(|value| is_uuid_like(value)) {
            return Err(ApiError::bad_request("ticket_ids must be UUIDs"));
        }
        params.push(("id", format!("in.({})", ids.join(","))));
    }

    let pool = state.supabase.query("tickets", &params).await?;
    if pool.is_empty() {
        return Err(ApiError::bad_request("no eligible tickets for the raffle"));
    }

    let seed = new_seed(&id);
    let winner = &pool[pick_index(pool.len(), &seed)];
    let draw = state
        .supabase
        .insert(
            "raffle_draws",
            &json!({
                "event_id": id,
                "ticket_id": winner["id"],
                "winner_wallet": winner["owner_wallet"],
                "pool_size": pool.len(),
                "seed": seed,
                "created_by": user.id,
            }),
        )
        .await?;

    Ok(Json(json!({
        "draw_id": draw["id"],
        "seed": seed,
        "pool_size": pool.len(),
        "winner": {
            "ticket_id": winner["id"],
            "ticket_number": winner["ticket_number"],
            "owner_wallet": winner["owner_wallet"],
            "display_name": winner["profiles"]["display_name"],
        },
    })))
}

/// Tamaño máximo del banner (5 MB).
pub const MAX_BANNER_BYTES: usize = 5 * 1024 * 1024;
const BANNER_BUCKET: &str = "event-banners";

/// Sube el banner del evento. Body = bytes de la imagen (JPEG, PNG o WebP).
/// Se valida la firma binaria del archivo, no solo el Content-Type.
pub async fn upload_banner(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &id).await?;
    ensure_organizer(&event, &user)?;

    if body.is_empty() {
        return Err(ApiError::bad_request("banner body is empty"));
    }
    if body.len() > MAX_BANNER_BYTES {
        return Err(ApiError::bad_request("banner must be 5 MB or smaller"));
    }
    let (mime, extension) = sniff_image(&body)
        .ok_or_else(|| ApiError::bad_request("banner must be a JPEG, PNG or WebP image"))?;
    if let Some(declared) = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()) {
        let declared = declared.split(';').next().unwrap_or("").trim();
        if declared.starts_with("image/") && declared != mime {
            return Err(ApiError::bad_request(
                "content type does not match image data",
            ));
        }
    }

    let digest = Sha256::digest(&body);
    let path = format!("{id}/{}.{extension}", hex(&digest[..12]));
    state
        .supabase
        .upload_object(BANNER_BUCKET, &path, mime, body.to_vec())
        .await?;
    let url = state.supabase.public_object_url(BANNER_BUCKET, &path);

    let rows = state
        .supabase
        .update("events", &[eq("id", &id)], &json!({ "banner_url": url }))
        .await?;
    Ok(Json(first_row(rows).await?))
}

/// Detecta el formato por firma binaria. Devuelve (content-type, extensión).
fn sniff_image(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

pub async fn list_announcements(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &id).await?;
    ensure_organizer(&event, &user)?;

    let rows = state
        .supabase
        .query(
            "announcements",
            &[
                eq("event_id", &id),
                ("order", String::from("created_at.desc")),
            ],
        )
        .await?;
    Ok(Json(json!(rows)))
}

/// Registra una difusión a los asistentes. No envía notificaciones push ni
/// mintea POAPs: queda como registro en `announcements`.
pub async fn create_announcement(
    State(state): State<SharedState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(body): Json<AnnouncementRequest>,
) -> ApiResult<Json<Value>> {
    let event = load_event(&state, &id).await?;
    ensure_organizer(&event, &user)?;

    let title = body.title.trim();
    let content = body.content.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(ApiError::bad_request("title must have 1 to 120 characters"));
    }
    if content.is_empty() || content.chars().count() > 2000 {
        return Err(ApiError::bad_request(
            "content must have 1 to 2000 characters",
        ));
    }

    let recipients = state
        .supabase
        .query(
            "tickets",
            &[
                eq("event_id", &id),
                ("state", String::from("in.(valid,used)")),
                ("select", String::from("id")),
            ],
        )
        .await?
        .len();

    let row = state
        .supabase
        .insert(
            "announcements",
            &json!({
                "event_id": id,
                "author_id": user.id,
                "title": title,
                "content": content,
                "is_poap": body.is_poap,
                "recipient_count": recipients,
            }),
        )
        .await?;
    Ok(Json(row))
}

/// Carga un evento por id o responde 404.
pub async fn load_event(state: &SharedState, id: &str) -> ApiResult<Value> {
    first_row(state.supabase.query("events", &[eq("id", id)]).await?).await
}

/// El organizador del evento o un admin pueden gestionarlo.
pub fn ensure_organizer(event: &Value, user: &AuthUser) -> ApiResult<()> {
    if user.role == "admin" || event["organizer_id"].as_str() == Some(user.id.as_str()) {
        return Ok(());
    }
    Err(ApiError::forbidden(
        "only the event organizer can manage it",
    ))
}

fn validate_category(category: &str) -> ApiResult<()> {
    if CATEGORIES.contains(&category) {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "category must be musica, tech, conferencias or festivales",
        ))
    }
}

fn validate_qr_ttl(ttl: i64) -> ApiResult<()> {
    if (5..=300).contains(&ttl) {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "qr_ttl_seconds must be between 5 and 300",
        ))
    }
}

fn is_uuid_like(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 36
        && value.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Semilla del sorteo: entropía del sistema (RandomState), tiempo y evento, en SHA-256.
fn new_seed(event_id: &str) -> String {
    let entropy = RandomState::new().build_hasher().finish();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let mut hasher = Sha256::new();
    hasher.update(event_id.as_bytes());
    hasher.update(entropy.to_le_bytes());
    hasher.update(nanos.to_le_bytes());
    hex(&hasher.finalize())
}

fn pick_index(len: usize, seed: &str) -> usize {
    let head = u64::from_str_radix(&seed[..16], 16).unwrap_or(0);
    (head % len as u64) as usize
}

fn remove_nulls(value: Value) -> Value {
    match value {
        Value::Object(mut map) => {
            map.retain(|_, inner| !inner.is_null());
            Value::Object(map)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_index_stays_in_bounds() {
        let seed = new_seed("event-id");
        for len in 1..50 {
            assert!(pick_index(len, &seed) < len);
        }
    }

    #[test]
    fn seeds_differ_between_draws() {
        assert_ne!(new_seed("event-id"), new_seed("event-id"));
    }

    #[test]
    fn uuid_like_rejects_filter_injection() {
        assert!(is_uuid_like("0f9c2a4e-1b2d-4c3e-8f00-112233445566"));
        assert!(!is_uuid_like("a),state.eq.used"));
    }

    #[test]
    fn sniffs_real_image_formats() {
        assert_eq!(
            sniff_image(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0])
                .unwrap()
                .1,
            "png"
        );
        assert_eq!(
            sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap().0,
            "image/jpeg"
        );
        let mut webp = b"RIFF    WEBP".to_vec();
        webp.extend_from_slice(b"VP8 ");
        assert_eq!(sniff_image(&webp).unwrap().0, "image/webp");
        assert!(sniff_image(b"<html>not an image</html>").is_none());
    }

    #[test]
    fn categories_are_validated() {
        assert!(validate_category("tech").is_ok());
        assert!(validate_category("otra").is_err());
    }
}
