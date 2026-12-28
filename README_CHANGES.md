# Cambios respecto al código base de `spotify-tui`

Este documento detalla todas las mejoras, correcciones y funcionalidades nuevas agregadas sobre el código base original de [`Rigellute/spotify-tui` (v0.25.0)](https://github.com/Rigellute/spotify-tui).

---

## 1. Compatibilidad moderna con la Spotify Web API (`patches/rspotify`)

El `rspotify 0.10.0` original de crates.io quedó incompatible con cambios recientes de la API de Spotify (incluyendo restricciones de *Development Mode* y cambios de esquema). Para resolverlo se integró un parche local en `patches/rspotify` (vinculado vía `[patch.crates-io]` en `Cargo.toml`):

- **Endpoints unificados de biblioteca**: migración de consultas/modificaciones de biblioteca a `GET /v1/me/library/contains`, `PUT /v1/me/library` y `DELETE /v1/me/library` con división automática en lotes de 40 URIs.
- **Nuevo esquema de playlists**: soporte mediante alias `serde` para el renombramiento de campos `tracks` → `items` y `track` → `item` en `SimplifiedPlaylist`, `FullPlaylist` y `PlaylistTrack`.
- **Deserialización tolerante a campos `null` o ausentes**: helpers `deserialize_null_default`, filtrado de elementos `null` en páginas de búsqueda/playlists y ajuste automático de valores negativos de `progress_ms` a `0` (`deserialize_opt_u32_clamped`).
- **Límite de búsqueda compatible con Dev Mode**: el límite de resultados por categoría en `/v1/search` se acota a un máximo de 10 ítems.
- **Respaldos en inicio de reproducción (`start_playback`)**:
  - Si Spotify devuelve `403` o `Restriction violated` al reproducir un contexto (álbum/playlist), la app reintenta automáticamente enviando la lista explícita de URIs de las canciones y el índice seleccionado.
  - Si falla la reanudación porque el dispositivo perdió el contexto activo, reintenta reproducir directamente la pista/episodio actual desde su última posición conocida (`progress_ms`).

---

## 2. Control de Rate Limiting (HTTP 429), Caché y Polling desacoplado

En el código base original, el *tick rate* de la UI, las verificaciones de "Me gusta" y el refresco de autenticación podían generar ráfagas de solicitudes y disparar errores `429 Too Many Requests`:

- **Polling desacoplado del FPS de la interfaz**:
  - `--tick-rate` / `tick_rate_milliseconds` (por defecto **100 ms**, rango `1..=999`) controla únicamente el refresco visual (teclado, letras sincronizadas y espectro de audio).
  - Nueva opción `--poll-interval` y campo de configuración `playback_poll_interval_milliseconds` (por defecto **4000 ms**, mínimo **1000 ms**) para controlar el intervalo de consultas a la API de reproducción de Spotify.
  - Cuando la reproducción está en pausa o inactiva, el polling se espacia automáticamente a **10 000 ms** (`IDLE_PLAYBACK_POLL_INTERVAL_MS`).
- **Backoff por endpoint ante HTTP 429**:
  - `patches/rspotify` extrae la cabecera `Retry-After` (entero, decimal o fecha RFC 2822) y expone `rate_limit_retry_after`.
  - `src/network.rs` registra ventanas de espera independientes por tipo de endpoint (`ApiEndpoint`), pausando solo el endpoint afectado sin interrumpir la UI con la pantalla modal de error.
- **Caché en memoria de estados guardados**:
  - Se cachean localmente tracks guardados, álbumes guardados, artistas seguidos y podcasts guardados.
  - El chequeo de "Me gusta" de la canción en reproducción solo consulta a Spotify cuando cambia la canción y su ID no está en caché.
- **Refresco de token OAuth protegido**:
  - Se evita el envío repetido de `RefreshAuthentication` en cada iteración del bucle principal usando una bandera *in-flight* y un backoff de 30 segundos en caso de fallo.

---

## 3. Letras sincronizadas y Visualizador de espectro de audio

La pantalla de inicio (`Home`) y la antigua vista de *Audio Analysis* (`v`, cuyo endpoint fue deprecado por Spotify) fueron reemplazadas por un panel combinado de **Now Playing & Lyrics + Espectro de Audio**:

- **Letras sincronizadas (`src/lyrics.rs`)**:
  - Consulta automática a [`lrclib.net`](https://lrclib.net) al cambiar de canción (búsqueda exacta por artista/canción/álbum/duración y respaldo mediante `/api/search`).
  - Parser de formato LRC (`[mm:ss.xx]` / `[mm:ss.xxx]`) que resalta y centra en tiempo real la línea activa según `song_progress_ms`.
  - Soporte para letras planas desplazables manualmente (`j`/`k` o flechas arriba/abajo) e indicador para pistas instrumentales.
- **Espectro de frecuencias en tiempo real (`src/visualizer.rs`, `src/ui/visualizer.rs`)**:
  - En Windows, captura el audio del sistema en tiempo real mediante **WASAPI Loopback** (`winapi`) en un hilo dedicado, sin necesidad de endpoints de análisis de Spotify.
  - FFT radix-2 Cooley-Tukey de 2048 muestras con ventana Hann, agrupada en **16 bandas logarítmicas** (40 Hz a 16 kHz) con suavizado de ataque/caída e indicadores de picos.
  - Renderizado con bloques Unicode (`▁▂▃▄▅▆▇█`) y gradiente de colores.
  - Al presionar `v` se alterna la vista en **pantalla completa**; se puede cerrar con `v`, `Esc`, `Backspace` o `q`.

---

## 4. Corrección de límites de listas y scroll en ventanas pequeñas

En el código original de `spotify-tui`, cada vez que se redimensionaba la terminal se recalculaban `large_search_limit` y `small_search_limit` a partir del alto de la ventana (`size.height`). Al usar la terminal en una esquina o en tamaño reducido, listas como **Recently Played**, **Playlists**, **Liked Songs**, **Albums**, **Artists** o **Podcasts** solo pedían a Spotify los pocos elementos que cabían en pantalla, impidiendo bajar para ver el resto de la lista. Además, `app.large_search_limit` quedaba fijo en `20` y desincronizado respecto a `network.large_search_limit`.

Cambios realizados:

- **Límites fijos e independientes del tamaño de ventana**:
  - `DEFAULT_LARGE_SEARCH_LIMIT = 50` (máximo estándar de la API de Spotify para historial reciente, playlists, biblioteca, álbumes y episodios).
  - `DEFAULT_SMALL_SEARCH_LIMIT = 10` (máximo permitido por Spotify en búsqueda).
  - Ambos valores se mantienen sincronizados entre `App` y `Network` y no se reducen al achicar la ventana.
- **Scroll de tablas corregido para cualquier alto (`src/ui/mod.rs`)**:
  - `calculate_table_offset` calcula las filas visibles reales (`height.saturating_sub(3)` descontando bordes y cabecera), permitiendo desplazarse por toda la lista incluso en ventanas muy pequeñas (`height <= 5`).
  - Se protegieron los cálculos de ancho de columnas con `saturating_sub` para evitar errores de *underflow* en terminales muy estrechas.

---

## 5. Navegación, Hotkeys y Menú de Ayuda (`?`)

- **Tecla `Backspace` global**: vuelve a la vista anterior en la pila de navegación (y cierra el menú de ayuda), evitando además quedar atrapado en el cuadro de búsqueda (`ActiveBlock::Input`) al regresar desde resultados de búsqueda.
- **Navegación fluida hacia la barra de búsqueda**: en modo *hover*, subir (`k` / `↑`) desde bloques principales permite enfocar el cuadro de búsqueda (`Input`), y bajar (`j` / `↓`) o ir a la derecha (`l` / `→`) devuelve el foco a la biblioteca o al panel principal.
- **Cierre consistente con `Esc`**: `Esc` cierra ahora también la vista de letras y espectro en pantalla completa (`ActiveBlock::Analysis`).
- **Paginación del menú de ayuda mejorada**:
  - `help_menu` respeta los atajos configurados de `next_page` y `previous_page` además de `j`/`k`/`Ctrl+d`/`Ctrl+u`.
  - Se corrigió `calculate_help_menu_offset` (`>=` en lugar de `>`) para evitar aterrizar en una última página vacía.
- **Menú de ayuda (`src/ui/help.rs`) completo y verificado**:
  - Se auditaron todos los handlers y se añadieron las hotkeys faltantes o desactualizadas:
    - Generales: `<Ctrl+c>` (salir inmediatamente), `?` (abrir ayuda), `v` (letras y espectro en pantalla completa), `<Backspace>` (volver), `<Esc>` (hover / cerrar pantalla completa).
    - Letras planas: `j`/`k` / flechas / `Ctrl+n`/`Ctrl+p` en `Home` y pantalla completa.
    - Guardado / seguimiento / eliminación: `s` en Playbar, Basic View y Shows; `w` en Search, Artist y Album; `D` en Artists, Albums, Playlists, Podcasts, Shows y Search.
    - Cuadro de búsqueda: `<Ctrl+b>`, `<Ctrl+f>`, `<Home>`, `<End>`, `<Backspace> | <Ctrl+h>` y `<Delete> | <Ctrl+d>`.
    - Navegación en menú de ayuda y en diálogos de confirmación (`←`/`→`, `<Enter>`, `<Esc>`/`q`/`<Backspace>`).

---

## 6. Script lanzador integrado para Windows (`spotify.ps1`)

Se agregó `spotify.ps1` para iniciar `librespot` automáticamente junto con `spt` en Windows:

- Inicia `librespot` oculto en segundo plano con bitrate de 320 kbps, normalización de volumen y caché en `%LOCALAPPDATA%\librespot`.
- Gestiona el primer inicio de sesión OAuth mostrando la URL si el navegador no se abre automáticamente.
- Cierra `librespot` al salir de `spt` (salvo que se use `-KeepAlive`).
- Parámetros disponibles:
  - `-DeviceName <nombre>` (por defecto `"TerminalPC"`)
  - `-KeepAlive` (mantiene `librespot` abierto al cerrar `spt`)
  - `-Relogin` (borra credenciales cacheadas y reautentica)
  - `-Restart` (reinicia el proceso `librespot`)
  - Argumentos adicionales se reenvían directamente a `spt` (por ejemplo, `.\spotify.ps1 --poll-interval 5000`).

---

## 7. Mapa de archivos agregados y modificados

### Archivos nuevos
- `patches/rspotify/` — Parche local de `rspotify` para la Spotify Web API actual y manejo de `Retry-After`.
- `src/lyrics.rs` — Cliente de `lrclib.net` y parser de letras sincronizadas LRC.
- `src/visualizer.rs` — Captura WASAPI Loopback (Windows) y cálculo de espectro FFT de 16 bandas.
- `src/ui/visualizer.rs` — Interfaz TUI para letras sincronizadas y espectro de frecuencias.
- `spotify.ps1` — Lanzador PowerShell para `librespot` + `spt`.
- `README_CHANGES.md` — Este documento.

### Archivos modificados
- `Cargo.toml` / `Cargo.lock` — Dependencias `reqwest`, `winapi` (Windows) y `[patch.crates-io]` de `rspotify`.
- `src/main.rs` — Flags `--poll-interval`, validación de `--tick-rate`, eliminación del recorte de límites por altura de ventana y refresco OAuth protegido.
- `src/app.rs` — Constantes `DEFAULT_LARGE_SEARCH_LIMIT` (50) y `DEFAULT_SMALL_SEARCH_LIMIT` (10), estado de letras/visualizador, scheduling de polling/auth y fix de paginación de ayuda.
- `src/user_config.rs` — `DEFAULT_TICK_RATE_MS` (100 ms), `playback_poll_interval_milliseconds` (4000 ms, mín. 1000 ms).
- `src/network.rs` — Cachés de biblioteca, backoff por endpoint ante `429`, fallbacks de `start_playback`, carga de letras y pruebas unitarias.
- `src/ui/mod.rs` — `Home` con letras/espectro, scroll de tablas corregido para ventanas pequeñas (`calculate_table_offset`), anchos de columna seguros y encabezado de ayuda actualizado.
- `src/ui/audio_analysis.rs` — Vista pantalla completa de letras + espectro.
- `src/ui/help.rs` — Documentación completa de todas las hotkeys y prueba unitaria de cobertura.
- `src/handlers/` (`mod.rs`, `analysis.rs`, `album_tracks.rs`, `common_key_events.rs`, `empty.rs`, `help_menu.rs`, `input.rs`, `track_table.rs`) — `Backspace` global, `Esc` en pantalla completa, scroll de letras, navegación con `Input`, URIs de respaldo al reproducir y paginación en Help.

---

## 8. Compilación y pruebas

```powershell
# Ejecutar toda la suite de pruebas unitarias
cargo test

# Compilar binario optimizado
cargo build --release
```
