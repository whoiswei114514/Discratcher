# Discratcher External Plugin Specification (`apiVersion: 1`)

<p align="center">
  English | <a href="PLUGIN_SPEC.zh-CN.md">简体中文</a>
</p>

Discratcher decouples third-party DCC tools, game studio bridges, file importers, AI agent bridges, custom hologram optical solvers, optical disc burn backends, and declarative inspector UI extensions from its core codebase. Every external integration lives in an independent repository under an SPDX-compatible license (`GPL-3.0-or-later` recommended) and integrates through a declarative **`discratcher-plugin.json`** manifest plus Discratcher's **Local HTTP Bridge** / **Plugin Runtime Host**.

---

## Overview & Architecture Boundary

- **Core Isolation (`crates/disc-core`)**: The plugin system lives exclusively in the Tauri shell (`src-tauri/src/plugins.rs`, `src-tauri/src/bridge.rs`, `src-tauri/src/lib.rs`) and the frontend (`src/components/PluginManagerCard.vue`, `src/components/PluginUiPanels.vue`), leaving `crates/disc-core` untouched.
- **No Hardcoded Domains**: Discratcher contains no hardcoded third-party paths, plugin IDs, scripts, solver variants, or domain-specific integrations.
- **100% Graceful Fallback**: When no plugins are installed or enabled (or when an active `holoSolver` plugin omits an operation from `supports`), Discratcher transparently falls back to its built-in upstream `disc-core` implementation and native burn backends.
- **Storage & State Paths**:
  - Installed plugins live under `<appDataDir>/plugins/<id>/`:
    - Windows: `%APPDATA%\dev.popcornboom.discratcher\plugins\<id>\`
    - macOS: `~/Library/Application Support/dev.popcornboom.discratcher/plugins/<id>/`
    - Linux: `$XDG_DATA_HOME/dev.popcornboom.discratcher/plugins/<id>/`
  - Enable flags, configured `hostPath`, install source, and install timestamps persist in `<appDataDir>/plugins-state.json`.

---

## 1. Archive, Repository & Release Layout

A plugin package (`.zip` archive, local directory, GitHub `owner/repo` / repository URL, or direct `.zip` download URL) must place `discratcher-plugin.json` at the root (or inside a single top-level wrapper folder, such as GitHub release zipballs):

```text
my-discratcher-plugin/
├── discratcher-plugin.json   # Required Schema v1 manifest
├── plugin.ps1                # Windows runner script (optional)
├── plugin.py                 # macOS / Linux runner script (optional)
├── my-solver-binary(.exe)    # Native executable (optional, for holoSolver / burnBackend)
└── ...                       # Host add-on files, C#/Python/Rust sources, README, LICENSE
```

When installing from `owner/repo` on GitHub without an explicit archive URL, Discratcher queries the latest GitHub Release first and prefers a platform-specific release `.zip` asset matching the host OS/architecture (`windows-x86_64`, `macos-aarch64` / `macos-x86_64` / `macos-universal`, `linux-x86_64` / `linux-aarch64`) before falling back to the repository zipball. Unix executables inside extracted `.zip` archives automatically receive `0o755` permissions (or preserve existing `0o111` bits).

---

## 2. Manifest Schema v1 (`discratcher-plugin.json`)

```json
{
  "apiVersion": 1,
  "id": "example-host-bridge",
  "name": "Example Host Bridge",
  "nameZh": "示例宿主插件",
  "version": "1.2.0",
  "license": "GPL-3.0-or-later",
  "author": "your-name",
  "repository": "https://github.com/owner/example-host-bridge",
  "description": "Short English summary.",
  "descriptionZh": "简短中文说明。",
  "platforms": ["windows", "macos", "linux"],
  "capabilities": [
    "3dModel",
    "picture",
    "sequence",
    "liveSync",
    "fileImporter",
    "holoSolver",
    "burnBackend",
    "uiPanels",
    "customActions"
  ],
  "hostApp": {
    "label": "Host App",
    "labelZh": "宿主程序",
    "pathKind": "file",
    "fileFilter": { "name": "Executable", "extensions": ["exe", "app"] },
    "detect": {
      "windows": ["%PROGRAMFILES%/Vendor/App */app.exe", "PATH:app.exe"],
      "macos": ["/Applications/App.app/Contents/MacOS/App"],
      "linux": ["PATH:app", "/usr/bin/app"]
    }
  },
  "actions": {
    "status": {
      "windows": ["${pluginDir}/my-plugin${exeExt}", "status"],
      "unix": ["${pluginDir}/my-plugin${exeExt}", "status"]
    },
    "installHostAddon": {
      "label": "Install / Update Add-on",
      "labelZh": "安装／更新扩展",
      "command": {
        "windows": ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "plugin.ps1", "install"],
        "unix": ["python3", "plugin.py", "install"]
      }
    },
    "uninstallHostAddon": {
      "label": "Remove Add-on",
      "labelZh": "移除扩展",
      "command": {
        "windows": ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "plugin.ps1", "uninstall"],
        "unix": ["python3", "plugin.py", "uninstall"]
      }
    },
    "launch": [
      {
        "id": "default",
        "label": "Launch Host",
        "labelZh": "启动宿主",
        "command": {
          "windows": ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "plugin.ps1", "launch"],
          "unix": ["python3", "plugin.py", "launch"]
        }
      }
    ],
    "custom": [
      {
        "id": "copy-config",
        "label": "Copy Client Config",
        "labelZh": "复制客户端配置",
        "refreshAfter": true,
        "command": {
          "windows": ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "plugin.ps1", "copy-config"],
          "unix": ["python3", "plugin.py", "copy-config"]
        }
      }
    ]
  },
  "fileImporters": [
    {
      "extensions": ["ext"],
      "label": "Import .ext via Host",
      "labelZh": "通过宿主导入 .ext",
      "command": {
        "windows": ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "plugin.ps1", "import-file"],
        "unix": ["python3", "plugin.py", "import-file"]
      }
    }
  ],
  "holoSolver": {
    "priority": 100,
    "workerCommand": {
      "windows": ["${pluginDir}/my-solver.exe", "worker"],
      "unix": ["${pluginDir}/my-solver", "worker"]
    },
    "buildIsoCommand": {
      "windows": ["${pluginDir}/my-solver.exe", "build-iso", "--request", "${requestPath}"],
      "unix": ["${pluginDir}/my-solver", "build-iso", "--request", "${requestPath}"]
    },
    "supports": [
      "solveWeights",
      "responseTables",
      "prepare",
      "buildIso",
      "loadMesh",
      "advisor",
      "renderPreview"
    ]
  },
  "burnBackend": {
    "priority": 100,
    "platforms": ["windows"],
    "command": {
      "windows": [
        "${pluginDir}/my-burner.exe",
        "burn",
        "--drive", "${driveId}",
        "--iso", "${isoPath}",
        "--speed", "${speed}"
      ]
    },
    "verifyFlag": "--verify",
    "supportsVerify": true,
    "supportsSpeed": true,
    "cancelSignal": "stdin"
  },
  "uiPanels": [
    {
      "slot": "animation",
      "title": "Sequence Options",
      "titleZh": "序列扩展参数",
      "controls": []
    }
  ],
  "mcp": {
    "autoDeriveFromUiPanels": true,
    "toolExtensions": {},
    "parameters": {},
    "tools": [],
    "resources": []
  }
}
```

### Field Rules & Token Expansion

- **`apiVersion`**: Must equal `1` (`schemaVersion` is accepted as a serde input alias). All existing Schema v1 plugins remain compatible without modification.
- **`id`**: `2–64` characters matching `^[a-z0-9][a-z0-9._-]{1,63}$`, must not contain `..`.
- **`platforms`**: Optional array (`windows`, `macos`, `linux`). Empty means all platforms.
- **`PlatformCmd`**: Object with keys `windows`, `macos`, `linux`, `unix` (fallback for `macos` & `linux`), `default`. Working directory is pinned to `DISCRATCHER_PLUGIN_DIR`.
  - **`${pluginDir}`**: Expands to the absolute installed plugin directory path.
  - **`${exeExt}`**: Expands to `.exe` on Windows, empty string `""` on macOS/Linux.
- **`hostApp.pathKind`**: Must be `"file"` or `"directory"`. `detect` patterns support `PATH:<exe>`, `%ENVVAR%`, `~/`, and `*` version wildcards (version sorting prefers `4.10 > 4.2`).

---

## 3. Extension Contracts (`holoSolver`, `burnBackend`, `uiPanels`)

### A. `holoSolver` (Optical Solver, Mesh Loader, Advisor & Preview Worker)

Discratcher selects the highest-`priority` enabled plugin declaring `holoSolver` for the current OS. When no solver plugin is enabled (or when an operation is absent from `supports`), Discratcher transparently falls back to its built-in upstream `disc-core` implementation.

1. **Persistent Line-Delimited JSON-RPC Worker (`workerCommand`)**:
   - Reads one JSON line per request on **stdin**: `{"id": 1, "op": "<op>", "params": {...}}`
   - Writes one JSON line per response on **stdout**: `{"id": 1, "ok": true, "result": ...}` or `{"id": 1, "ok": false, "error": "..."}`
   - Supported `op` values matching `supports`:
     - `ping`: `{}` -> `{ "ok": true }` (health check)
     - `solveWeights`: `{ scene, options, preset, tone }` -> `{ bytesBase64 }`
     - `responseTables`: `{ preset, deadZoneCarriers }` -> `{ bytesBase64 }`
     - `prepare`: `{ channelBitLengthNm }` -> `{ ok: true }`
     - `loadMesh`: `{ path }` -> `{ bytesBase64 }` (returns `DMSH` v1 or `DMSH` v2 with vertex colours/UV/atlas)
     - `referenceDvdPreset`: `{ discSizeCm }` -> `DiscGeometryPreset` JSON
     - `advise`: `{ scene?, preset, lampMm, distanceMm, goal?, viewCount?, frameCount? }` -> advisor report JSON
     - `renderPreview`: `{ scene, options, preset, eyeOffsetMm?, turnDeg, tiltDeg, headXMm, size, groove }` -> `{ width, height, meanLuma, p95Luma, maxLuma, litCoverageRatio, clippedRatio, pngBase64 }`
     - `shutdown`: `{}` -> clean exit
2. **ISO Build Subprocess (`buildIsoCommand`)**:
   - Invoked with `${requestPath}` pointing to JSON `{ scene, options, preset, tone, outputIsoPath, discImage }`.
   - Emits progress JSON lines on **stdout**: `{"type": "progress", "percent": 0..100, "mbPerS": ..., "maxSectorDarkRatio": ...}`.
   - Ends with `{"type": "done", "summary": {...}}`. Listens on **stdin** for `"cancel"` to abort.

### B. `burnBackend` (Optical Disc Burn Provider)

Discratcher selects the highest-`priority` enabled plugin declaring `burnBackend` for the current OS (`platforms` filter supported). When none is enabled, Discratcher falls back to upstream `disc_core::drive`.

- Expands `${driveId}`, `${isoPath}`, `${speed}` in `command`, and appends `verifyFlag` when `verify && supportsVerify`.
- Emits line-delimited JSON progress on **stdout**: `{"type": "progress", "fraction": 0.0..1.0, "message": "..."}` (also accepts `percent`), then `{"type": "done", "ok": true}`.
- Listens on **stdin** for `"cancel"` when the user cancels the burn.

### C. `uiPanels` (Declarative Inspector Extensions)

Any enabled plugin can inject controls into Discratcher's Holo Designer UI slots without frontend core edits:

- **`slot` targets** (and optional multi-slot `slots: string[]`, `collapsible?: boolean`, `collapsibleInSlots?: string[]`):
  - `"model"` — inside Model Settings (patches selected `HoloSceneObject`s)
  - `"animation"` — inside Animation/Sequence Settings (patches selected sequence `HoloImage`s)
  - `"animationFrame"` — inside Animation Settings when a single frame is selected (often paired with `collapsibleInSlots: ["animationFrame"]`)
  - `"picture"` — inside Picture/Image Settings (patches selected still `HoloImage`s)
  - `"sceneLighting"` — inside Scene Lighting Settings (patches `lampMm`, `distanceMm`, or custom scene-level fields such as `eyeOffsetMm` / `fiducial`)
  - `"groupLighting"` — inside a viewing group's own Lighting Settings (often paired with `collapsibleInSlots: ["groupLighting"]`)
  - `"calibration"` — inside Calibration Advanced settings (`CalibrateView.vue`, patches persisted `discratcher.calibration.pluginOptions` passed to `calibrationHook`)
- **Control `type` values**:
  - `"heading"` (section divider + title, optional `help` tooltip; used for grouping controls inside a panel)
  - `"toggle"` (`boolean`)
  - `"segmented"` (`options: [{ value, label, labelZh?, help?, helpZh? }]`)
  - `"select"` (`options: [{ value, label, labelZh?, help?, helpZh? }]`)
  - `"slider"` (`min`, `max`, `step`, `unit`)
  - `"vec2"` (`[number, number]`, renders X / Y sliders)
  - `"presetButtons"` (`buttons: [{ id, label, labelZh?, patch: {...} }]`)
- **Conditional visibility**:
  - `"visibleWhen": { "field": "<key>", "equals"?: ..., "notEquals"?: ..., "in"?: [...], "all"?: [...], "any"?: [...], "not"?: {...} }` evaluates against the live item/scene/option value or that control's `default`. `all` combines nested rules with logical AND, `any` with logical OR, and `not` negates a nested rule.

### C2. `calibrationHook` (Pre-Burn & Post-Measure Calibration Extension)

Plugins declaring `calibrationHook` can adjust calibration burn defaults/margins before burning (`prepareBurn`) and post-process/refit `(result, points, options)` after measurement (`postMeasure`, e.g., custom angle correction smoothing, outlier rejection, twist/geometry trim):

```json
"calibrationHook": {
  "priority": 100,
  "platforms": ["windows", "macos", "linux"],
  "command": {
    "windows": ["${pluginDir}/my-calib.exe", "hook"],
    "unix": ["${pluginDir}/my-calib", "hook"]
  },
  "supports": ["prepareBurn", "postMeasure"]
}
```

- Receives one JSON line on **stdin** (`DISCRATCHER_CALIBRATION_STAGE` set to `prepareBurn` or `postMeasure`) and prints one JSON line `{ "ok": true, ... }` on **stdout** within 30 seconds.
- On `postMeasure`, Discratcher re-validates returned `preset` via `Spiral::new`, `calib::correction::check`, and `disc_check::spec_problem` before accepting it.
- Returning `"skipAutoAngleCorrection": true` with an empty `angleCorrection` persists an opt-out in `preset-meta.json` (and on the calibration record) so `correct_from_records` never silently re-adds the curve.
- Retroactive preset tooling can also use `GET /calibrations` and `POST /presets/save` on the Local HTTP Bridge (emitting `bridge://presets-changed` to refresh the UI).
- **`mcp`**: Optional Schema v1 JSON object for declarative MCP tool/parameter/resource discovery; preserved verbatim in `GET /plugins` so MCP servers (such as `discratcher-mcp-plugin`) require zero merges when plugins change.
- **Lossless Extension Field Persistence**:
  - Any unknown custom keys added by plugins on `HoloScene`, positions, or items are preserved end-to-end across `design.json` save/open, template save/open, undo/redo (using Vue-Proxy-safe `clonePlain`), live sync, `holoSolver` RPC, and Local HTTP Bridge commands.

### D. `mcp` (Declarative MCP Support & Zero-Merge Extension Contract)

Plugins self-declare their Model Context Protocol (MCP) tools, parameter extensions, and resources directly inside `discratcher-plugin.json`. `discratcher-mcp-plugin` reads these declarations live from `GET /plugins` — adding or updating a plugin **never requires editing or merging into `discratcher-mcp-plugin`**.

1. **Zero-Boilerplate Auto-Derivation from `uiPanels`** (`autoDeriveFromUiPanels`, default `true`):
   - Controls declared in `uiPanels` automatically project into matching core MCP tool schemas and `discratcher://parameters`:
     - `model` -> `discratcher_import_model` (`properties`) + `discratcher_update_item` (`patch.properties`)
     - `picture` -> `discratcher_import_picture` (`properties`) + `discratcher_update_item` (`patch.properties`)
     - `animation` -> `discratcher_import_sequence` (`properties`) + `discratcher_update_item` (`patch.properties`)
     - `sceneLighting` -> `discratcher_set_params` + `discratcher_set_lighting` (`properties`); `presetButtons[].patch` entries also populate `discratcher://parameters.lampPresets`
   - Control mapping: `toggle` -> `boolean`, `slider` -> `number` (with `minimum`/`maximum`), `vec2` -> 2-number `array`, `segmented`/`select` -> inferred `type` + `enum` + option descriptions. `presetButtons` and `_`-prefixed fields are excluded from raw tool inputs.

2. **Explicit `mcp` Manifest Schema**:
   ```json
   "mcp": {
     "autoDeriveFromUiPanels": true,
     "toolExtensions": {
       "discratcher_export_iso": {
         "descriptionAppend": "Optional text appended to core tool description.",
         "properties": {
           "customFlag": { "type": "boolean", "description": "Plugin-specific flag." }
         },
         "patchProperties": {}
       }
     },
     "parameters": {
       "myFeature": { "mode": ["fast", "quality"] }
     },
     "tools": [
       {
         "name": "my_plugin_action",
         "description": "Invoke a plugin action through Discratcher's Local Bridge.",
         "inputSchema": {
           "type": "object",
           "properties": { "example": { "type": "string" } }
         },
         "dispatch": { "kind": "pluginAction", "actionId": "run-demo", "timeoutSec": 60 }
       }
     ],
     "resources": [
       {
         "uri": "discratcher://plugin/my-plugin/capabilities",
         "name": "My Plugin Capabilities",
         "description": "Structured capability summary.",
         "mimeType": "application/json",
         "source": { "kind": "inline", "data": { "version": "1.0.0" } }
       }
     ]
   }
   ```
   - `parameters` merges into `discratcher://parameters` under `extensions.<pluginId>` (while `uiPanels` defaults/options also populate `slots.<slot>.<field>`).
   - `toolExtensions.<coreToolName>` supports `descriptionAppend`, `properties`, and `patchProperties` (merged into `properties.patch.properties`, e.g., for `discratcher_update_item`).

3. **Safe `dispatch` Kinds for `mcp.tools[]`**:
   All custom tool executions route through Discratcher's loopback HTTP Bridge (never arbitrary host shell execution from MCP):
   - **`pluginAction`**: `{ "kind": "pluginAction", "actionId": "<actions.custom[].id>", "timeoutSec"?: 120 }` -> `POST /plugins/action` with `{ id, actionId, args }` (delivered via `DISCRATCHER_ACTION_ARGS_JSON`).
   - **`pluginLaunch`**: `{ "kind": "pluginLaunch", "target": "<actions.launch[].id>" }` -> `POST /plugins/launch` with `{ id, target }`.
   - **`fileImport`**: `{ "kind": "fileImport", "filePathArg"?: "filePath", "defaultOptions"?: {} }` -> `POST /plugins/import-file` with `{ filePath, options }`.
   - **`sceneCommand`**: `{ "kind": "sceneCommand", "op": "<op>", "defaults"?: {} }` -> `POST /scene/command` with `{ ...defaults, ...args, op }`.
   - **`bridgeHttp`**: `{ "kind": "bridgeHttp", "method": "GET"|"POST", "path": "<path>", "defaults"?: {}, "timeoutSec"?: 120 }` — restricted to allowlisted prefixes: `/status`, `/scene`, `/presets`, `/drives`, `/advisor`, `/render-preview`, `/export-iso`, `/burn/`, `/import/`, `/plugins/importers`, `/plugins/import-file`. Paths with `..`, query smuggling, external URLs, or plugin mutation routes (e.g. `/plugins/remove`) are rejected.

4. **`mcp.resources[].source` Kinds**:
   - **`inline`**: `{ "kind": "inline", "data"?: <json> | "text"?: "<string>" }`
   - **`pluginAction`**: `{ "kind": "pluginAction", "actionId": "<actions.custom[].id>", "timeoutSec"?: 60 }`
   - Every declared resource URI **must** start with `discratcher://plugin/<pluginId>/`.

5. **Naming, Priority & Compatibility Guardrails**:
   - Tool names must match `^[a-z][a-z0-9_]{2,63}$`.
   - Built-in core `discratcher_*` tool names are reserved and cannot be overridden by plugins.
   - Duplicate custom tool names or resource URIs resolve deterministically by `(-priority, pluginId)` (using `max(holoSolver.priority, burnBackend.priority, 50)`).
   - Only `enabled && platformSupported` plugins contribute tools, extensions, and resources.
   - When talking to older Discratcher hosts that strip unknown manifest fields, `discratcher-mcp-plugin` falls back to reading `"mcp"` directly from `<installDir>/discratcher-plugin.json`.

---

## 4. Environment Variables & Action Stdout Contract

Discratcher executes every plugin command with:

- `DISCRATCHER_PLUGIN_DIR` — Installed plugin folder
- `DISCRATCHER_HOST_PATH` — Configured or auto-detected host path (empty if none)
- `DISCRATCHER_BRIDGE_URL` — Active loopback URL (e.g. `http://127.0.0.1:47821`)
- `DISCRATCHER_BRIDGE_JSON` — Path to `bridge.json` discovery file
- `DISCRATCHER_CACHE_DIR` — Dedicated writable scratch/export folder per plugin
- `DISCRATCHER_LAUNCH_TARGET` — Present during `launch` (`launch[].id`)
- `DISCRATCHER_ACTION_ID` — Present during `custom` (`custom[].id`)
- `DISCRATCHER_ACTION_ARGS_JSON` — Optional JSON object passed via `POST /plugins/action` (`args`) or MCP `pluginAction` dispatch during `custom`
- `DISCRATCHER_INPUT_FILE` & `DISCRATCHER_IMPORT_OPTIONS_JSON` — Present during `fileImporters`

All action commands MUST print a single UTF-8 JSON object to **stdout** (on Windows PowerShell 5.1 explicitly set `[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)`):

- **`status` / `installHostAddon` / `uninstallHostAddon`**: `{ "ok": true, "hostDetected": true, "hostPath": "...", "addonInstalled": true, "launchTargets": ["default"], "detail": "Ready", "detailZh": "已就绪" }`
- **`launch`**: `{ "ok": true }`
- **`custom`** (`actions.custom[]`): `{ "ok": true, "copyText": "...", "message": "...", "messageZh": "..." }`
- **`import-file`**: `{ "ok": true, "import": { "kind": "model" | "picture" | "sequence", "path": "...", ... } }`

---

## 5. Local HTTP Bridge API (`bridge.json` & `127.0.0.1:47821–47830`)

Discratcher writes `%APPDATA%\dev.popcornboom.discratcher\bridge.json` (Windows), `~/Library/Application Support/dev.popcornboom.discratcher/bridge.json` (macOS), or `$XDG_DATA_HOME/dev.popcornboom.discratcher/bridge.json` (Linux):

```json
{
  "version": 1,
  "pluginApiVersion": 1,
  "app": "Discratcher",
  "port": 47821,
  "url": "http://127.0.0.1:47821",
  "pluginsDir": "..."
}
```

Endpoints exposed on `127.0.0.1:<port>`:

- `GET /health` — `{ ok, app, version, pluginApiVersion, pid, desktop, hasWindow, busy, port, hasScene, options, linkedKeys, installedPlugins }`
- `GET /status` — `{ bridge, installedPlugins, hasScene, designDir, activePresetId, options, linkedKeys, itemCounts }`
- `GET /scene` & `POST /scene` — Read the live scene (or open `{ designDir }` on disk)
- `POST /scene/command` — Dispatch scene commands (`new_design`, `set_params`, `manage_position`, `manage_crop`, `update_item`, `reorder_item`, `remove_item`, `set_lighting`, `save_design`, `open_design`); unknown extension keys are preserved transparently
- `GET /presets` — List DVD/CD calibration presets from `presets.json`
- `GET /drives` — Probe optical drives and inserted media
- `POST /advisor` — Optical physics diagnostics & viewing-zone suitability (delegated to active `holoSolver` plugin)
- `POST /render-preview` — Solve active/saved scene and return diagnostics + optional PNG (`pngBase64`, delegated to active `holoSolver` plugin)
- `POST /export-iso` — Build hologram ISO without burning (uses `holoSolver` plugin when installed, else `disc-core`)
- `GET /burn/status`, `POST /burn/start`, `POST /burn/cancel` — Asynchronous ISO build & optical disc burn (uses `burnBackend` plugin when installed, else `disc_core::drive`)
- `POST /import/model` — Stage & import `.glb`/`.gltf`/`.obj` (`path`, `name`, `colour`, `mode`, `tiltDeg`, `motion`, `positionMm`, `rotationDeg`, `scaleMm`, `sourceKey`, `liveUpdate`, `focusWindow`, plus extension fields)
- `POST /import/picture` — Stage & import PNG/JPG/WebP (`path`, `name`, `colour`, `exposure`, `sourceKey`, `liveUpdate`, `focusWindow`, plus extension fields)
- `POST /import/sequence` — Stage & import frame sequence (`frames[]` or `dir`, `name`, `colour`, `tiltDeg`, `exposure`, `sourceKey`, `liveUpdate`, `focusWindow`, plus extension fields)
- `GET /plugins`, `POST /plugins/{refresh,install,update,remove,enable,host-path,install-addon,uninstall-addon,launch,action}`, `GET /plugins/importers`, `POST /plugins/import-file` — Manage external Schema v1 plugins and custom importers over Local Bridge (`POST /plugins/action` accepts an optional `args` JSON object forwarded via `DISCRATCHER_ACTION_ARGS_JSON`)
- `POST /window/focus` / `POST /window/takeover` — Bring the running Discratcher window to front or coordinate desktop handover

---

## 6. Security & Validation Model

- **Archive & Download Limits**:
  - `MAX_ARCHIVE_BYTES = 50 MB`, `MAX_ARCHIVE_ENTRIES = 500`, `DOWNLOAD_TIMEOUT = 90 s`.
  - Zip-slip and `..` parent path traversal entries are rejected before extraction; installs stage into a temporary directory and atomically swap with backup rollback on failure.
- **Command Execution Confinement**:
  - `validate_command_safety` ensures any path-like `argv[0]` canonicalizes inside `DISCRATCHER_PLUGIN_DIR`, rejects `..` parent traversal across arguments, and pins CWD to `DISCRATCHER_PLUGIN_DIR`.
- **Loopback-Only HTTP Bridge**:
  - Binds strictly to `127.0.0.1` (`47821–47830`), validates the HTTP `Host` header against DNS rebinding (`403 Forbidden`), and enforces `64 KB` max header size, `16 MB` max body size, and a `5 s` read timeout.

---

## 7. Plugin Authoring Quick Start

1. **Create `discratcher-plugin.json`** (and any scripts or native binaries) in a folder:
   ```json
   {
     "apiVersion": 1,
     "id": "my-custom-tool",
     "name": "My Custom Tool",
     "version": "0.1.0",
     "license": "GPL-3.0-or-later",
     "actions": {
       "status": {
         "windows": ["powershell", "-NoProfile", "-File", "plugin.ps1", "status"],
         "unix": ["python3", "plugin.py", "status"]
       }
     }
   }
   ```
2. **Test locally**: Open **Settings → Plugins** in Discratcher and install from your local folder (or via `POST /plugins/install`).
3. **Publish**: Push to a GitHub repository and attach platform release archives named with `windows-x86_64`, `macos-aarch64`, `macos-x86_64`, `macos-universal`, `linux-x86_64`, or `linux-aarch64` `.zip` suffixes so **Install / Check for updates** picks the matching binary automatically.

---

## 8. Reference Open-Source Plugins

All five companion plugins are maintained independently under SPDX-compatible licenses (e.g., `GPL-3.0-or-later` / `LicenseRef-GPLv3-NC-1.0`):

| Plugin Repository | Hooks Used | Purpose |
| --- | --- | --- |
| [`discratcher-holo-solver-plugin`](https://github.com/whoiswei114514/discratcher-holo-solver-plugin) | `holoSolver`, `uiPanels`, `viewportEditors`, `mcp` | Joint multi-frame sequence solver, Uniform & Adaptive Hogel, radial strips, sectors with top-down unfolded editor, spin solving, optical advisor & headless preview |
| [`discratcher-win-burner-plugin`](https://github.com/whoiswei114514/discratcher-win-burner-plugin) | `burnBackend`, `mcp` | Windows direct-SCSI DVD-R DAO burner (aligned buffers, volume locking, `0x5C` buffer gating, `2,295,104` sector cap) |
| [`discratcher-calibration-enhancer`](https://github.com/whoiswei114514/discratcher-calibration-enhancer) | `calibrationHook`, `uiPanels`, `customActions`, `mcp` | Toggleable angle correction tuning (`auto`/`force`/`off`, kernel/MAD outlier filter), manual twist & geometry trim, burn safeguards, and retroactive preset refitting |
| [`discratcher-mcp-plugin`](https://github.com/whoiswei114514/discratcher-mcp-plugin) | `actions.custom`, Local Bridge | Model Context Protocol (MCP) server with zero-merge dynamic discovery of plugin-declared tools, parameters, and resources |
| [`discratcher-blender-bridge`](https://github.com/whoiswei114514/discratcher-blender-bridge) | `hostApp`, `fileImporters`, `mcp`, Local Bridge | Blender add-on, `.blend` importer & live scene sync |
| [`discratcher-koikatsu-bridge`](https://github.com/whoiswei114514/discratcher-koikatsu-bridge) | `hostApp`, `mcp`, Local Bridge | Koikatsu Sunshine (`CharaStudio`) BepInEx turntable / sequence export bridge |

---

## 8. Sandboxed Plugin Viewport Editors (`viewportEditors`)

Plugins with the `"viewportEditors"` capability may ship self-contained HTML/CSS/JS stage editors (e.g. `ui/sector-editor.html`) inside their plugin package. Discratcher loads the file strictly confined to `<pluginsDir>/<id>/` (max 2 MiB, `.html`/`.htm`) inside a sandboxed `<iframe sandbox="allow-scripts" :srcdoc>` with zero domain-specific code in the host:

```json
"viewportEditors": [
  {
    "id": "sector-layout",
    "entry": "ui/sector-editor.html",
    "title": "Sector Layout Editor (Top-Down)",
    "titleZh": "圆盘扇区俯视展开编辑",
    "target": "animation",
    "activeWhen": { "field": "multiplex", "equals": "sectors" },
    "options": { "offsetField": "sectorOffsetDeg" }
  }
]
```

- **Host → Plugin `postMessage` events**:
  - `discratcher:viewport:assets`: `{ thumbnails: { [path]: dataUrl } }` (incremental)
  - `discratcher:viewport:state`: `{ spec, locale, theme, panelOpen, radii, lampMm, position, image, frames, selectedFrame }`
- **Plugin → Host `postMessage` events** (verified against `iframe.contentWindow`):
  - `discratcher:viewport:ready`: signals ready to receive initial assets and state
  - `discratcher:viewport:step`: records an Undo history snapshot
  - `discratcher:viewport:selectFrame`: `{ frameIndex: number | null }`
  - `discratcher:viewport:updateFrames`: `{ updates: [{ index, patch }] }` (allowlisted `x`, `y`, `size`, `stretchX`, `stretchY`, `rotationDeg`, `invert`, `contrast`, `brightness` clamped safely)
  - `discratcher:viewport:patchItem`: `{ patch }` (reserved keys `id`, `kind`, `path`, `frames`, `frameId` stripped)
  - `discratcher:viewport:bypass`: switches back to the built-in 3D viewport

Updating a plugin's `ui/*.html` updates the entire canvas editor with zero changes or rebuilds of `discratcher.exe`.
