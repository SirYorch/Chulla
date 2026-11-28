const ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

const statusEl = document.getElementById("status");
const resultEl = document.getElementById("result");
const tokenEl = document.getElementById("token");
const eventIdEl = document.getElementById("eventId");
const qrInput = document.getElementById("qrInput");

let serverPublicKey = null;
let devicePrivateKey = null;
let snapshot = null;

function b58encode(bytes) {
  let value = 0n;
  for (const byte of bytes) value = value * 256n + BigInt(byte);
  let encoded = "";
  while (value > 0n) {
    encoded = ALPHABET[Number(value % 58n)] + encoded;
    value /= 58n;
  }
  let zeros = 0;
  for (const byte of bytes) {
    if (byte !== 0) break;
    zeros += 1;
  }
  return "1".repeat(zeros) + encoded;
}

function b58decode(text) {
  let value = 0n;
  for (const char of text) {
    const index = ALPHABET.indexOf(char);
    if (index < 0) throw new Error("base58 inválido");
    value = value * 58n + BigInt(index);
  }
  const bytes = [];
  while (value > 0n) {
    bytes.unshift(Number(value & 255n));
    value >>= 8n;
  }
  let zeros = 0;
  for (const char of text) {
    if (char !== "1") break;
    zeros += 1;
  }
  return new Uint8Array([...new Array(zeros).fill(0), ...bytes]);
}

function toBase64(bytes) {
  let binary = "";
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary);
}

function fromBase64(text) {
  const binary = atob(text);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes;
}

function setStatus(message) {
  statusEl.textContent = message;
}

function setResult(message) {
  resultEl.textContent = message;
}

async function api(path, options = {}) {
  const token = tokenEl.value.trim();
  const headers = { ...(options.headers || {}) };
  if (token) headers.Authorization = `Bearer ${token}`;
  const response = await fetch(path, { ...options, headers });
  const text = await response.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = text;
  }
  if (!response.ok) {
    throw new Error(body?.error || `HTTP ${response.status}`);
  }
  return body;
}

async function loadServerPublicKey() {
  const response = await fetch("/api/v1/qr/public-key");
  const body = await response.json();
  const bytes = b58decode(body.public_key);
  serverPublicKey = await crypto.subtle.importKey(
    "raw",
    bytes,
    { name: "Ed25519" },
    true,
    ["verify"],
  );
}

async function verifySigned(value, prefix) {
  const data = value.slice(prefix.length);
  const parts = data.split(".");
  if (parts.length !== 2) throw new Error("firma malformada");
  const payload = b58decode(parts[0]);
  const signature = b58decode(parts[1]);
  const valid = await crypto.subtle.verify(
    { name: "Ed25519" },
    serverPublicKey,
    signature,
    payload,
  );
  if (!valid) throw new Error("firma inválida");
  return JSON.parse(new TextDecoder().decode(payload));
}

async function prepareDevice() {
  try {
    setStatus("Preparando...");
    eventIdEl.value = eventIdEl.value.trim();
    if (!eventIdEl.value) throw new Error("falta event_id");
    if (!serverPublicKey) await loadServerPublicKey();

    const storedPrivate = localStorage.getItem("chulla:devicePrivateKey");
    let storedDeviceId = localStorage.getItem("chulla:deviceId");
    if (storedPrivate) {
      devicePrivateKey = await crypto.subtle.importKey(
        "pkcs8",
        fromBase64(storedPrivate),
        { name: "Ed25519" },
        false,
        ["sign"],
      );
    } else {
      const keys = await crypto.subtle.generateKey(
        { name: "Ed25519" },
        true,
        ["sign", "verify"],
      );
      devicePrivateKey = keys.privateKey;
      localStorage.setItem(
        "chulla:devicePrivateKey",
        toBase64(new Uint8Array(await crypto.subtle.exportKey("pkcs8", keys.privateKey))),
      );
      const rawPublic = new Uint8Array(await crypto.subtle.exportKey("raw", keys.publicKey));
      const publicKey = b58encode(rawPublic);
      const device = await api("/api/v1/scanner/devices", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          event_id: eventIdEl.value,
          label: `PWA ${new Date().toISOString()}`,
          public_key: publicKey,
        }),
      });
      storedDeviceId = device.id;
      localStorage.setItem("chulla:deviceId", device.id);
    }
    if (!storedDeviceId) throw new Error("el dispositivo no está registrado");

    const response = await api(
      `/api/v1/checkin/snapshot?event_id=${encodeURIComponent(eventIdEl.value)}`,
    );
    snapshot = await verifySigned(response.snapshot, "chulla-snapshot:v1:");
    localStorage.setItem(`chulla:snapshot:${eventIdEl.value}`, JSON.stringify(snapshot));
    setStatus(
      `Listo. device=${storedDeviceId} snapshot=${response.generated_at} tickets=${response.ticket_count}`,
    );
  } catch (error) {
    setStatus(`Error: ${error.message}`);
  }
}

function pending() {
  const raw = localStorage.getItem("chulla:pending");
  return raw ? JSON.parse(raw) : [];
}

function savePending(items) {
  localStorage.setItem("chulla:pending", JSON.stringify(items));
}

function usedKey(ticketId, nonce) {
  return `${ticketId}:${nonce}`;
}

function usedSet() {
  const raw = localStorage.getItem("chulla:used");
  return new Set(raw ? JSON.parse(raw) : []);
}

async function checkQr() {
  try {
    const qr = qrInput.value.trim();
    if (!qr) throw new Error("falta QR");
    if (!serverPublicKey) await loadServerPublicKey();
    if (!snapshot) {
      const stored = localStorage.getItem(`chulla:snapshot:${eventIdEl.value}`);
      if (!stored) throw new Error("descarga primero el snapshot");
      snapshot = JSON.parse(stored);
    }

    const prefix = qr.startsWith("chulla:v2:") ? "chulla:v2:" : "chulla:v1:";
    const payload = await verifySigned(qr, prefix);
    const now = Math.floor(Date.now() / 1000);
    if (payload.exp !== undefined) {
      if (payload.ts > now + 300) throw new Error("QR del futuro");
      if (payload.exp + 300 < now) throw new Error("QR expirado");
    } else if (Math.abs(now - payload.ts) > 60) {
      throw new Error("QR expirado");
    }

    const known = snapshot.tickets.find((ticket) => ticket.id === payload.t);
    if (!known) throw new Error("ticket no está en el snapshot");
    if (payload.e !== snapshot.event_id) throw new Error("evento del QR no coincide");

    const used = usedSet();
    const key = usedKey(payload.t, payload.n);
    if (used.has(key)) throw new Error("QR ya escaneado en este dispositivo");

    const items = pending();
    items.push({ ticket_id: payload.t, qr });
    savePending(items);
    used.add(key);
    localStorage.setItem("chulla:used", JSON.stringify([...used]));
    setResult(`OK ${known.ticket_number}\nPendiente de sincronizar: ${items.length}`);
  } catch (error) {
    setResult(`RECHAZADO: ${error.message}`);
  }
}

async function syncPending() {
  try {
    const deviceId = localStorage.getItem("chulla:deviceId");
    if (!deviceId) throw new Error("registra el dispositivo primero");
    if (!devicePrivateKey) throw new Error("falta la clave privada del dispositivo");

    const body = JSON.stringify({
      device_id: deviceId,
      event_id: eventIdEl.value,
      snapshot_version: String(snapshot?.generated_at || "local"),
      results: pending(),
    });
    const signature = await crypto.subtle.sign(
      { name: "Ed25519" },
      devicePrivateKey,
      new TextEncoder().encode(body),
    );
    const response = await api("/api/v1/checkin/offline", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "x-chulla-device-signature": b58encode(new Uint8Array(signature)),
      },
      body,
    });
    const failures = response.results.filter((item) => !item.ok);
    if (failures.length === 0) savePending([]);
    setResult(
      `Sincronizado: ${response.results.length - failures.length} ok, ${failures.length} conflictos\n` +
        failures.map((item) => `${item.ticket_id}: ${item.error}`).join("\n"),
    );
  } catch (error) {
    setResult(`Error al sincronizar: ${error.message}`);
  }
}

async function startCamera() {
  const video = document.getElementById("video");
  if (!("BarcodeDetector" in window)) {
    setStatus("BarcodeDetector no disponible; usa el QR manual");
    return;
  }
  const detector = new BarcodeDetector({ formats: ["qr_code"] });
  const stream = await navigator.mediaDevices.getUserMedia({
    video: { facingMode: "environment" },
  });
  video.srcObject = stream;
  video.hidden = false;
  await video.play();
  async function loop() {
    const codes = await detector.detect(video);
    if (codes.length > 0) {
      qrInput.value = codes[0].rawValue;
      await checkQr();
    }
    setTimeout(loop, 600);
  }
  loop();
}

document.getElementById("prepareButton").addEventListener("click", prepareDevice);
document.getElementById("checkButton").addEventListener("click", checkQr);
document.getElementById("syncButton").addEventListener("click", syncPending);
document.getElementById("cameraButton").addEventListener("click", startCamera);

if ("serviceWorker" in navigator) {
  navigator.serviceWorker.register("./sw.js").catch(() => {});
}
