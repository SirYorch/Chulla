# Handoff — Chulla

_Actualizado: 2026-11-27_

## Objetivo
- Backend online para venta de boletos como cNFT con Supabase + Axum, sin reventa, con modo offline diferido.
- Dejar la migración aplicada y el flujo online validado en modo mock con datos de prueba.

## Estado actual
- Commit `9aad8f1` incluye API Axum, cliente Supabase, minter Bubblegum V2, migración SQL y utilidades de CLI.
- Migración `supabase/migrations/0001_initial_schema.sql` aplicada al proyecto remoto vía pooler IPv4; las tablas responden `200` por REST con service key.
- E2E mock completado: checkout, webhook HMAC, QR Ed25519, check-in y anti-replay. Mint real no ejecutado.
- `README.md` creado con setup, endpoints y flujo mock/Solana; `.env.example` incluye `SUPABASE_DB_URL_POOLER`.
- Se aplicó `cargo fmt` después del commit; este handoff y `AGENTS.md` también se actualizaron. No se creó un commit nuevo.

## Decisiones
- cNFT (Bubblegum V2) en vez de Token-2022 — soporte de árbol y metadata para boletos.
- Online primero, offline después — reducir alcance inicial.
- Supabase Auth + RLS + service role — el backend no guarda contraseñas.
- Pagos simulados primero — `CHULLA_MOCK_PAYMENTS=true` permite probar sin proveedor real.
- Pooler IPv4 para migraciones — el host directo del DB solo resolvía IPv6 y daba `Network is unreachable`.
- `npx --yes supabase@3.4.0` — el install global con npm falló por `EACCES`.

## Cambios y verificación
- `src/main.rs:19`, `src/main.rs:34` — flags `--generate-keys` y `--create-tree`.
- `src/routes/mod.rs:10` — router con eventos, tickets, QR, check-in y webhook.
- `src/routes/tickets.rs:54`, `src/routes/tickets.rs:186`, `src/routes/tickets.rs:359`, `src/routes/tickets.rs:403` — checkout, webhook, QR y check-in.
- `src/supabase.rs:130` — `insert_many` pide `return=representation` para evitar respuesta vacía.
- `src/routes/tickets.rs:313` — auditoría mock registra `issue`, no `mint`.
- `src/solana.rs:88` — mint Bubblegum V2; requiere tree y fee payer fondeado.
- `supabase/migrations/0001_initial_schema.sql:16` — tablas, enums, índices, triggers y RLS.
- `supabase db push --remote="$SUPABASE_DB_URL_POOLER" --dry-run` listó `0001_initial_schema.sql`; sin `--dry-run` la aplicó.
- REST: `events`, `profiles`, `payments`, `tickets`, `audit_logs`, `scanner_devices` → `200`.
- E2E: `checkout` `200`, webhook firma inválida `401` / válida `200`, `sign_qr` `200`, `checkin` `200`, replay `409`.
- `README.md` documenta configuración, migración, modo mock, mint real y tabla de endpoints.
- `cargo fmt` aplicado a los fuentes Rust; `cargo fmt --check`: OK.
- `cargo check`: OK. `cargo test`: 3/3 en verde.
- `cargo clippy`: termina con 1 warning `too_many_arguments` en `src/supabase.rs:34`.
- Secretos reales quedan solo en `.env` (ignorado); no se registraron llaves ni tokens.

## Pendiente / bloqueos
- Resolver el warning de clippy `too_many_arguments` en `src/supabase.rs:34` si se quiere lint limpio.
- Mint real bloqueado: fee payer sin SOL y `CHULLA_MERKLE_TREE` / `CHULLA_TREE_CONFIG` como placeholders.
- Offline, DAS/indexer, pagos reales e intransferibilidad on-chain (MPL Core freeze) siguen en `tasks/PENDING.md` (ignorado por git).
- CLI global no instalable por permisos; usar `npx --yes supabase@3.4.0`.

## Para continuar
- Partir de `.env.example`: `SUPABASE_URL` debe ser HTTPS; el DSN/pooler solo en `SUPABASE_DB_URL_POOLER` para el CLI.
- Modo mock: `CHULLA_MOCK_PAYMENTS=true` y sin variables Solana; arrancar con `cargo run`.
- Verificación rápida: `cargo check && cargo test`; `curl /health` y `curl /api/v1/qr/public-key`.
- Quedaron datos de prueba en Supabase (usuario admin, usuario normal, evento y tickets); no se borraron.
