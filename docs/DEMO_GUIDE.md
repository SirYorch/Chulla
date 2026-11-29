# Guía de ejecución y prueba de la demo Chulla (local → LAN)

_Actualizado: 2026-11-28. Demo simple en **modo mock**: sin Solana, sin cNFT real y sin pagos reales. Supabase sigue siendo obligatorio._

---

## 1. Qué se demuestra (y qué no)

Flujo grabable: **login → evento en venta → checkout (pago simulado) → boleto con QR firmado Ed25519 → check-in OK → segundo intento 409** y, si se quiere, **offline: snapshot firmado → escanear sin red → sincronizar**.

Lo que **no** ocurre en esta demo: no se mintea cNFT, no hay soulbound on-chain, no hay verificación Helius y no se cobra SOL. Esas capacidades existen en el código pero requieren Solana/Helius reales (ver `README.md`).

### Estado verificado en esta máquina

- Backend: `cargo fmt --check`, `cargo clippy`, `cargo check` y `cargo test` → **26/26** en verde.
- E2E mock de consola (`scripts/demo_mock.sh`): checkout → QR → check-in `ok` → **replay 409**.
- E2E offline del backend: snapshot verificado con la clave pública del servidor, `checkin/offline` firmado por dispositivo Ed25519 `ok:true`, replay con `ok:false`.
- Flutter: `flutter analyze` sin issues, `flutter test` **3/3**, `flutter build web` correcto (avisos de Wasm no bloqueantes por una dependencia) y `flutter build apk --debug` correcto (`build/app/outputs/flutter-apk/app-debug.apk`). Solo avisos de versiones de Gradle/Kotlin próximas a deprecarse y del plugin `mobile_scanner`.
- **Prueba real en emulador Android (`chulla_demo`, API 36):** APK instalado, pantalla de login con URL `http://10.0.2.2:3000`, login con usuario real de Supabase, listado de eventos y compra desde la UI (nuevo boleto `valid`). Sin errores Dart en logcat.
- **LAN:** `/health`, `/scanner/` y `/api/v1/qr/public-key` responden `200` desde `http://192.168.43.212:3000`.
- No se ejecutó el recorrido completo **QR + check-in** desde la UI de Flutter; ese tramo se verificó por los E2E de consola indicados arriba. La guía de abajo es el guion para grabarlo.

---

## 2. Entorno ya preparado en esta máquina

| Componente | Ubicación / versión | Comprobación |
| --- | --- | --- |
| Rust | `cargo` 1.100+ | `cargo --version` |
| Flutter | `/home/tiobuu/flutter` — 3.50.1, Dart 3.14.0 | `export PATH="$HOME/flutter/bin:$PATH"; flutter doctor` |
| Android SDK | `/home/tiobuu/Android/Sdk` — platform 36, build-tools 36, platform-tools, emulador, NDK 28.2; AGP 9.1.1 en el proyecto | `flutter doctor` debe mostrar `Android toolchain ✓` |
| JDK | `/home/tiobuu/jdk-full` — JDK 21 con `javac` (el sistema solo trae JRE) | `flutter doctor` debe mostrar este `java` |
| Chrome (opcional, Flutter web) | `/usr/bin/chromium` | `export CHROME_EXECUTABLE=/usr/bin/chromium` |
| KVM (opcional, emulador rápido) | `/dev/kvm` | `ls -l /dev/kvm` |

Si abres una terminal nueva, carga siempre:

```bash
export PATH="$HOME/flutter/bin:$PATH"
export ANDROID_HOME="$HOME/Android/Sdk"
export ANDROID_SDK_ROOT="$HOME/Android/Sdk"
# El JDK del sistema es solo JRE; Gradle necesita javac:
export JAVA_HOME="$HOME/jdk-full"
# El AVD se crea en la ruta XDG; el emulador necesita esta variable:
export ANDROID_AVD_HOME="$HOME/.config/.android/avd"
# Solo si vas a usar Flutter web con Chromium:
export CHROME_EXECUTABLE=/usr/bin/chromium
```

`flutter config --android-sdk "$ANDROID_HOME"` y `flutter config --jdk-dir "$JAVA_HOME"` ya están aplicados. `Chulla_mobile/android/local.properties` apunta a `/home/tiobuu/flutter`.

> El paquete `openjdk-21-jdk-headless` se descargó con `apt-get download` (no hay sudo sin contraseña), se extrajo y se fusionó con el JRE del sistema en `$HOME/jdk-full`. Es importante que `bin/java` sea un archivo real, no un symlink al JRE: si `java.home` resuelve a `/usr/lib/jvm/...`, Gradle elige el JRE y falla por falta de `JAVA_COMPILER`. Verifica con `"$JAVA_HOME/bin/java" -XshowSettings:properties -version 2>&1 | grep java.home`. Si tu máquina ya tiene un JDK completo, basta con exportar su `JAVA_HOME`.
>
> Gradle detecta toolchains automáticamente y seguía eligiendo el JRE del sistema aunque `JAVA_HOME` apuntara al JDK. Se añadió `~/.gradle/gradle.properties` con:
>
> ```properties
> org.gradle.java.installations.paths=/home/tiobuu/jdk-full
> org.gradle.java.installations.auto-detect=false
> ```
>
> Tras cambiarlo, `cd Chulla_mobile/android && ./gradlew --stop` para reiniciar los daemons.

Para crear un AVD (si aún no existe):

```bash
"$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --sdk_root="$ANDROID_HOME" \
  'system-images;android-36;default;x86_64'
echo no | "$ANDROID_HOME/cmdline-tools/latest/bin/avdmanager" create avd \
  -n chulla_demo -k 'system-images;android-36;default;x86_64' --device pixel_7 --force
"$ANDROID_HOME/emulator/emulator" -avd chulla_demo -no-snapshot-save \
  -gpu swiftshader_indirect -no-boot-anim
```

`chulla_demo` ya está creado. Sin `ANDROID_AVD_HOME`, el emulador dice `Unknown AVD name` porque busca en `~/.android/avd` en vez de `~/.config/.android/avd`. Alternativamente, crea un enlace: `mkdir -p ~/.android && ln -s ~/.config/.android/avd ~/.android/avd`.

`flutter emulators --launch chulla_demo` también funciona si `ANDROID_AVD_HOME` está exportada. Para verificar que arrancó: `"$ANDROID_HOME/platform-tools/adb" devices` (debe aparecer `emulator-5554` con estado `device`).

---

## 3. Backend (una vez)

Desde `ChullaApp/Chulla`:

```bash
cp .env.example .env          # si aún no existe; completa los valores reales
set -a; . ./.env; set +a
npx --yes supabase@3.4.0 db push --remote="$SUPABASE_DB_URL_POOLER" --dry-run
npx --yes supabase@3.4.0 db push --remote="$SUPABASE_DB_URL_POOLER" --yes
```

Aplicar **todas** las migraciones (`0001`–`0005`). `SUPABASE_URL` debe ser HTTPS (`https://<ref>.supabase.co`). `SUPABASE_DB_URL_POOLER` es **solo** para el CLI.

Verificación estática del backend:

```bash
cargo fmt --check
cargo clippy
cargo check
cargo test
```

---

## 4. Arrancar el backend en modo mock

```bash
cd ChullaApp/Chulla
scripts/run_mock.sh
```

El script carga `.env`, quita las variables de Solana, fuerza `CHULLA_MOCK_PAYMENTS=true`, `DAS_MODE=mock`, `DAS_STRICT=false`, `CHULLA_SOULBOUND=false` y escucha en `0.0.0.0:3000` con `CHULLA_CORS_ORIGINS=*`.

Comprobación rápida (otra terminal):

```bash
curl http://127.0.0.1:3000/health
curl http://127.0.0.1:3000/api/v1/qr/public-key
curl http://127.0.0.1:3000/scanner/
```

Si el puerto 3000 está ocupado: `BIND_ADDR=0.0.0.0:3001 scripts/run_mock.sh` y ajusta la URL base de la app.

**Usuario de prueba:** regístrate desde la propia app (*Crear cuenta*). El mismo usuario crea el evento, por lo que es organizador y puede hacer check-in. Si Supabase exige confirmar correo, confirma el email antes de entrar (el backend no devuelve tokens sin confirmar).

E2E de consola opcional — no imprime secretos:

```bash
CHULLA_API=http://127.0.0.1:3000 \
CHULLA_EMAIL=<correo-confirmado> CHULLA_PASSWORD=<password> \
scripts/demo_mock.sh
# debe terminar con: replay http=409 y "demo mock OK"
```

---

## 5. Prueba local en Android (emulador)

```bash
cd ChullaApp/Chulla_mobile
export PATH="$HOME/flutter/bin:$PATH"
flutter pub get
flutter analyze
flutter test
flutter build apk --debug
flutter emulators --launch chulla_demo
flutter run -d emulator-5554 --dart-define=CHULLA_API=http://10.0.2.2:3000
```

- `10.0.2.2:3000` es el host desde el emulador Android; **no** uses `127.0.0.1` ahí.
- También puedes escribir la URL en el campo **“URL del backend Chulla”** de la pantalla de login; queda guardada.
- Si prefieres no usar `flutter run`, instala el APK ya compilado:

```bash
adb install -r build/app/outputs/flutter-apk/app-debug.apk
```

Para verificar dispositivos: `flutter devices`, `adb devices`.

### Alternativa local sin emulador

```bash
export CHROME_EXECUTABLE=/usr/bin/chromium
flutter run -d chrome --dart-define=CHULLA_API=http://127.0.0.1:3000
```

En web, la cámara puede no estar disponible sobre HTTP: usa el campo **QR manual**. El escáner de la app y la PWA `/scanner/` tienen ese fallback.

---

## 6. Guion de prueba en la app (2 minutos)

1. **Entrar:** login o crear cuenta con el backend en mock.
2. **Eventos → botón “Evento demo”:** crea un evento `tech`, lo deja `on_sale` y aparece en la lista. (Si ya hay eventos en venta, puedes comprar uno directamente.)
3. **Comprar:** se llama a `POST /api/v1/tickets/checkout`. En mock el payment queda `paid` y el boleto `valid`, sin mintear nada.
4. **Mis boletos → toca el boleto:** se pide `POST /api/v1/tickets/{id}/qr` con `ts` actual, `nonce` creciente y `ttl_seconds=300`. Verás el QR `chulla:v2:...` y el texto seleccionable. El QR se renueva automáticamente; **para grabar, usa un QR fresco justo antes del check-in**.
5. **Escáner:** escanea con la cámara o pega el QR en **“QR manual”** → **Validar check-in**. Resultado verde `OK true · CH-...` y el boleto pasa a `used`.
6. **Anti doble check-in:** vuelve a enviar el mismo QR → mensaje rojo `Rechazado (409): ticket already used or cancelled`. Ese 409 es el comportamiento esperado.
7. **(Opcional) Offline:** pestaña **Offline**, pon el `event_id` del evento, **Preparar dispositivo + snapshot (online)**, escanea el QR sin red y **Sincronizar pendientes**. El servidor revalida y puede rechazar un boleto ya usado en otro dispositivo.

La PWA del backend `http://127.0.0.1:3000/scanner/` hace el mismo flujo offline en navegador.

---

## 7. Pasar a LAN (varios dispositivos)

1. Backend ya escucha en `0.0.0.0:3000`. Obtén la IP del host:

   ```bash
   hostname -I
   ip -4 addr
   ```

   Ejemplo en esta máquina: `http://192.168.43.212:3000` (verificado: `/health`, `/scanner/` y `/api/v1/qr/public-key` responden `200` por LAN).

2. Todos los dispositivos en la **misma red** (evita redes de invitados que aíslen clientes). Abre el puerto TCP `3000` en el firewall del host; en Kali/Debian, por ejemplo con `ufw allow from 192.168.1.0/24 to any port 3000` si usas UFW.

3. URL base en cada app: `http://<IP-LAN>:3000`. En el emulador sigue siendo `10.0.2.2`. Supabase no cambia: sigue siendo HTTPS externo y cada dispositivo necesita salida a internet.

4. `CHULLA_CORS_ORIGINS='*'` ya viene en `scripts/run_mock.sh`; solo para demo. En producción, restringe orígenes y usa HTTPS.

5. Arranca la app apuntando a la LAN:

   ```bash
   flutter run -d <device-id> --dart-define=CHULLA_API=http://<IP-LAN>:3000
   ```

6. No usar `127.0.0.1` desde otro dispositivo: apunta a sí mismo, no al host. En cámara web sobre HTTP en LAN puede fallar por contexto inseguro; usa el QR manual. Android ya tiene `usesCleartextTraffic="true"` para HTTP de desarrollo.

Tabla rápida:

| Origen | URL del backend |
| --- | --- |
| Mismo host / Flutter web local | `http://127.0.0.1:3000` |
| Android emulator | `http://10.0.2.2:3000` |
| Dispositivo físico en LAN | `http://<IP-LAN>:3000` |
| PWA `/scanner/` en LAN | `http://<IP-LAN>:3000/scanner/` (+ QR manual si no hay HTTPS) |

---

## 8. Solución de problemas

| Síntoma | Causa / acción |
| --- | --- |
| `cargo run` se queda esperando sin imprimir nada | En esta máquina se bloqueó al actualizar el índice de crates. Usa `CARGO_NET_OFFLINE=true scripts/run_mock.sh` o ejecuta `./target/debug/Chulla` con el mismo entorno que carga el script. |
| `No se pudo conectar con ...` | Backend apagado o URL base incorrecta. Comprueba `/health` y la IP. |
| `Tiempo de espera agotado contactando ...` | Supabase puede tardar >20 s; el cliente ya usa 60 s. Revisa conexión a internet y vuelve a intentar. |
| Login sin tokens | Usuario sin correo confirmado en Supabase; confirma y vuelve a entrar. |
| `event is not on sale` | Falta `PATCH /api/v1/events/{id}` con `{"status":"on_sale"}`; el botón “Evento demo” ya lo hace. |
| `timestamp outside accepted window` | El reloj del dispositivo está desincronizado; `ts` debe estar ±60 s. |
| `ticket is not valid` / QR viejo | El QR se renovó; usa el QR actual o toca **Renovar QR**. |
| Segundo check-in con 409 | **Correcto**: anti-replay del servidor. |
| Cámara no disponible | Permiso `CAMERA`; en web HTTP usa **QR manual**. |
| `flutter doctor` no ve Android | `export ANDROID_HOME=$HOME/Android/Sdk` y `flutter config --android-sdk $ANDROID_HOME`. |
| `Toolchain ... does not provide the required capabilities: [JAVA_COMPILER]` | El `java` del sistema es solo JRE. Exporta `JAVA_HOME` con un JDK que tenga `javac`, usa `flutter config --jdk-dir "$JAVA_HOME"` y configura `org.gradle.java.installations.paths` en `~/.gradle/gradle.properties` + `./gradlew --stop`. |
| Emulador no arranca / `Unknown AVD name` | Verifica `/dev/kvm`, la imagen `system-images;android-36;default;x86_64` y exporta `ANDROID_AVD_HOME=$HOME/.config/.android/avd`. |

---

## 9. Seguridad y honestidad

- No grabbing `.env`, tokens, service keys, `CHULLA_QR_SIGNING_KEY`, claves Solana ni secretos del webhook.
- La app solo recibe la **URL del backend**; ningún secreto del backend va al cliente.
- `0.0.0.0`, `CHULLA_CORS_ORIGINS=*` y `usesCleartextTraffic` son **solo desarrollo/demo**.
- El QR firmado prueba posesión de la sesión autorizada, **no biometría**. El servidor es siempre la autoridad final, también en offline.
- Sin commits: los cambios de backend y mobile pueden estar sin commitear; no stagear `.env`, `Cargo.lock`, `/target`, `/tasks`, `/.opencode` ni `AGENTS.md`.

---

## 10. Resumen de comandos

```bash
# Backend
cd ChullaApp/Chulla
scripts/run_mock.sh                       # terminal 1
curl http://127.0.0.1:3000/health          # terminal 2

# Mobile (local)
cd ChullaApp/Chulla_mobile
export PATH="$HOME/flutter/bin:$PATH"
flutter analyze && flutter test
flutter build apk --debug
flutter emulators --launch chulla_demo
flutter run -d emulator-5554 --dart-define=CHULLA_API=http://10.0.2.2:3000

# Mobile (LAN)
flutter run -d <device-id> --dart-define=CHULLA_API=http://<IP-LAN>:3000
```
