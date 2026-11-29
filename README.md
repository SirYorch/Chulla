# Chulla

Backend para vender boletos como cNFT (Metaplex Bubblegum V2) con autenticación y datos en Supabase. El QR se firma con Ed25519; el check-in valida firma, tiempo, nonce, estado atómico en Supabase y, si se configura, propiedad on-chain vía DAS/Helius.

## Requisitos

- Rust con edición 2024.
- Proyecto de Supabase con REST/Auth habilitados.
- Node/npm para el CLI de Supabase.
- RPC y fee payer de Solana devnet solo si se quiere mintear de verdad.
- API key de Helius solo si se quiere verificación DAS real o soulbound on-chain.

## Configuración

1. Copia la plantilla y completa los valores:

   ```bash
   cp .env.example .env
   ```

2. Puntos importantes:

   - `SUPABASE_URL` debe ser `https://<project-ref>.supabase.co`.
   - `SUPABASE_DB_URL_POOLER` es solo para el CLI de Supabase; la app no lo usa.
   - `SUPABASE_SERVICE_KEY` y `SUPABASE_ANON_KEY` son la service key y la anon/publishable key del proyecto.
   - Las service keys nuevas (`sb_secret_...`) se envían como `apikey` y como `Authorization: Bearer` a PostgREST; no mezclar `apikey` anon con Bearer service.
   - `CHULLA_QR_SIGNING_KEY` es un seed base58 de 32 bytes; `CHULLA_PAYMENT_WEBHOOK_SECRET` es el secreto compartido del webhook.
   - `DAS_MODE=mock` verifica contra la tabla `tickets`; `DAS_MODE=helius` llama a `getAsset` y `getAssetProof`.
   - `DAS_STRICT=true` convierte cualquier warning de DAS en conflicto; en mock exige que el ticket tenga `asset_id` y `merkle_tree`.
   - `CHULLA_SOULBOUND=true` ejecuta `set_non_transferable_v2` después del mint; exige `DAS_MODE=helius` y una colección MPL Core configurada.
   - `CHULLA_OFFLINE_QR_TTL_SECS` define la validez del QR offline; por defecto 86400 segundos.

3. Aplica todas las migraciones:

   ```bash
   set -a; . ./.env; set +a
   npx --yes supabase@3.4.0 db push --remote="$SUPABASE_DB_URL_POOLER" --dry-run
   npx --yes supabase@3.4.0 db push --remote="$SUPABASE_DB_URL_POOLER" --yes
   ```

   Incluyen `0001_initial_schema.sql`, `0002_demo_hardening.sql` y `0003_claim_ticket_optional_device.sql`. La RPC `issue_ticket` bloquea la fila del evento con `FOR UPDATE` para evitar sobreventa y `claim_ticket` bloquea la fila del ticket para evitar doble check-in concurrente.

## Ejecutar en modo mock

El modo mock NO mintea cNFT y finaliza el pago automáticamente tras el checkout.

```bash
set -a; . ./.env; set +a
unset SOLANA_RPC_URL SOLANA_FEE_PAYER_KEYPAIR CHULLA_MERKLE_TREE CHULLA_TREE_CONFIG CHULLA_CORE_COLLECTION
export CHULLA_MOCK_PAYMENTS=true DAS_MODE=mock DAS_STRICT=false CHULLA_SOULBOUND=false
cargo run
```

Comprobación rápida:

```bash
curl http://127.0.0.1:3000/health
curl http://127.0.0.1:3000/api/v1/qr/public-key
curl http://127.0.0.1:3000/scanner/
```

El servidor escucha en `BIND_ADDR` (por defecto `0.0.0.0:3000`). El escáner offline se sirve en `/scanner/`.

Scripts de demo (Fase 2): `scripts/run_mock.sh` (mock sin Solana), `scripts/demo_mock.sh` (E2E mock: login → evento → checkout → QR → check-in → replay 409; `CHULLA_API`, `CHULLA_EMAIL`, `CHULLA_PASSWORD`; no imprime secretos), `scripts/seed_demo.sh`. `scripts/` no debe contener secretos. **Guía paso a paso para ejecutar y probar la demo (local, emulador Android y LAN): `docs/DEMO_GUIDE.md`**. Plan grabable: `ChullaApp/DEMO_PLAN.md`.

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

5. Si quieres tickets intransferibles, crea la colección MPL Core con los plugins `BubblegumV2` y `PermanentFreezeDelegate`:

   ```bash
   set -a; . ./.env; set +a
   cargo run -- --create-collection
   ```

   Imprime `CHULLA_CORE_COLLECTION`; cópialo a `.env`. Después configura:

   ```bash
   export CHULLA_SOULBOUND=true DAS_MODE=helius DAS_STRICT=true
   export HELIUS_API_KEY=<tu-api-key>
   ```

   El mint usa el `mint_nonce` persistente de la fila del ticket para derivar el `asset_id` Bubblegum. Después del mint, `set_non_transferable_v2` congela el asset indefinidamente; el fee payer es la authority de la colección.

6. Deja definidas en `.env` las cuatro variables de Solana y desactiva el mock:

   ```bash
   export CHULLA_MOCK_PAYMENTS=false
   cargo run
   ```

   Si el tree se creó en un validador temporal, exporta también `SOLANA_RPC_URL` con su puerto antes de `cargo run`.

7. Con el pago real, el webhook con `status: "paid"` ejecuta el mint y guarda `asset_id`, `mint_nonce`, `mint_tx_signature`, `asset_id_source`, `merkle_tree` y la firma en la auditoría. En modo mock el checkout ya hace esa finalización, pero sin mintear. El nombre del NFT se recorta a 32 bytes porque Bubblegum rechaza nombres más largos.

El flujo de código es: `src/config.rs` construye `SolanaConfig` solo si están las cuatro variables → `src/main.rs` crea el `Minter` y el `DasClient` → `src/routes/tickets.rs` llama a `mint_ticket` al pagar → `src/solana.rs` construye y envía la transacción Bubblegum V2.

## DAS y verificación on-chain

- `DAS_MODE=mock`: usa los datos persistidos en `tickets`; sirve para desarrollo y tests.
- `DAS_MODE=helius`: consulta `getAsset` y `getAssetProof` con `DAS_URL` y `HELIUS_API_KEY`; compara owner, tree, leaf/nonce, quema y consistencia del proof.
- `DAS_STRICT=false`: deja pasar con warnings y los guarda en la auditoría del check-in.
- `DAS_STRICT=true`: cualquier inconsistencia devuelve `409`.
- Para `CHULLA_SOULBOUND=true` se necesita modo Helius porque `set_non_transferable_v2` requiere un proof real.

## QR y modo offline

- `POST /api/v1/tickets/{id}/qr` acepta `{"ts":<unix_seconds>,"nonce":<number>,"ttl_seconds":<opcional>}`.
- Sin `ttl_seconds` se emite `chulla:v1:` con ventana de 60 segundos; con TTL mayor a 60 se emite `chulla:v2:` con `exp`.
- `GET /api/v1/checkin/snapshot` devuelve una lista firmada `chulla-snapshot:v1:...` de tickets válidos del evento.
- El PWA en `/scanner/` verifica firmas localmente con la clave pública, mantiene nonces usados en `localStorage` y envía los resultados al reconectar.
- `POST /api/v1/checkin/offline` exige el header `x-chulla-device-signature` con la firma Ed25519 del cuerpo crudo; el dispositivo debe estar registrado con `POST /api/v1/scanner/devices`.
- El servidor es la autoridad final: `claim_ticket` vuelve a validar estado y nonce con `FOR UPDATE`, por lo que un check-in local puede ser rechazado si otro dispositivo ya usó el ticket.

## Endpoints

Todas las respuestas de error son `{"error":"..."}`.

| Método | Ruta | Acceso | Descripción |
| --- | --- | --- | --- |
| `GET` | `/health` | público | Healthcheck. |
| `GET` | `/scanner/` | público | PWA del escáner offline. |
| `GET` | `/api/v1/qr/public-key` | público | Clave pública Ed25519 para verificar QR offline. |
| `POST` | `/api/v1/auth/signup` | público | Body `{"email","password"}`. Devuelve `access_token`, `refresh_token` y `user`. Si el proyecto exige confirmar correo, no hay tokens. |
| `POST` | `/api/v1/auth/login` | público | Body `{"email","password"}`. Misma respuesta que signup. |
| `POST` | `/api/v1/auth/refresh` | público | Body `{"refresh_token"}`. |
| `POST` | `/api/v1/auth/recover` | público | Recuperación de contraseña vía Supabase. |
| `GET` | `/api/v1/me` | usuario | Perfil propio (`display_name`, `wallet_address`, `role`). |
| `PATCH` | `/api/v1/me` | usuario | Body `{"display_name"?, "wallet_address"?}`. La wallet debe ser base58 de 32 bytes. |
| `GET` | `/api/v1/events` | público | Lista eventos a la venta. Query opcional `category` (`musica`, `tech`, `conferencias`, `festivales`) y `q` (nombre o recinto). |
| `GET` | `/api/v1/events/mine` | usuario | Eventos que organiza el usuario. |
| `POST` | `/api/v1/events` | usuario | Crea evento en `draft`. Acepta `description`, `category`, `tier_name`, `banner_url`, `qr_ttl_seconds` (5–300). |
| `GET` | `/api/v1/events/{id}` | público | Detalle de evento. |
| `PATCH` | `/api/v1/events/{id}` | organizador o admin | Actualiza evento; usar `{"status":"on_sale"}` para abrir venta. |
| `GET` | `/api/v1/events/{id}/attendees` | organizador o admin | Boletos `valid`/`used` con nombre visible. |
| `GET` | `/api/v1/events/{id}/stats` | organizador o admin | Capacidad, vendidos, disponibles, check-ins e ingresos en centavos. |
| `POST` | `/api/v1/events/{id}/raffle` | organizador o admin | Sorteo aleatorio. Body opcional `{"ticket_ids":[...]}`. Queda en `raffle_draws`. |
| `GET` / `POST` | `/api/v1/events/{id}/announcements` | organizador o admin | Registra difusiones `{"title","content","is_poap"?}`. No envía push ni mintea POAP. |
| `POST` | `/api/v1/events/{id}/banner` | organizador o admin | Sube banner (multipart; JPEG/PNG/WebP ≤5 MB; bucket `event-banners`). |
| `DELETE` | `/api/v1/events/{id}` | organizador o admin | Cancela evento; requiere `{"reason":"..."}`. |
| `POST` | `/api/v1/tickets/checkout` | usuario | Body `{"event_id":"...","idempotency_key":"...","quantity":1..10}`. Devuelve `ticket`/`payment` (primer boleto), `tickets`/`payments` y `payment_request` (real) o `null` (mock). |
| `GET` | `/api/v1/tickets/mine` | usuario | Boletos del usuario con el evento embebido. |
| `GET` | `/api/v1/tickets/{id}` | dueño o admin | Detalle de boleto. |
| `POST` | `/api/v1/tickets/{id}/qr` | dueño | Body `{"ts":<unix_seconds>,"nonce":<number>,"ttl_seconds":<opcional>}`. |
| `POST` | `/api/v1/checkin` | organizador o admin | Body `{"qr":"chulla:v1:..."}` o `{"qr":"chulla:v2:..."}`. |
| `GET` | `/api/v1/checkin/snapshot` | organizador o admin | Query `event_id`; devuelve snapshot firmado. |
| `POST` | `/api/v1/scanner/devices` | organizador o admin | Body `{"event_id":"...","label":"...","public_key":"..."}`. |
| `POST` | `/api/v1/checkin/offline` | dispositivo | Body con `device_id`, `event_id`, `snapshot_version`, `results`; header `x-chulla-device-signature`. |
| `POST` | `/api/v1/payments/confirm` | usuario | Pago en SOL real: `{"payment_ids":[...],"signature":"<tx>"}`; verifica transferencia on-chain salvo `CHULLA_MOCK_CHAIN=true`. |
| `POST` | `/api/v1/webhooks/payments` | firma HMAC | Body con `idempotency_key`, `status`, `amount_cents`, `currency`; header `x-chulla-signature`. |

Migraciones: aplica **todas** (`0001`–`0005`). `0004_app_connect.sql` añade columnas de evento (`description`, `category`, `tier_name`, `banner_url`, `featured`, `qr_ttl_seconds`), `announcements` y `raffle_draws`; `0005_event_banners_bucket.sql` crea el bucket `event-banners`.

Para llamar al backend desde Flutter web, define `CHULLA_CORS_ORIGINS` (orígenes separados por coma, o `*` en desarrollo). Backend multi-dispositivo: `BIND_ADDR=0.0.0.0:3000` + `http://<IP-LAN>:3000`; ver `ChullaApp/DEMO_PLAN.md`.

Pagos reales en SOL (no en la demo mock): `CHULLA_MOCK_PAYMENTS=false`, `CHULLA_PAYMENT_RECEIVER`, `CHULLA_PAYMENT_RPC_URL`, `CHULLA_SOL_USD_RATE`, wallet del usuario; checkout devuelve `payment_request`; confirmar con `POST /api/v1/payments/confirm`. `CHULLA_MOCK_CHAIN=true` **solo pruebas**.

La firma del webhook es el hex de `HMAC-SHA256(CHULLA_PAYMENT_WEBHOOK_SECRET, cuerpo_crudo)`.

## Logs de peticiones

El servidor emite un log `INFO` por cada respuesta con `method`, `uri`, `version`, `status` y `latency`. No se loggean bodies ni headers sensibles.

```bash
cargo run
RUST_LOG=debug cargo run
```

El filtro por defecto es `info`; `RUST_LOG` lo sobrescribe.

## Verificación

```bash
cargo fmt --check
cargo clippy
cargo check
cargo test
cargo run
```

Estado real: `cargo fmt --check`, `cargo clippy`, `cargo check` y `cargo test` (26/26) en verde; `cargo run` arranca en modo mock y `/scanner/` y `/api/v1/qr/public-key` responden `200`. Los logs de petición se verificaron en el puerto `3001` sin interferir con el backend activo en `3000`. Guía de demo: `docs/DEMO_GUIDE.md`.

## Limitaciones actuales

- La verificación Helius real y el soulbound on-chain todavía no se probaron con una API key y un árbol de devnet; el flujo mock/local está validado.
- El PWA usa almacenamiento local del navegador: si se borra, se pierden los pendientes y el conjunto de nonces vistos.
- No hay prueba de poseedor ZK: el QR firmado prueba posesión de la sesión autorizada, no biometría.
- El fee payer debe tener SOL y el keypair debe vivir en un secret manager, no en texto plano.
- Pagos reales y billetera embebida siguen fuera de este repo.
