#!/usr/bin/env bash
# Levanta el backend en Docker en modo simulado (compras sin cobro ni mint real).
# Filtra las variables de Solana del .env para que no se active el mint en devnet.
set -euo pipefail
cd "$(dirname "$0")"
PORT="${PORT:-3000}"

docker build -t chulla-backend .
docker rm -f chulla >/dev/null 2>&1 || true

grep -vE '^(SOLANA_|FEE_PAYER_PUBKEY|CHULLA_MERKLE_TREE|CHULLA_TREE_CONFIG|BIND_ADDR|CHULLA_MOCK_PAYMENTS|CHULLA_MOCK_CHAIN)' .env \
  | docker run -d --name chulla -p "$PORT:3000" \
      --env-file /dev/stdin \
      -e BIND_ADDR=0.0.0.0:3000 \
      -e CHULLA_MOCK_PAYMENTS=true \
      -e DAS_MODE=mock \
      chulla-backend

sleep 3
curl -fsS "http://127.0.0.1:$PORT/health" && echo " <- backend arriba en :$PORT"
