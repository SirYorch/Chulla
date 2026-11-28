# Handoff — Chulla

_Actualizado: 2026-11-28_

## Objetivo
- Backend online para venta de boletos como cNFT con Supabase + Axum, sin reventa, con modo offline diferido.
- Dejar la migración aplicada y el flujo online validado en modo mock con datos de prueba.

## Estado actual
- Último commit previo: `cc2bcf2` con API Axum, cliente Supabase, minter Bubblegum V2, migración SQL, README y handoff inicial.
- Migración `supabase/migrations/0001_initial_schema.sql` aplicada al proyecto remoto vía pooler IPv4; las tablas responden `200` por REST con service key.
- E2E mock completado: checkout, webhook HMAC, QR Ed25519, check-in y anti-replay.
- E2E real completado en validador local: checkout `200`, webhook `200`, ticket `437911f0-6052-4fa6-b106-65e42527972a` en estado `valid`, `asset_id=DuvmPyXtKLwnye3vzwfx1oTDXfgfqFkaBsZBbtih2VbW`, firma `4ZbTHiokhSn1U16RG8hZ8mS5io56KVtJ4vUvePLeZbkiQJC5t6DG1UkGVAKtqeHXSGVhyiWnSqWhXKbazVet1e9r`.
- `README.md`, `docs/HANDOFF.md` y `AGENTS.md` documentan setup, endpoints, flujo mock y flujo real; los cambios Rust se commitean junto con este handoff.

## Decisiones
- cNFT (Bubblegum V2) en vez de Token-2022 — soporte de árbol y metadata para boletos.
- Online primero, offline después — reducir alcance inicial.
- Supabase Auth + RLS + service role — el backend no guarda contraseñas.
- Pagos simulados primero — `CHULLA_MOCK_PAYMENTS=true` permite probar sin proveedor real.
- Pooler IPv4 para migraciones — el host directo del DB solo resolvía IPv6 y daba `Network is unreachable`.
- `npx --yes supabase@3.4.0` — el install global con npm falló por `EACCES`.
- Validador local con `--clone-upgradeable-program` — clonar solo cuentas deja `Program is not cached`; `MintV2` además necesita MPL Core.
- `--create-tree` precrea la cuenta Merkle — calcula tamaño con header + árbol + canopy, paga rent y firma con el keypair del tree.
- Metadata name limitado a 32 bytes — Bubblegum devuelve `MetadataNameTooLong` si se excede.
- Confirmación con commitment `confirmed` — `confirm_transaction` devolvía `false` aunque la tx estuviera confirmada.

## Cambios y verificación
- `src/main.rs:19`, `src/main.rs:34` — flags `--generate-keys` y `--create-tree`.
- `src/routes/mod.rs:10` — router con eventos, tickets, QR, check-in y webhook.
- `src/routes/tickets.rs:54`, `src/routes/tickets.rs:186`, `src/routes/tickets.rs:359`, `src/routes/tickets.rs:403` — checkout, webhook, QR y check-in.
- `src/supabase.rs:130` — `insert_many` pide `return=representation` para evitar respuesta vacía.
- `src/routes/tickets.rs:313` — auditoría mock registra `issue`, no `mint`.
- `src/solana.rs:59` — `--create-tree` crea/fondea la cuenta Merkle, calcula canopy y firma con fee payer + tree keypair.
- `src/solana.rs:140`, `src/solana.rs:239` — nombre del cNFT truncado a 32 bytes con límites UTF-8.
- `src/solana.rs:190` — confirmación por polling con commitment `confirmed` y revisión del estado real.
- `src/solana.rs:223` — serialización manual de `SystemInstruction::CreateAccount` porque `solana-sdk 5` no expone `system_instruction`.
- `Cargo.toml` — nuevas dependencias `bincode`, `borsh`, `mpl-account-compression` y `solana-commitment-config`.
- `supabase/migrations/0001_initial_schema.sql:16` — tablas, enums, índices, triggers y RLS.
- `supabase db push --remote="$SUPABASE_DB_URL_POOLER" --dry-run` listó `0001_initial_schema.sql`; sin `--dry-run` la aplicó.
- REST: `events`, `profiles`, `payments`, `tickets`, `audit_logs`, `scanner_devices` → `200`.
- E2E mock: `checkout` `200`, webhook firma inválida `401` / válida `200`, `sign_qr` `200`, `checkin` `200`, replay `409`.
- E2E real: `checkout` `200`, webhook `200`, mint Bubblegum V2 confirmado; `state=valid`, `asset_id` y `merkle_tree` persistidos, auditoría con acción `mint` y firma.
- `README.md` documenta configuración, migración, modo mock, validador local con cuatro programas clonados, mint real y tabla de endpoints.
- `cargo fmt --check`: OK. `cargo check`: OK. `cargo test`: 3/3 en verde.
- `cargo clippy`: termina con 1 warning `too_many_arguments` en `src/supabase.rs:34`.
- Secretos reales quedan solo en `.env` (ignorado); no se registraron llaves ni tokens.

## Pendiente / bloqueos
- Resolver el warning de clippy `too_many_arguments` en `src/supabase.rs:34` si se quiere lint limpio.
- El tree operativo vive en el ledger temporal `/tmp/opencode/chulla-validator-mint`; reiniciar con `--reset` obliga a recrearlo.
- Offline, DAS/indexer, pagos reales e intransferibilidad on-chain (MPL Core freeze) siguen en `tasks/PENDING.md` (ignorado por git).
- CLI global no instalable por permisos; usar `npx --yes supabase@3.4.0`.

## Para continuar
- Partir de `.env.example`: `SUPABASE_URL` debe ser HTTPS; el DSN/pooler solo en `SUPABASE_DB_URL_POOLER` para el CLI.
- Modo mock: `CHULLA_MOCK_PAYMENTS=true` y sin variables Solana; arrancar con `cargo run`.
- Mint real local: usar el comando `solana-test-validator` del README y exportar `SOLANA_RPC_URL`, `CHULLA_MERKLE_TREE=FRRjdMR84CbRvVATsxByGBoJcfDmTBRGPMhQkoCg1c2a`, `CHULLA_TREE_CONFIG=5Q2GWwUNHwre1XeWRkf97nrsTuxXTPYb5hwEmxSuWhJh` y `CHULLA_MOCK_PAYMENTS=false`.
- Verificación rápida: `cargo check && cargo test`; `curl /health` y `curl /api/v1/qr/public-key`.
- Quedaron datos de prueba en Supabase (usuarios, evento y tickets mock/reales); no se borraron.
