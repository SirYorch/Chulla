//! Pagos en SOL: el usuario transfiere desde su wallet a la wallet de la plataforma
//! y el backend verifica la transacción en la cadena antes de emitir los boletos.

use crate::error::{ApiError, ApiResult};
use serde_json::{Value, json};

const LAMPORTS_PER_SOL: f64 = 1_000_000_000.0;

/// Lamports que equivalen a `cents` USD al precio `sol_usd_rate`, redondeando hacia arriba
/// para que nunca se pague menos de lo debido.
pub fn lamports_for_cents(cents: i64, sol_usd_rate: f64) -> u64 {
    let sol = cents as f64 / 100.0 / sol_usd_rate;
    (sol * LAMPORTS_PER_SOL).ceil() as u64
}

/// Lamports a SOL con 9 decimales exactos, como texto para la app.
pub fn sol_string(lamports: u64) -> String {
    let whole = lamports / 1_000_000_000;
    let frac = lamports % 1_000_000_000;
    format!("{whole}.{frac:09}")
}

/// Consulta una transacción confirmada por JSON-RPC (`getTransaction`, jsonParsed).
pub async fn fetch_transaction(rpc_url: &str, signature: &str) -> ApiResult<Value> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "getTransaction",
        "params": [
            signature,
            {
                "encoding": "jsonParsed",
                "maxSupportedTransactionVersion": 0,
                "commitment": "confirmed"
            }
        ]
    });
    let response = reqwest::Client::new()
        .post(rpc_url)
        .json(&body)
        .send()
        .await
        .map_err(|_| {
            ApiError::upstream(
                reqwest::StatusCode::BAD_GATEWAY,
                "solana rpc unreachable".into(),
            )
        })?;
    if !response.status().is_success() {
        return Err(ApiError::internal("solana rpc returned an error"));
    }
    let payload: Value = response
        .json()
        .await
        .map_err(|_| ApiError::internal("solana rpc returned invalid json"))?;
    if let Some(error) = payload.get("error") {
        return Err(ApiError::internal(format!("solana rpc error: {error}")));
    }
    match payload.get("result") {
        Some(result) if !result.is_null() => Ok(result.clone()),
        _ => Err(ApiError::bad_request(
            "transaction not found or not confirmed yet",
        )),
    }
}

/// Comprueba que la transacción salió de `sender`, fue exitosa y aumentó el saldo de
/// `receiver` en al menos `min_lamports`.
pub fn check_transfer(
    tx: &Value,
    sender: &str,
    receiver: &str,
    min_lamports: u64,
) -> ApiResult<()> {
    if !tx["meta"]["err"].is_null() {
        return Err(ApiError::bad_request("transaction failed on chain"));
    }

    let keys: Vec<&str> = tx["transaction"]["message"]["accountKeys"]
        .as_array()
        .ok_or_else(|| ApiError::internal("transaction has no account keys"))?
        .iter()
        .filter_map(|key| key.as_str().or_else(|| key["pubkey"].as_str()))
        .collect();

    // La primera cuenta es el fee payer y firmante: debe ser la wallet vinculada.
    if keys.first().copied() != Some(sender) {
        return Err(ApiError::bad_request(
            "transaction was not signed by your linked wallet",
        ));
    }
    let index = keys
        .iter()
        .position(|key| *key == receiver)
        .ok_or_else(|| ApiError::bad_request("transaction does not pay the platform wallet"))?;

    let pre = tx["meta"]["preBalances"][index].as_u64().unwrap_or(0);
    let post = tx["meta"]["postBalances"][index].as_u64().unwrap_or(0);
    let received = post.saturating_sub(pre);
    if received < min_lamports {
        return Err(ApiError::bad_request(format!(
            "transfer is {received} lamports, expected at least {min_lamports}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENDER: &str = "Sender1111111111111111111111111111111111111";
    const RECEIVER: &str = "Receiver111111111111111111111111111111111111";

    fn tx(err: Value, first: &str, pre: u64, post: u64) -> Value {
        json!({
            "meta": {
                "err": err,
                "preBalances": [10_000_000_000u64, pre],
                "postBalances": [9_000_000_000u64, post]
            },
            "transaction": {
                "message": {
                    "accountKeys": [
                        { "pubkey": first, "signer": true },
                        { "pubkey": RECEIVER, "signer": false }
                    ]
                }
            }
        })
    }

    #[test]
    fn converts_usd_cents_to_lamports_rounding_up() {
        // $180.00 a 180 USD/SOL = 1 SOL exacto.
        assert_eq!(lamports_for_cents(18_000, 180.0), 1_000_000_000);
        // $1.00 a 180 USD/SOL = 0.005555... SOL, redondeado hacia arriba.
        assert_eq!(lamports_for_cents(100, 180.0), 5_555_556);
    }

    #[test]
    fn formats_lamports_as_sol() {
        assert_eq!(sol_string(1_500_000_000), "1.500000000");
        assert_eq!(sol_string(5_555_556), "0.005555556");
    }

    #[test]
    fn accepts_transfer_from_linked_wallet() {
        let t = tx(Value::Null, SENDER, 0, 1_000_000_000);
        assert!(check_transfer(&t, SENDER, RECEIVER, 1_000_000_000).is_ok());
    }

    #[test]
    fn rejects_short_transfer() {
        let t = tx(Value::Null, SENDER, 0, 999_999_999);
        assert!(check_transfer(&t, SENDER, RECEIVER, 1_000_000_000).is_err());
    }

    #[test]
    fn rejects_transfer_from_other_wallet() {
        let t = tx(
            Value::Null,
            "Other11111111111111111111111111111111111111",
            0,
            1_000_000_000,
        );
        assert!(check_transfer(&t, SENDER, RECEIVER, 1_000_000_000).is_err());
    }

    #[test]
    fn rejects_failed_transaction() {
        let t = tx(
            json!({"InstructionError": [0, "Custom"]}),
            SENDER,
            0,
            1_000_000_000,
        );
        assert!(check_transfer(&t, SENDER, RECEIVER, 1_000_000_000).is_err());
    }
}
