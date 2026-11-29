# Handoff — Chulla

_Actualizado: 2026-11-28_

## Objetivo
- Backend para venta de boletos como cNFT con Supabase + Axum, sin reventa on-chain y con check-in offline diferido.
- Migraciones aplicadas, implementación completa en código y verificación local en verde; queda pendiente probar Helius/devnet con API key real.

## Estado actual
- Commit actual: `1954bd9` (`feat: add soulbound cNFTs, DAS verification and offline scanner`). Commit previo: `ef227cb` (`fix: preallocate Merkle tree and enable real cNFT minting`).
- Migraciones aplicadas al proyecto remoto vía pooler (según este handoff):
  - `0001_initial_schema.sql`
  - `0002_demo_hardening.sql`
  - `0003_claim_ticket_optional_device.sql`
- En disco además existen `0004_app_connect.sql` y `0005_event_banners_bucket.sql`; **verificar** `supabase db push` (app Flutter requiere `0004`; banners `0005`). `README` pide aplicar `0001`–`0005`.
- `issue_ticket` usa `SELECT ... FOR UPDATE` sobre `events` para capacidad atómica; `claim_ticket` usa `FOR UPDATE` sobre `tickets` para anti-replay concurrente y permite `p_device_id = null` en check-in online.
- `tickets` ahora guarda `mint_nonce`, `mint_tx_signature` y `asset_id_source`; el `asset_id` Bubblegum se deriva del nonce persistente, no de `SystemTime`.
- `src/das.rs` implementa `DAS_MODE=mock|helius`, `DAS_STRICT`, `getAsset`, `getAssetProof` y validación de owner/tree/leaf/burnt/proof.
- `src/solana.rs` crea colección MPL Core con `BubblegumV2` + `PermanentFreezeDelegate` y llama `set_non_transferable_v2` cuando `CHULLA_SOULBOUND=true`.
- QR v2 con `exp` para offline; QR v1 de 60 s sigue compatible. Snapshot firmado `chulla-snapshot:v1:...`.
- `web/scanner/` es la PWA servida en `/scanner/`: descarga snapshot, verifica firmas con la clave pública, guarda pendientes/nonces en `localStorage` y sincroniza con firma Ed25519 del dispositivo.
- Nuevos endpoints registrados en `src/routes/mod.rs`: `/api/v1/checkin/snapshot`, `/api/v1/checkin/offline`, `/api/v1/scanner/devices`.
- `README.md` y `AGENTS.md` actualizados con configuración, migraciones, flags, endpoints y trampas.

## Decisiones
- cNFT (Bubblegum V2) — soporte de árbol, metadata y congelación vía MPL Core.
- Supabase Auth + RLS + service role — el backend no guarda contraseñas.
- Pagos simulados primero — `CHULLA_MOCK_PAYMENTS=true` permite probar sin proveedor real.
- Pooler IPv4 para migraciones; CLI con `npx --yes supabase@3.4.0` porque el install global daba `EACCES`.
- Validador local con `--clone-upgradeable-program` para Bubblegum, Account Compression, Noop y MPL Core.
- DAS con flag: mock por defecto para desarrollo; Helius cuando hay API key y se quiere verdad on-chain.
- Soulbound solo en modo Helius: `set_non_transferable_v2` necesita proof real.
- Offline con backend + PWA: el dispositivo valida localmente, pero Supabase sigue siendo la autoridad final.

## Cambios y verificación
- `Cargo.toml`: nuevas dependencias `mpl-core`, `tower-http`.
- `src/config.rs:23` — `DAS_MODE`, `DAS_URL`, `HELIUS_API_KEY`, `DAS_STRICT`, `DAS_MAX_DEPTH`, `CHULLA_SOULBOUND`, `CHULLA_OFFLINE_QR_TTL_SECS`, `core_collection`.
- `src/main.rs:56`, `src/main.rs:105` — flag `--create-collection`, `DasClient` en `AppState`, `ServeDir` en `/scanner/`.
- `src/supabase.rs:34`, `src/supabase.rs:131` — `#[allow(clippy::too_many_arguments)]` en `send` y helper `rpc`.
- `src/routes/tickets.rs:102`, `src/routes/tickets.rs:257` — checkout atómico y finalización de pago con `mint_nonce`.
- `src/routes/tickets.rs:379`, `src/routes/tickets.rs:430`, `src/routes/tickets.rs:477`, `src/routes/tickets.rs:565` — QR v2, snapshot, registro de dispositivos y check-in offline.
- `src/routes/tickets.rs:662`, `src/routes/tickets.rs:709` — verificación de firma del dispositivo y parser QR v1/v2.
- `src/routes/mod.rs:26` — nuevas rutas de snapshot, offline y dispositivos.
- `src/das.rs:96`, `src/das.rs:127` — verificación mock/Helius y obtención de proof.
- `src/solana.rs:134`, `src/solana.rs:174`, `src/solana.rs:232` — colección soulbound, mint por `mint_nonce` y `set_non_transferable`.
- `supabase/migrations/0002_demo_hardening.sql`, `supabase/migrations/0003_claim_ticket_optional_device.sql` — RPC atómicas y auditoría offline.
- Tests: 11/11 en verde (`das`, QR v1/v2, expiración, firma de dispositivo, snapshot y tampering).
- `cargo fmt --check`: OK.
- `cargo clippy`: OK, sin warnings.
- `cargo check`: OK.
- `cargo test`: 11 passed; 0 failed.
- `cargo run` en modo mock con timeout: OK.
- Smoke test con binario ya compilado: `/scanner/` → `200`, `/api/v1/qr/public-key` → `200`.
- `supabase db push --remote="$SUPABASE_DB_URL_POOLER" --yes`: `Finished supabase db push.`

## Pendiente / bloqueos
- **Fase 2 (docs/scripts):** añadidos `scripts/run_mock.sh`, `scripts/demo_mock.sh`, `scripts/seed_demo.sh`; `AGENTS.md` sincronizado (migraciones `0001`–`0005`, sin `/qr`, pagos reales); `README` con endpoints/flags faltantes. **`/qr` no se recrea**; se elimina la afirmación; QR se renderiza en `/scanner/` + `Chulla_mobile`. `web/qr/` sigue vacío. **Offline in-app en Chulla Mobile** implementado; servicio cubierto con tests unitarios (snapshot de otro evento rechazado). El flujo offline del backend sí se verificó E2E contra Supabase con dispositivo Ed25519 real: snapshot verificado localmente, `checkin/offline` firmado `ok:true` y replay rechazado. **No se ejecutó E2E desde la UI de Flutter.** Guía: `docs/DEMO_GUIDE.md`.
- No se corrió E2E completo de los nuevos endpoints con token admin real: hacen falta credenciales/JWT válido para `/checkin/snapshot` y `/scanner/devices`.
- No se probó Helius real ni soulbound en devnet; hace falta `HELIUS_API_KEY` y un tree/colección desplegados.
- Conviene confirmar los nombres de campo de la respuesta `getAsset` (`compression.asset_data_hash`, `flags`, `leaf_id`) contra Helius real.
- El PWA no se abrió en un navegador real; la verificación fue HTTP estático y compilación del bundle de archivos.
- `tasks/PENDING.md` refleja ítems completados; `/tasks` está gitignored.
- Commit `1954bd9` creado a pedido del usuario; no se hizo push. No hacer commits futuros sin solicitud explícita; no stagear `.env`, `Cargo.lock`, `/target`, `/tasks`, `/.opencode` ni `AGENTS.md`.

## Para continuar
- Modo mock: `CHULLA_MOCK_PAYMENTS=true`, `DAS_MODE=mock`, `DAS_STRICT=false`, `CHULLA_SOULBOUND=false`, sin variables Solana; `cargo run`.
- E2E offline sugerido: login admin → `POST /scanner/devices` con pubkey Ed25519 → `GET /checkin/snapshot?event_id=...` → abrir `/scanner/` → validar QR → `POST /checkin/offline` → confirmar replay `409`.
- E2E soulbound sugerido: crear tree y colección, configurar Helius y `CHULLA_SOULBOUND=true`, pagar checkout, verificar asset con `getAsset`, intentar transferencia y comprobar que falla.
- Secretos reales quedan solo en `.env` (ignorado); no se imprimieron llaves ni tokens en esta sesión.
