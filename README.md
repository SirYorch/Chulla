# Chulla

Backend para vender boletos como cNFT (Metaplex Bubblegum V2) con autenticación y datos en Supabase. El QR se firma con Ed25519 y el check-in valida firma, tiempo y nonce.

## Requisitos

- Rust con edición 2024.
- Proyecto de Supabase con REST/Auth habilitados.
- Node/npm para el CLI de Supabase.
- RPC y fee payer de Solana devnet solo si se quiere mintear de verdad.

## Configuración

1. Copia la plantilla y completa los valores:

   ```bash
   cp .env.example .env
   ```

2. Puntos importantes:

   - `SUPABASE_URL` debe ser `https://<project-ref>.supabase.co`.
   - `SUPABASE_DB_URL_POOLER` es solo para el CLI de Supabase; la app no lo usa.
   - `SUPABASE_SERVICE_KEY` y `SUPABASE_ANON_KEY` son la service key y la anon/publishable key del proyecto.
   - `CHULLA_QR_SIGNING_KEY` es un seed base58 de 32 bytes; `CHULLA_PAYMENT_WEBHOOK_SECRET` es el secreto compartido del webhook.
   - Las service keys nuevas (`sb_secret_...`) se envían como `apikey` y como `Authorization: Bearer` a PostgREST; no mezclar `apikey` anon con Bearer service.

3. Aplica la migración inicial:

   ```bash
   set -a; . ./.env; set +a
   npx --yes supabase@3.4.0 db push --remote="$SUPABASE_DB_URL_POOLER" --dry-run
   npx --yes supabase@3.4.0 db push --remote="$SUPABASE_DB_URL_POOLER" --yes
   ```

## Ejecutar en modo mock

El modo mock NO mintea cNFT y finaliza el pago automáticamente tras el checkout.

```bash
set -a; . ./.env; set +a
unset SOLANA_RPC_URL SOLANA_FEE_PAYER_KEYPAIR CHULLA_MERKLE_TREE CHULLA_TREE_CONFIG
export CHULLA_MOCK_PAYMENTS=true
cargo run
```

Comprobación rápida:

```bash
curl http://127.0.0.1:3000/health
curl http://127.0.0.1:3000/api/v1/qr/public-key
```

El servidor escucha en `BIND_ADDR` (por defecto `0.0.0.0:3000`).

## Ejecutar con mint real en Solana

1. Genera llaves nuevas si hace falta:

   ```bash
   cargo run -- --generate-keys
   ```

   Imprime `SOLANA_FEE_PAYER_KEYPAIR`, `FEE_PAYER_PUBKEY` y `CHULLA_QR_SIGNING_KEY`.

2. Fondea el `FEE_PAYER_PUBKEY`: en devnet con el faucet o en local con `solana airdrop 10 "$FEE_PAYER_PUBKEY" --url http://127.0.0.1:8899`. Sin SOL, cualquier transacción fallará.

3. Si usas validador local, clona los ejecutables (no solo las cuentas) e incluye MPL Core porque `MintV2` lo invoca:

   ```bash
   export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
   solana-test-validator --reset \
     --url https://api.devnet.solana.com \
     --clone-upgradeable-program BGUMAp9Gq7iTEuizy4pqaxsTyUCBK68MDfK752saRPUY \
     --clone-upgradeable-program mcmt6YrQEMKw8Mw43FmpRLmf7BqRnFMKmAcbxE3xkAW \
     --clone-upgradeable-program mnoopTCrg4p8ry25e4bcWA9XZjbNjMTfgYVGGEdRsf3 \
     --clone-upgradeable-program CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d
   ```

   Si el puerto gossip 8000 está ocupado, añade `--gossip-port <otro>`. Con `--clone` simple aparece `Program is not cached`.

4. Crea el árbol de cNFT con esas mismas variables de entorno:

   ```bash
   set -a; . ./.env; set +a
   cargo run -- --create-tree
   ```

   Imprime `CHULLA_MERKLE_TREE` y `CHULLA_TREE_CONFIG`; cópialos a `.env`. El comando ya crea y fondea la cuenta Merkle, calcula el canopy mínimo y firma con el keypair del tree.

5. Deja definidas en `.env` las cuatro variables de Solana y desactiva el mock:

   ```bash
   export CHULLA_MOCK_PAYMENTS=false
   cargo run
   ```

   Si el tree se creó en un validador temporal, exporta también `SOLANA_RPC_URL` con su puerto antes de `cargo run`.

6. Con el pago real, el webhook con `status: "paid"` ejecuta el mint y guarda `asset_id`, `merkle_tree` y la firma en la auditoría. En modo mock el checkout ya hace esa finalización, pero sin mintear. El nombre del NFT se recorta a 32 bytes porque Bubblegum rechaza nombres más largos.

El flujo de código es: `src/config.rs` construye `SolanaConfig` solo si están las cuatro variables → `src/main.rs` crea el `Minter` → `src/routes/tickets.rs` llama a `mint_ticket` al pagar → `src/solana.rs` construye y envía la transacción Bubblegum V2.

## Endpoints

Todas las respuestas de error son `{"error":"..."}`.

| Método | Ruta | Acceso | Descripción |
| --- | --- | --- | --- |
| `GET` | `/health` | público | Healthcheck. |
| `GET` | `/api/v1/qr/public-key` | público | Clave pública Ed25519 para verificar QR offline. |
| `GET` | `/api/v1/events` | público | Lista eventos. |
| `POST` | `/api/v1/events` | admin | Crea evento en `draft`. |
| `GET` | `/api/v1/events/{id}` | público | Detalle de evento. |
| `PATCH` | `/api/v1/events/{id}` | admin organizador | Actualiza evento; usar `{"status":"on_sale"}` para abrir venta. |
| `DELETE` | `/api/v1/events/{id}` | admin organizador | Cancela evento; requiere `{"reason":"..."}`. |
| `POST` | `/api/v1/tickets/checkout` | usuario | Body `{"event_id":"...","idempotency_key":"..."}`. |
| `GET` | `/api/v1/tickets/mine` | usuario | Boletos del usuario. |
| `GET` | `/api/v1/tickets/{id}` | dueño o admin | Detalle de boleto. |
| `POST` | `/api/v1/tickets/{id}/qr` | dueño | Body `{"ts":<unix_seconds>,"nonce":<number>}`; ventana de 60 s. |
| `POST` | `/api/v1/checkin` | admin | Body `{"qr":"chulla:v1:..."}`. |
| `POST` | `/api/v1/webhooks/payments` | firma HMAC | Body con `idempotency_key`, `status`, `amount_cents`, `currency`; header `x-chulla-signature`. |

La firma del webhook es el hex de `HMAC-SHA256(CHULLA_PAYMENT_WEBHOOK_SECRET, cuerpo_crudo)`.

## Verificación

```bash
cargo fmt --check
cargo clippy
cargo check
cargo test
cargo run
```

`cargo clippy` termina con un warning conocido: `too_many_arguments` en `src/supabase.rs:34`.

## Limitaciones actuales

- El cNFT se mintea transferible: faltan `permanent freeze delegate` / `set_non_transferable_v2` para anti-reventa on-chain.
- No hay DAS/indexer: la verdad en check-in es la tabla `tickets` y el QR firmado.
- El modo offline y el registro de `scanner_devices` están pendientes.
- El nonce del cNFT usa `SystemTime::now().as_nanos()`; conviene un contador persistente antes de producción.
- El fee payer debe tener SOL y el keypair debe vivir en un secret manager, no en texto plano.
