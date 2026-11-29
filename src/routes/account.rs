use crate::{
    auth::AuthUser,
    error::{ApiError, ApiResult},
    state::SharedState,
    supabase::{eq, first_row},
};
use axum::{Json, extract::State};
use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Deserialize)]
pub struct Credentials {
    pub email: String,
    pub password: String,
}

#[derive(Deserialize)]
pub struct RecoverRequest {
    pub email: String,
}

#[derive(Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[derive(Deserialize)]
pub struct UpdateProfile {
    pub display_name: Option<String>,
    pub wallet_address: Option<String>,
}

pub async fn signup(
    State(state): State<SharedState>,
    Json(body): Json<Credentials>,
) -> ApiResult<Json<Value>> {
    validate_credentials(&body)?;
    let upstream = state
        .supabase
        .auth_request(
            "signup",
            &[],
            &json!({ "email": body.email.trim(), "password": body.password }),
        )
        .await?;
    Ok(Json(session_json(upstream)))
}

pub async fn login(
    State(state): State<SharedState>,
    Json(body): Json<Credentials>,
) -> ApiResult<Json<Value>> {
    validate_credentials(&body)?;
    let upstream = state
        .supabase
        .auth_request(
            "token",
            &[("grant_type", String::from("password"))],
            &json!({ "email": body.email.trim(), "password": body.password }),
        )
        .await?;
    Ok(Json(session_json(upstream)))
}

pub async fn refresh(
    State(state): State<SharedState>,
    Json(body): Json<RefreshRequest>,
) -> ApiResult<Json<Value>> {
    if body.refresh_token.trim().is_empty() {
        return Err(ApiError::bad_request("refresh_token is required"));
    }
    let upstream = state
        .supabase
        .auth_request(
            "token",
            &[("grant_type", String::from("refresh_token"))],
            &json!({ "refresh_token": body.refresh_token.trim() }),
        )
        .await?;
    Ok(Json(session_json(upstream)))
}

/// Pide el correo de recuperación. Responde igual exista o no la cuenta.
pub async fn recover(
    State(state): State<SharedState>,
    Json(body): Json<RecoverRequest>,
) -> ApiResult<Json<Value>> {
    let email = body.email.trim();
    if email.len() > 254 || !email.contains('@') {
        return Err(ApiError::bad_request("invalid email"));
    }
    state
        .supabase
        .auth_request("recover", &[], &json!({ "email": email }))
        .await?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn me(State(state): State<SharedState>, user: AuthUser) -> ApiResult<Json<Value>> {
    let profile = first_row(
        state
            .supabase
            .query("profiles", &[eq("id", &user.id)])
            .await?,
    )
    .await?;
    Ok(Json(profile))
}

pub async fn update_me(
    State(state): State<SharedState>,
    user: AuthUser,
    Json(body): Json<UpdateProfile>,
) -> ApiResult<Json<Value>> {
    let mut patch = Map::new();
    if let Some(name) = body.display_name {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(ApiError::bad_request(
                "display_name must have 1 to 80 characters",
            ));
        }
        patch.insert(String::from("display_name"), json!(name));
    }
    if let Some(wallet) = body.wallet_address {
        let wallet = wallet.trim();
        validate_wallet(wallet)?;
        patch.insert(String::from("wallet_address"), json!(wallet));
    }
    if patch.is_empty() {
        return Err(ApiError::bad_request("no fields to update"));
    }

    let rows = state
        .supabase
        .update("profiles", &[eq("id", &user.id)], &Value::Object(patch))
        .await?;
    Ok(Json(first_row(rows).await?))
}

fn validate_credentials(body: &Credentials) -> ApiResult<()> {
    let email = body.email.trim();
    if email.len() > 254 || !email.contains('@') {
        return Err(ApiError::bad_request("invalid email"));
    }
    if !(8..=128).contains(&body.password.len()) {
        return Err(ApiError::bad_request(
            "password must have 8 to 128 characters",
        ));
    }
    Ok(())
}

/// Solana public keys son 32 bytes codificados en base58.
pub fn validate_wallet(wallet: &str) -> ApiResult<()> {
    let bytes = bs58::decode(wallet)
        .into_vec()
        .map_err(|_| ApiError::bad_request("wallet_address must be base58"))?;
    if bytes.len() != 32 {
        return Err(ApiError::bad_request(
            "wallet_address must be a 32-byte Solana public key",
        ));
    }
    Ok(())
}

/// Normaliza la respuesta de Supabase Auth. Si el proyecto exige confirmar
/// el correo, `access_token` llega vacío y solo se devuelve el usuario.
fn session_json(upstream: Value) -> Value {
    let access_token = upstream.get("access_token").cloned().unwrap_or(Value::Null);
    let refresh_token = upstream
        .get("refresh_token")
        .cloned()
        .unwrap_or(Value::Null);
    let expires_in = upstream.get("expires_in").cloned().unwrap_or(Value::Null);
    let user = upstream
        .get("user")
        .cloned()
        .unwrap_or_else(|| upstream.clone());
    json!({
        "access_token": access_token,
        "refresh_token": refresh_token,
        "expires_in": expires_in,
        "user": user,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_32_byte_wallet() {
        let wallet = bs58::encode([7u8; 32]).into_string();
        assert!(validate_wallet(&wallet).is_ok());
    }

    #[test]
    fn rejects_wrong_length_wallet() {
        let wallet = bs58::encode([7u8; 16]).into_string();
        assert!(validate_wallet(&wallet).is_err());
    }

    #[test]
    fn rejects_non_base58_wallet() {
        assert!(validate_wallet("0OIl-not-base58").is_err());
    }

    #[test]
    fn session_without_confirmation_keeps_user() {
        let out = session_json(json!({ "id": "u1", "email": "a@b.co" }));
        assert!(out["access_token"].is_null());
        assert_eq!(out["user"]["id"], "u1");
    }
}
