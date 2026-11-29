#!/usr/bin/env bash
# Arranca el backend Chulla en MODO MOCK (sin Solana), para demo/grabación.
# No imprime secretos. Carga .env si existe. Uso: scripts/run_mock.sh [args de cargo run]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# Cargar .env (gitignored) sin pisar lo ya exportado por el usuario.
if [[ -f .env ]]; then
  set -a
  # shellcheck disable=SC1091
  . ./.env
  set +a
fi

# MODO MOCK: no mintear cNFT, sin verificación on-chain, sin soulbound.
unset SOLANA_RPC_URL SOLANA_FEE_PAYER_KEYPAIR CHULLA_MERKLE_TREE CHULLA_TREE_CONFIG CHULLA_CORE_COLLECTION
export CHULLA_MOCK_PAYMENTS=true
export DAS_MODE=mock
export DAS_STRICT=false
export CHULLA_SOULBOUND=false

# Backend por defecto en todas las interfaces; ajustable.
export BIND_ADDR="${BIND_ADDR:-0.0.0.0:3000}"
# CORS abierto SOLO para dev/demo; restringir en producción.
export CHULLA_CORS_ORIGINS="${CHULLA_CORS_ORIGINS:-*}"

echo "Chulla modo mock en http://${BIND_ADDR} (no mintea cNFT; Supabase obligatorio)"
exec cargo run "$@"
