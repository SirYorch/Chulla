#!/usr/bin/env bash
# E2E mock para demo/grabación contra un backend Chulla YA CORRIENDO en modo mock.
# Necesita: curl, python3, backend corriendo (p.ej. scripts/run_mock.sh) y un
# usuario Supabase. NO imprime secretos (no muestra tokens).
#
# Uso:
#   CHULLA_API=http://127.0.0.1:3000 \
#   CHULLA_EMAIL=demo@example.com CHULLA_PASSWORD=... \
#   scripts/demo_mock.sh
#
# El mismo usuario es organizador del evento que crea; para check-in vale
# organizador o admin. Si el proyecto exige confirmar correo, no habrá tokens.
set -euo pipefail

API="${CHULLA_API:-http://127.0.0.1:3000}"
EMAIL="${CHULLA_EMAIL:-}"
PASSWORD="${CHULLA_PASSWORD:-}"

need() { command -v "$1" >/dev/null 2>&1 || { echo "falta $1" >&2; exit 1; }; }
need curl
need python3

if [[ -z "$EMAIL" || -z "$PASSWORD" ]]; then
  echo "Define CHULLA_EMAIL y CHULLA_PASSWORD (usuario Supabase). No se imprimen." >&2
  exit 1
fi

# jq no es obligatorio: extraer con python3.  json_field FILE FIELD...
json_field() {
  python3 - "$1" "$2" <<'PY'
import json, sys
data = json.load(open(sys.argv[1]))
cur = data
for key in sys.argv[2].split('.'):
    if not isinstance(cur, dict) or key not in cur or cur[key] is None:
        print("")
        sys.exit(0)
    cur = cur[key]
print(cur if isinstance(cur, str) else json.dumps(cur))
PY
}

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "==> health: $API/health"
curl -fsS "$API/health" >/dev/null && echo ok

echo "==> login (sin mostrar token)"
curl -fsS -X POST "$API/api/v1/auth/login" \
  -H 'Content-Type: application/json' \
  -d "$(python3 -c 'import json,sys;print(json.dumps({"email":sys.argv[1],"password":sys.argv[2]}))' "$EMAIL" "$PASSWORD")" \
  > "$TMP/login.json"
TOKEN="$(json_field "$TMP/login.json" access_token)"
if [[ -z "$TOKEN" ]]; then
  echo "Login sin access_token. ¿Correo confirmado? ¿Credenciales válidas?" >&2
  exit 1
fi
AUTH=(-H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json')

echo "==> crear evento demo"
STARTS="$(python3 -c 'import datetime;print((datetime.datetime.now(datetime.timezone.utc)+datetime.timedelta(days=1)).isoformat())')"
ENDS="$(python3 -c 'import datetime;print((datetime.datetime.now(datetime.timezone.utc)+datetime.timedelta(days=1,hours=3)).isoformat())')"
curl -fsS -X POST "$API/api/v1/events" "${AUTH[@]}" \
  -d "$(python3 - "$STARTS" "$ENDS" <<'PY'
import json, sys
print(json.dumps({
    "name": "Chulla Demo Night",
    "venue": "Estudio de grabación",
    "timezone": "America/Guayaquil",
    "starts_at": sys.argv[1],
    "ends_at": sys.argv[2],
    "capacity": 100,
    "price_cents": 0,
    "currency": "USD",
    "category": "tech",
    "tier_name": "General",
    "qr_ttl_seconds": 60,
}))
PY
)" > "$TMP/event.json"
EVENT_ID="$(json_field "$TMP/event.json" id)"
[[ -n "$EVENT_ID" ]] || { echo "no se pudo crear evento" >&2; exit 1; }
echo "event_id=$EVENT_ID"

echo "==> on sale"
curl -fsS -X PATCH "$API/api/v1/events/$EVENT_ID" "${AUTH[@]}" -d '{"status":"on_sale"}' >/dev/null

echo "==> checkout (mock, sin Solana)"
IDEMP="demo-$(date +%s)"
curl -fsS -X POST "$API/api/v1/tickets/checkout" "${AUTH[@]}" \
  -d "$(python3 -c 'import json,sys;print(json.dumps({"event_id":sys.argv[1],"idempotency_key":sys.argv[2],"quantity":1}))' "$EVENT_ID" "$IDEMP")" \
  > "$TMP/checkout.json"
TICKET_ID="$(json_field "$TMP/checkout.json" ticket.id)"
[[ -n "$TICKET_ID" ]] || { echo "no se pudo emitir boleto" >&2; exit 1; }
TICKET_NUMBER="$(json_field "$TMP/checkout.json" ticket.ticket_number)"
echo "ticket=$TICKET_NUMBER id=$TICKET_ID"

echo "==> QR firmado (v2, ttl 300; ts ±60 s; nonce creciente)"
TS="$(date +%s)"
curl -fsS -X POST "$API/api/v1/tickets/$TICKET_ID/qr" "${AUTH[@]}" \
  -d "$(python3 -c 'import json,sys;print(json.dumps({"ts":int(sys.argv[1]),"nonce":1,"ttl_seconds":300}))' "$TS")" \
  > "$TMP/qr.json"
QR="$(json_field "$TMP/qr.json" qr)"
echo "qr_prefix=${QR:0:11}... valid_until=$(json_field "$TMP/qr.json" valid_until)"

echo "==> check-in (organizador)"
curl -fsS -X POST "$API/api/v1/checkin" "${AUTH[@]}" \
  -d "$(python3 -c 'import json,sys;print(json.dumps({"qr":sys.argv[1]}))' "$QR")" \
  > "$TMP/checkin.json"
echo "checkin ok=$(json_field "$TMP/checkin.json" ok) ticket=$(json_field "$TMP/checkin.json" ticket_number)"

echo "==> replay: segundo intento (espera 409)"
CODE="$(curl -sS -o "$TMP/replay.json" -w '%{http_code}' -X POST "$API/api/v1/checkin" "${AUTH[@]}" \
  -d "$(python3 -c 'import json,sys;print(json.dumps({"qr":sys.argv[1]}))' "$QR")" || true)"
echo "http=$CODE error=$(json_field "$TMP/replay.json" error)"
if [[ "$CODE" != "409" ]]; then
  echo "ADVERTENCIA: se esperaba 409 en el replay" >&2
fi

echo "==> demo mock OK (no se minteó cNFT; no se imprimieron secretos)"
