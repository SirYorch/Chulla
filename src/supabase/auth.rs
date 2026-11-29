//! Autenticación de Supabase: validación de tokens de usuario y llamadas a `/auth/v1`.

use super::Supabase;
use crate::error::{ApiError, ApiResult};
use reqwest::Method;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct AuthResponse {
    id: String,
}

impl Supabase {
    pub async fn auth_user(&self, token: &str) -> ApiResult<String> {
        let url = format!("{}/auth/v1/user", self.url);
        // Supabase responde 403 (bad_jwt) con un token vencido. Para la app eso es
        // una sesión caducada: se devuelve 401 para que el cliente renueve el token.
        let user: AuthResponse = self
            .send(Method::GET, url, &self.anon_key, token, None, &[], false)
            .await
            .map_err(|err| {
                if err.status.is_client_error() {
                    ApiError::unauthorized("session expired or invalid")
                } else {
                    err
                }
            })?;
        Ok(user.id)
    }

    /// Llama a `/auth/v1/{path}` con la anon key (signup, token, etc.).
    pub async fn auth_request(
        &self,
        path: &str,
        params: &[(&str, String)],
        body: &Value,
    ) -> ApiResult<Value> {
        let url = format!("{}/auth/v1/{path}", self.url);
        let anon = self.anon_key.clone();
        self.send(
            Method::POST,
            url,
            &anon,
            &anon,
            Some(body.clone()),
            params,
            false,
        )
        .await
    }
}
