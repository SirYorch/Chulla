#!/usr/bin/env bash
# Seed de una demo: crea usuario (si hace falta), evento demo y lo pone on_sale.
# Backend en modo mock + Supabase. No imprime secretos. Idempotente por email.
#
# Uso:
#   CHULLA_API=http://127.0.0.1:3000 CHULLA_EMAIL=demo@example.com CHULLA_PASSWORD=... scripts/seed_demo.sh
set -euo pipefail

API="${CHULLA_API:-http://127.0.0.1:3000}"
EMAIL="${CHULLA_EMAIL:-}"
PASSWORD="${CHULLA_PASSWORD:-}"
NAME="${CHULLA_DEMO_EVENT:-Chulla Demo Night}"

need() { command -v "$1" >/dev/null 2>&1 || { echo "falta $1" >&2; exit 1; }; }
need curl; need python3

[[ -n "$EMAIL" && -n "$PASSWORD" ]] || { echo "Define CHULLA_EMAIL y CHULLA_PASSWORD" >&2; exit 1; }

json_field() {
  python3 - "$1" "$2" <<'PY'
import json, sys
try:
    data = json.load(open(sys.argv[1]))
except Exception:
    print(""); sys.exit(0)
cur = data
for key in sys.argv[2].split('.'):
    if not isinstance(cur, dict) or key not in cur or cur[key] is None:
        print(""); sys.exit(0)
    cur = cur[key]
print(cur if isinstance(cur, str) else json.dumps(cur))
PY
}

TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT

CREDS="$(python3 -c 'import json,sys;print(json.dumps({"email":sys.argv[1],"password":sys.argv[2]}))' "$EMAIL" "$PASSWORD")"

echo "==> signup (ignora si ya existe)"
curl -sS -o /dev/null -X POST "$API/api/v1/auth/signup" -H 'Content-Type: application/json' -d "$CREDS" || true

echo "==> login"
curl -fsS -X POST "$API/api/v1/auth/login" -H 'Content-Type: application/json' -d "$CREDS" > "$TMP/login.json"
TOKEN="$(json_field "$TMP/login.json" access_token)"
[[ -n "$TOKEN" ]] || { echo "login sin token (¿confirmar correo?)" >&2; exit 1; }
AUTH=(-H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json')

STARTS="$(python3 -c 'import datetime;print((datetime.datetime.now(datetime.timezone.utc)+datetime.timedelta(days=1)).isoformat())')"
ENDS="$(python3 -c 'import datetime;print((datetime.datetime.now(datetime.timezone.utc)+datetime.timedelta(days=1,hours=3)).isoformat())')"

curl -fsS -X POST "$API/api/v1/events" "${AUTH[@]}" \
  -d "$(python3 - "$NAME" "$STARTS" "$ENDS" <<'PY'
import json, sys
print(json.dumps({
    "name": sys.argv[1], "venue": "Estudio de grabación", "timezone": "America/Guayaquil",
    "starts_at": sys.argv[2], "ends_at": sys.argv[3], "capacity": 100, "price_cents": 0,
    "currency": "USD", "category": "tech", "tier_name": "General", "qr_ttl_seconds": 60,
}))
PY
)" > "$TMP/event.json"
EVENT_ID="$(json_field "$TMP/event.json" id)"
[[ -n "$EVENT_ID" ]] || { echo "no se pudo crear evento" >&2; exit 1; }

curl -fsS -X PATCH "$API/api/v1/events/$EVENT_ID" "${AUTH[@]}" -d '{"status":"on_sale"}' >/dev/null

echo "seed OK: event_id=$EVENT_ID (on_sale). No se imprimieron secretos."
