# BitChord para Windows 11 (Tauri v2 / Rust)

BitChord para PC, como app nativa ligera. No es un emulador ni un
empaquetado web pesado: es el cliente de YouTube Music compilado como
binario Rust con la ventana del sistema (WebView2), con la sesión
guardada en este PC y un icono en la bandeja del sistema.

> **Honestidad primero:** no existe una API pública oficial de YouTube
> Music para clientes de escritorio de terceros. Esta app usa el motor
> del puente de BitChord (el mismo de su extensión de navegador) con la
> sesión del usuario, guardada en este PC. No se hace pasar por un
> cliente oficial.

## Instalar

1. Descarga el instalador del último Release:
   `BitChord_1.10.1_x64-setup.exe` (o la versión que corresponda).
2. Haz doble clic. Se instala solo para tu usuario, sin permisos de
   administrador.
3. **Aviso de SmartScreen:** la app no está firmada con un certificado
   de pago, así que Windows mostrará "Windows protegió tu PC". Pulsa
   **"Más información"** y luego **"Ejecutar de todas formas"**.
4. Al abrirla, inicia sesión con Google (botón "Continue with Google")
   en la ventanita que se abre. La sesión queda guardada en este PC:
   no tendrás que volver a iniciarla cada vez.
5. Cerrar la ventana la deja en la bandeja del sistema (icono junto al
   reloj). Para salir del todo: clic derecho en el icono → **"Salir de
   BitChord"**. En Ajustes puedes cambiarlo (cerrar = salir).

**Actualizar:** descarga el instalador nuevo e instálalo encima, con
la app cerrada antes (bandeja → Salir). La sesión y los ajustes se
conservan; no hay que volver a iniciar sesión.

## Qué hace

- Reproduce tu música de YouTube Music con tu sesión (listas,
  biblioteca, historial, letras).
- Inicio de sesión con Google, Spotify y Discord en ventanitas propias
  que se cierran solas al terminar.
- Descargas a `Música/BitChord/downloads` (límite 1 GB por archivo).
- Addons: los que no piden verificación funcionan; los que la piden
  devuelven "no autenticado" (ver Limitaciones).
- Ajustes y reproducción guardados en `Música/BitChord/config/`.
- Una sola instancia: abrirlo dos veces enfoca la ventana que ya está.

## Limitaciones conocidas (fase 1)

- **Listen Together no conecta.** La compilación necesita la variable
  `VITE_PARTY_SERVER_URL` y se pone un placeholder
  (`https://party.example.com`); el botón existe, pero no hay servidor
  de fiestas detrás. Es una limitación documentada, no un error.
- **Verificación de addons desactivada.** Esta compilación no tiene
  servidor de verificación (`__ADDON_AUTH_URL__` vacío): los addons
  que funcionan sin autenticarse funcionan; los que exigen verificación
  responden `unauthenticated`. Para activarla haría falta un servidor
  propio.
- **Sin firma de código.** Windows SmartScreen avisará en cada
  instalación nueva (ver arriba).
- **Sin globo de la bandeja.** Electron mostraba un aviso la primera
  vez que la app se minimizaba a la bandeja; Tauri 2.13 no tiene API
  de globos, así que no se puede replicar.
- **Sin botones de la barra de tareas (thumbar).** La página los trata
  como opcionales y sigue funcionando sin ellos.
- **El motor del puente corre en el mundo principal de la ventana,**
  no en un proceso aparte como en Electron. La frontera del protocolo
  del puente se conserva, pero no hay aislamiento de proceso entre el
  motor y la página. El token de Discord se guarda en texto plano en
  `bitchord-extension.json`, igual que en la versión Electron.
- **Recargar una sub-ruta** (por ejemplo, pulsar F5 estando en
  `/library`) puede no cargar, porque no hay el fallback SPA que
  Electron servía. La app siempre arranca en `/` y la navegación
  interna funciona.
- **El audio de los addons se descarga entero antes de sonar**
  (límite 512 MB por respuesta): el protocolo `bitchord-media://` no
  puede transmitir en streaming en Tauri. La música de YouTube Music
  no pasa por ahí (va por Shaka, con sus propios segmentos).
- **La reproducción real de audio solo la puede probar Pablo en su
  PC.** El smoke test de CI comprueba que la app arranca y pinta la
  ventana, no que suene.

## Qué se verificó y qué no

Verificado aquí (en esta máquina, antes de subirlo):

- Los tres JSON de configuración son válidos y `node --check` pasa en
  el puente JS empaquetado.
- `npm install` instala exactamente las versiones fijadas abajo.
- El puente JS se empaqueta con esbuild (versión del puente leída de
  `web/extension/package.json`, no escrita a mano).
- Las reglas de red (Origin/Referer en InnerTube, googlevideo y
  letras; VISIONOS sin Origin) son una copia literal de
  `web/extension/lib/rules.ts`, `lyricsFetch.ts`, `spotify.ts` y
  `discord.ts`.
- Los comandos de Rust invocados desde JS son 27 y están todos en
  `src-tauri/src/main.rs`; los iconos se generan en CI desde
  `web/desktop/build/icon.png`.

**No verificado aquí** (no hay Rust ni Windows en esta máquina):

- La compilación de Rust: la hace GitHub Actions (Windows) en cada
  push. Si falla, se corrige en la raíz y se repite.
- El inicio de sesión real con Google/Spotify/Discord y la
  reproducción de audio: solo se pueden probar en un PC con Windows.

## Desarrollo (compilar desde el código)

Requisitos: Node.js 22, pnpm 12.11.2, Rust 1.92, Python 3 con Pillow
(para los iconos).

```powershell
# 1. La página web (desde la raíz del fork)
cd web
pnpm install --frozen-lockfile
cd app
$env:VITE_PARTY_SERVER_URL = "https://party.example.com"
pnpm build

# 2. La cáscara Tauri
cd ..\..\tauri
npm install
npm run tauri build
```

El instalador queda en
`src-tauri\target\release\bundle\nsis\BitChord_1.10.1_x64-setup.exe`.
`npm run tauri build` ejecuta antes `node scripts/build-bridge.mjs`,
que empaqueta el puente JS en `src-tauri/scripts/bridge-init.js`
(archivo generado, no va al repo). No compiles con `cargo build`
directo: faltaría ese archivo.

## Estructura

| Archivo | Qué es |
|---|---|
| `scripts/tauri-init.ts` | El script que arranca el puente en la ventana principal. |
| `scripts/shim.ts` | El global `browser`, el override de fetch/XHR y las reglas DNR. |
| `scripts/build-bridge.mjs` | Empaqueta lo anterior con esbuild. |
| `scripts/make_icons.py` | Genera `icon.png`/`icon.ico` en CI. |
| `scripts/smoke_check.py` | Comprueba que la captura del smoke test no sea negra. |
| `src-tauri/src/main.rs` | Ventana principal, bandeja, protocolo `bitchord-media://`. |
| `src-tauri/src/fetch.rs` | El cliente HTTP (fetch/XHR y addons). |
| `src-tauri/src/cookies.rs` | La sesión (jar de WebView2) y su vigilante. |
| `src-tauri/src/auth_windows.rs` | Las ventanitas de inicio de sesión. |
| `src-tauri/src/downloads.rs` | Descargas a `Música/BitChord/downloads`. |
| `src-tauri/src/addons.rs` | `addon.*` y el protocolo `bitchord-media://`. |
| `src-tauri/src/desktop.rs` | Ajustes, config, reproducción y controles de ventana. |
| `src-tauri/src/store.rs` | Los archivos JSON (temp+rename). |
| `src-tauri/src/tray.rs` | La bandeja del sistema y el cierre. |

## Versiones fijadas

| Pieza | Versión |
|---|---|
| BitChord (de `build.gradle.kts`) | 1.10.1 |
| Puente de la extensión (de `web/extension/package.json`) | 0.4.4 (leída en compilación) |
| tauri / tauri-build | =2.13.0 / =2.8.0 (tauri-build 2.13.0 no existe) |
| Rust | 1.92 |
| @tauri-apps/cli | 2.13.0 |
| esbuild | 0.28.2 |
| reqwest | =0.13.5 |
| keyring | =4.2.0 |
| aes-gcm | =0.11.1 |
| aead | =0.6.1 (la que pide aes-gcm 0.11; feature `getrandom`) |
| tokio | =1.54.1 (features `rt`, `sync`, `time`) |
| base64 | =0.23.1 |
| http | =1.6.0 |
| tauri-plugin-opener | =2.7.3 |
| tauri-plugin-single-instance | =2.5.5 |
| Node.js / pnpm (CI) | 22 / 12.11.2 |

## Registro de revisiones

- **1.10.1 (2026-12-07):** primera versión Tauri. Cáscara completa:
  puente JS en la ventana principal (fetch/XHR por Rust, reglas DNR
  literales), inicio de sesión en ventanitas con perfil compartido,
  bandeja del sistema, descargas, addons sin verificación, protocolo
  `bitchord-media://`. Sin probar aún en un PC real.
- **1.10.1 (2026-12-07, corrección tras el fallo del build #3):** el
  build #3 falló con 34 errores de Rust. Causas raíz, todas
  verificadas en docs.rs: (1) faltaban las dependencias `aead`
  (=0.6.1, la versión que pide aes-gcm 0.11 — no 0.5.x — con la
  feature `os_rng`) y `tokio` (=1.54.1, features `rt`, `sync`,
  `time`); (2) la generación de clave/nonce usaba APIs que no
  existen en aead 0.6 (`Key::generate()`, `Nonce::generate()`) y
  ahora usa `Aes256Gcm::generate_key()` /
  `Aes256Gcm::generate_nonce()`; (3) `WebviewWindowBuilder` no
  tiene `on_window_event` en Tauri 2.13 — el handler ahora se
  registra en la ventana construida (`WebviewWindow::on_window_event`);
  (4) en tauri-plugin-opener 2.7.3 `open_path` lleva dos argumentos
  `(path, with)` y `reveal_item_in_dir` solo uno.
- **1.10.1 (2026-12-08, corrección tras el fallo del build #5):** el
  build #5 (run #11, commit 20788654) falló con 19 errores de Rust.
  Causas raíz, todas verificadas en la fuente oficial de Tauri 2.13.0
  y en docs.rs: (1) `Nonce` se importaba de `aes_gcm`, cuyo
  `Nonce<NonceSize>` toma el TAMAÑO como parámetro — `Nonce::<Aes256Gcm>`
  no existe ahí; ahora viene de `aead`, cuyo `Nonce<A>` toma el cifrado
  (`Nonce::<Aes256Gcm>::try_generate()`); (2) `Key::from_slice` y
  `Nonce::from_slice` están deprecados en hybrid-array ("use TryFrom
  instead"): el cifrado ahora se crea con `Aes256Gcm::new_from_slice`
  y el nonce con `Nonce::try_from`; (3) `app.state::<T>()` devuelve
  `State<'_, T>`, no `&T` — ahora se toma `&app.state::<T>()`
  (deref); (4) `additional_browser_args` toma `&str`, no `String`;
  (5) `WebviewWindow::url()` devuelve `Result<Url, Error>` — hay que
  desempaquetarlo antes de `to_string()` o `host_str()`; (6) el
  callback de `eval_with_callback` es `Fn` (puede correr varias
  veces), así que el `oneshot::Sender` ya no se mueve dentro de él:
  vive en `Arc<Mutex<Option<..>>>` y se toma en la primera respuesta;
  (7) `HeaderName` no es `Copy`: se pide prestado en `.get()` y se
  mueve una sola vez en `.header()`; (8) `open_path` de opener 2.7.3
  quiere `String`/`&str`, no `PathBuf`; (9) la bandeja se construye
  con `MenuItem::with_id` + `Menu::with_items` +
  `TrayIconBuilder::with_id` (en 2.13 no existe `.id()` como setter
  — es un getter sin argumentos — ni `MenuItemBuilder::build` como
  valor directo); los closures de los eventos llevan sus tipos
  anotados (`&AppHandle` + `MenuEvent`, `&TrayIcon` +
  `TrayIconEvent`).
