use crate::error::{ApiError, ApiResult};
use reqwest::{Client, Method};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

#[derive(Clone)]
pub struct Supabase {
    client: Client,
    url: String,
    service_key: String,
    anon_key: String,
}

#[derive(Deserialize)]
struct AuthResponse {
    id: String,
}

pub fn eq<'a>(column: &'a str, value: &str) -> (&'a str, String) {
    (column, format!("eq.{value}"))
}

impl Supabase {
    pub fn new(url: String, service_key: String, anon_key: String) -> Self {
        Self {
            client: Client::new(),
            url,
            service_key,
            anon_key,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        url: String,
        api_key: &str,
        token: &str,
        body: Option<Value>,
        params: &[(&str, String)],
        representation: bool,
    ) -> ApiResult<T> {
        let mut request = self
            .client
            .request(method, url)
            .header("apikey", api_key)
            .bearer_auth(token)
            .query(&params);

        if representation {
            request = request.header("Prefer", "return=representation");
        }
        if let Some(body) = body {
            request = request.json(&body);
        }

        let response = request
            .send()
            .await
            .map_err(|err| ApiError::internal(format!("supabase request failed: {err}")))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|err| ApiError::internal(format!("supabase response read failed: {err}")))?;

        if !status.is_success() {
            return Err(ApiError::upstream(status, text));
        }

        serde_json::from_str(&text)
            .map_err(|err| ApiError::internal(format!("invalid supabase response: {err}")))
    }

    pub async fn auth_user(&self, token: &str) -> ApiResult<String> {
        let url = format!("{}/auth/v1/user", self.url);
        let user: AuthResponse = self
            .send(Method::GET, url, &self.anon_key, token, None, &[], false)
            .await?;
        Ok(user.id)
    }

    pub async fn query(&self, table: &str, params: &[(&str, String)]) -> ApiResult<Vec<Value>> {
        let url = format!("{}/rest/v1/{table}", self.url);
        let token = self.service_key.clone();
        self.send(Method::GET, url, &token, &token, None, params, false)
            .await
    }

    pub async fn insert(&self, table: &str, body: &Value) -> ApiResult<Value> {
        let url = format!("{}/rest/v1/{table}", self.url);
        let token = self.service_key.clone();
        let rows: Vec<Value> = self
            .send(
                Method::POST,
                url,
                &token,
                &token,
                Some(body.clone()),
                &[],
                true,
            )
            .await?;
        rows.into_iter()
            .next()
            .ok_or_else(|| ApiError::internal("insert returned no rows"))
    }

    pub async fn update(
        &self,
        table: &str,
        params: &[(&str, String)],
        body: &Value,
    ) -> ApiResult<Vec<Value>> {
        let url = format!("{}/rest/v1/{table}", self.url);
        let token = self.service_key.clone();
        self.send(
            Method::PATCH,
            url,
            &token,
            &token,
            Some(body.clone()),
            params,
            true,
        )
        .await
    }

    pub async fn rpc(&self, name: &str, body: &Value) -> ApiResult<Value> {
        let url = format!("{}/rest/v1/rpc/{name}", self.url);
        let token = self.service_key.clone();
        self.send(
            Method::POST,
            url,
            &token,
            &token,
            Some(body.clone()),
            &[],
            false,
        )
        .await
    }

    pub async fn insert_many(&self, table: &str, rows: &[Value]) -> ApiResult<()> {
        let url = format!("{}/rest/v1/{table}", self.url);
        let token = self.service_key.clone();
        let _: Value = self
            .send(
                Method::POST,
                url,
                &token,
                &token,
                Some(json!(rows)),
                &[],
                true,
            )
            .await?;
        Ok(())
    }
}

pub async fn first_row(rows: Vec<Value>) -> ApiResult<Value> {
    rows.into_iter()
        .next()
        .ok_or_else(|| ApiError::not_found("resource not found"))
}
