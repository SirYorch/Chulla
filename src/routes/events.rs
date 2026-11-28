use crate::{
    auth::AdminUser,
    error::{ApiError, ApiResult},
    state::SharedState,
    supabase::{eq, first_row},
};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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
}

#[derive(Deserialize)]
pub struct CancelEvent {
    pub reason: String,
}

pub async fn create(
    State(state): State<SharedState>,
    AdminUser(user): AdminUser,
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
    });

    let event = state.supabase.insert("events", &payload).await?;
    Ok(Json(event))
}

pub async fn list(State(state): State<SharedState>) -> ApiResult<Json<Value>> {
    let events = state
        .supabase
        .query("events", &[("order", String::from("starts_at.asc"))])
        .await?;
    Ok(Json(json!(events)))
}

pub async fn get(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let event = first_row(state.supabase.query("events", &[eq("id", &id)]).await?).await?;
    Ok(Json(event))
}

pub async fn update(
    State(state): State<SharedState>,
    AdminUser(user): AdminUser,
    Path(id): Path<String>,
    Json(body): Json<UpdateEvent>,
) -> ApiResult<Json<Value>> {
    let event = first_row(state.supabase.query("events", &[eq("id", &id)]).await?).await?;
    ensure_organizer(&event, &user.id)?;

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
    AdminUser(user): AdminUser,
    Path(id): Path<String>,
    Json(body): Json<CancelEvent>,
) -> ApiResult<Json<Value>> {
    if body.reason.trim().is_empty() {
        return Err(ApiError::bad_request("cancellation reason is required"));
    }
    let event = first_row(state.supabase.query("events", &[eq("id", &id)]).await?).await?;
    ensure_organizer(&event, &user.id)?;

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

fn ensure_organizer(event: &Value, user_id: &str) -> ApiResult<()> {
    if event["organizer_id"].as_str() != Some(user_id) {
        return Err(ApiError::forbidden(
            "only the event organizer can modify it",
        ));
    }
    Ok(())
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
