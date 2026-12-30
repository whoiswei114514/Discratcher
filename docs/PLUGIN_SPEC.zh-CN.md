# Discratcher 外部插件规范（`apiVersion: 1`）

<p align="center">
  <a href="PLUGIN_SPEC.md">English</a> | 简体中文
</p>

Discratcher 将第三方 DCC 工具、游戏工作室桥接、文件导入器、AI 智能体联动、自定义全息光学求解器、光盘刻录后端以及声明式参数面板从核心代码中解耦。每个外部集成均可在独立仓库中以 SPDX 兼容协议（推荐 `GPL-3.0-or-later`）维护，通过声明式 **`discratcher-plugin.json`** 清单与 Discratcher 的 **本地 HTTP 桥接（Local HTTP Bridge）** / **插件运行时宿主** 接入。

---

## 概览与核心边界

- **核心零侵入（`crates/disc-core`）**：整个插件系统完全位于 Tauri 外壳层（`src-tauri/src/plugins.rs`、`src-tauri/src/bridge.rs`、`src-tauri/src/lib.rs`）与前端界面（`src/components/PluginManagerCard.vue`、`src/components/PluginUiPanels.vue`），不修改 `crates/disc-core` 中的任何代码。
- **不硬编码第三方领域**：主程序不硬编码任何第三方软件路径、插件 ID、外部脚本、求解器变体或领域专属逻辑。
- **100% 平滑回退**：未安装或未启用插件时（或 `holoSolver` 插件的 `supports` 列表未声明某项能力时），Discratcher 会无缝回退至上游内置的 `disc-core` 实现与原生刻录后端，行为与原版一致。
- **存储与状态目录**：
  - 已安装插件存放于 `<appDataDir>/plugins/<id>/`：
    - Windows：`%APPDATA%\dev.popcornboom.discratcher\plugins\<id>\`
    - macOS：`~/Library/Application Support/dev.popcornboom.discratcher/plugins/<id>/`
    - Linux：`$XDG_DATA_HOME/dev.popcornboom.discratcher/plugins/<id>/`
  - 启用状态、用户指定的 `hostPath`、安装来源与时间戳持久化保存在 `<appDataDir>/plugins-state.json`。

---

## 1. 插件包与仓库目录结构

插件包（`.zip` 压缩包、本地目录、GitHub `owner/repo` 或仓库 URL、直接 `.zip` 下载链接）必须在根目录（或诸如 GitHub zipball 的单一顶层包裹目录内）放置 `discratcher-plugin.json`：

```text
my-discratcher-plugin/
├── discratcher-plugin.json   # 必需的 Schema v1 清单
├── plugin.ps1                # Windows 运行脚本（可选）
├── plugin.py                 # macOS / Linux 运行脚本（可选）
├── my-solver-binary(.exe)    # 原生可执行文件（可选，用于 holoSolver / burnBackend）
└── ...                       # 宿主扩展文件、C#/Python/Rust 源码、README、LICENSE
```

通过 GitHub `owner/repo` 安装且未指定明确压缩包 URL 时，Discratcher 会优先查询最新 GitHub Release，并自动挑选匹配当前系统/架构的平台压缩包资产（`windows-x86_64`、`macos-aarch64` / `macos-x86_64` / `macos-universal`、`linux-x86_64` / `linux-aarch64`），若未匹配到平台包再回退到仓库源码 zipball。解压到 Unix 平台时，压缩包内的可执行文件会自动补齐 `0o755` 执行权限（或保留原有 `0o111` 权限位）。

---

## 2. 清单格式 Schema v1（`discratcher-plugin.json`）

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

### 字段规则与占位符展开

- **`apiVersion`**：必须为 `1`（输入时同时兼容 `schemaVersion` 别名）。现有 Schema v1 插件无需改动即可向后兼容。
- **`id`**：长度 `2–64` 个字符，匹配 `^[a-z0-9][a-z0-9._-]{1,63}$`，禁止包含 `..`。
- **`platforms`**：可选数组（`windows`、`macos`、`linux`）。为空表示支持全平台。
- **`PlatformCmd`**：可配置 `windows`、`macos`、`linux`、`unix`（作为 `macos` 与 `linux` 的通用回退）、`default` 键。进程工作目录固定为 `DISCRATCHER_PLUGIN_DIR`。
  - **`${pluginDir}`**：展开为当前插件的绝对安装目录。
  - **`${exeExt}`**：Windows 下展开为 `.exe`，macOS/Linux 下展开为空字符串 `""`。
- **`hostApp.pathKind`**：必须为 `"file"` 或 `"directory"`。`detect` 探测模式支持 `PATH:<exe>`、`%ENVVAR%`、`~/` 以及 `*` 版本号通配（版本排序按数值比较，`4.10 > 4.2`）。

---

## 3. 核心扩展协议：`holoSolver`、`burnBackend`、`uiPanels`

### A. `holoSolver`（光学求解器、网格加载、光学顾问与预览 Worker）

Discratcher 会按当前系统挑选已启用且 `priority` 最高的 `holoSolver` 插件。若未启用求解插件（或 `supports` 中未声明对应操作），则自动回退到内置 `disc-core`。

1. **常驻按行分隔 JSON-RPC Worker（`workerCommand`）**：
   - 从 **stdin** 按行读取请求：`{"id": 1, "op": "<op>", "params": {...}}`
   - 向 **stdout** 按行写回响应：`{"id": 1, "ok": true, "result": ...}` 或 `{"id": 1, "ok": false, "error": "..."}`
   - 与 `supports` 对应的 `op`：
     - `ping`: `{}` -> `{ "ok": true }`（连通性健康检查）
     - `solveWeights`: `{ scene, options, preset, tone }` -> `{ bytesBase64 }`
     - `responseTables`: `{ preset, deadZoneCarriers }` -> `{ bytesBase64 }`
     - `prepare`: `{ channelBitLengthNm }` -> `{ ok: true }`
     - `loadMesh`: `{ path }` -> `{ bytesBase64 }`（返回 `DMSH` v1 或带顶点色/UV/图集的 `DMSH` v2）
     - `referenceDvdPreset`: `{ discSizeCm }` -> `DiscGeometryPreset` JSON
     - `advise`: `{ scene?, preset, lampMm, distanceMm, goal?, viewCount?, frameCount? }` -> 光学诊断报告 JSON
     - `renderPreview`: `{ scene, options, preset, eyeOffsetMm?, turnDeg, tiltDeg, headXMm, size, groove }` -> `{ width, height, meanLuma, p95Luma, maxLuma, litCoverageRatio, clippedRatio, pngBase64 }`
     - `shutdown`: `{}` -> 优雅退出
2. **ISO 构建子进程（`buildIsoCommand`）**：
   - 启动时将 `${requestPath}` 替换为包含 `{ scene, options, preset, tone, outputIsoPath, discImage }` 的请求 JSON 文件路径。
   - 在 **stdout** 按行输出进度：`{"type": "progress", "percent": 0..100, "mbPerS": ..., "maxSectorDarkRatio": ...}`。
   - 结束时输出 `{"type": "done", "summary": {...}}`，并在 **stdin** 监听 `"cancel"` 以响应取消。

### B. `burnBackend`（光盘刻录后端）

Discratcher 挑选已启用且匹配当前系统（支持 `platforms` 过滤）的最高 `priority` `burnBackend` 插件；未安装时回退至内置 `disc_core::drive`。

- 在 `command` 中展开 `${driveId}`、`${isoPath}`、`${speed}`，当勾选校验且 `supportsVerify` 为 `true` 时追加 `verifyFlag`。
- 在 **stdout** 按行输出进度 JSON：`{"type": "progress", "fraction": 0.0..1.0, "message": "..."}`（也兼容 `percent`），完成后输出 `{"type": "done", "ok": true}`。
- 用户取消刻录时向 **stdin** 写入 `"cancel"`。

### C. `uiPanels`（声明式属性检查器扩展）

已启用插件可直接向全息设计器检查器注入参数控件，无需修改前端核心代码：

- **可挂载的 `slot` 位置**（亦支持可选多槽位 `slots: string[]`、`collapsible?: boolean`、`collapsibleInSlots?: string[]`）：
  - `"model"` — 模型设置内部（patch 选中的 `HoloSceneObject`）
  - `"animation"` — 动画／序列设置内部（patch 选中的序列 `HoloImage`）
  - `"animationFrame"` — 动画单帧选中时的设置内部（常与 `collapsibleInSlots: ["animationFrame"]` 搭配）
  - `"picture"` — 图片设置内部（patch 选中的单张 `HoloImage`）
  - `"sceneLighting"` — 场景光照设置内部（patch `lampMm`、`distanceMm` 或 `eyeOffsetMm`、`fiducial` 等场景级扩展字段）
  - `"groupLighting"` — 观察组独立光照设置内部（常与 `collapsibleInSlots: ["groupLighting"]` 搭配）
  - `"calibration"` — 标定高级设置内部（`CalibrateView.vue`，写入持久化 `discratcher.calibration.pluginOptions` 并传入 `calibrationHook`）
- **支持的控件 `type`**：
  - `"heading"`（分组分隔线与标题，支持 `help` 提示）
  - `"toggle"`（`boolean`）
  - `"segmented"`（`options: [{ value, label, labelZh?, help?, helpZh? }]`）
  - `"select"`（`options: [{ value, label, labelZh?, help?, helpZh? }]`）
  - `"slider"`（`min`、`max`、`step`、`unit`）
  - `"vec2"`（`[number, number]`，渲染为 X / Y 双滑块）
  - `"presetButtons"`（`buttons: [{ id, label, labelZh?, patch: {...} }]`）
- **条件显示 `visibleWhen`**：
  - `"visibleWhen": { "field": "<key>", "equals"?: ..., "notEquals"?: ..., "in"?: [...], "all"?: [...], "any"?: [...], "not"?: {...} }` 基于当前对象/场景/选项值（若未定义则取该控件 `default`）进行显隐判断；`all` 支持复合 AND，`any` 支持 OR，`not` 支持逻辑取反。

### C2. `calibrationHook`（标定前后处理扩展）

声明 `calibrationHook` 的插件可在刻录标定盘前调整安全默认值/外缘留白（`prepareBurn`），并在测量完成后对 `(result, points, options)` 执行角度修正拟合、异常阶剔除或手动几何微调（`postMeasure`）。宿主在保存前会强制重新校验 `Spiral::new`、`calib::correction::check` 与 `disc_check::spec_problem`；若返回 `"skipAutoAngleCorrection": true`，宿主会将其记录到 `preset-meta.json`，防止 `correct_from_records` 在下次加载时重新自动覆盖。同时本地 Bridge 提供 `GET /calibrations` 与 `POST /presets/save`（触发 `bridge://presets-changed`）。
- **扩展字段无损持久化**：
  - 插件向场景、观测组位置或图层条目写入的未知扩展字段，会在 `design.json` 保存/打开、模板保存/打开、撤销/重做（通过兼容 Vue Proxy 的 `clonePlain`）、实时同步、求解器 RPC 与本地 HTTP Bridge 命令之间完整保留。

### D. `mcp`（声明式 MCP 支持与零合并扩展规范）

插件可直接在其 `discratcher-plugin.json` 中自声明 Model Context Protocol（MCP）工具、参数扩展与资源。`discratcher-mcp-plugin` 会从 `GET /plugins` 实时读取并合成这些声明——**新增或更新任何插件都无需再修改或合并 `discratcher-mcp-plugin`**。

1. **从 `uiPanels` 自动推导（零样板代码）**（`autoDeriveFromUiPanels`，默认为 `true`）：
   - 在 `uiPanels` 中声明的控件会自动投影至对应的核心 MCP 工具 schema 与 `discratcher://parameters`：
     - `model` → `discratcher_import_model`（`properties`）与 `discratcher_update_item`（`patch.properties`）
     - `picture` → `discratcher_import_picture`（`properties`）与 `discratcher_update_item`（`patch.properties`）
     - `animation` → `discratcher_import_sequence`（`properties`）与 `discratcher_update_item`（`patch.properties`）
     - `sceneLighting` → `discratcher_set_params` 与 `discratcher_set_lighting`（`properties`）；`presetButtons[].patch` 也会自动汇入 `discratcher://parameters.lampPresets`
   - 控件映射：`toggle` → `boolean`、`slider` → `number`（含 `minimum`/`maximum`）、`vec2` → 含 2 个数字的 `array`、`segmented`/`select` → 自动推断 `type` + `enum` + 选项说明；`presetButtons` 与 `_` 开头的字段不会作为原始工具参数暴露。

2. **显式 `mcp` 清单结构**：
   ```json
   "mcp": {
     "autoDeriveFromUiPanels": true,
     "toolExtensions": {
       "discratcher_export_iso": {
         "descriptionAppend": "追加至核心工具描述末尾的补充说明。",
         "properties": {
           "customFlag": { "type": "boolean", "description": "插件专属开关。" }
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
         "description": "通过 Discratcher 本地桥接调用插件动作。",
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
         "description": "结构化能力说明。",
         "mimeType": "application/json",
         "source": { "kind": "inline", "data": { "version": "1.0.0" } }
       }
     ]
   }
   ```
   - `parameters` 会合并至 `discratcher://parameters` 的 `extensions.<pluginId>` 下（同时 `uiPanels` 的默认值与枚举也会写入 `slots.<slot>.<field>`）。
   - `toolExtensions.<coreToolName>` 支持 `descriptionAppend`、`properties` 与 `patchProperties`（合并至 `properties.patch.properties`，例如 `discratcher_update_item`）。

3. **`mcp.tools[]` 的安全分发类型（`dispatch`）**：
   所有插件自定义工具均经由 Discratcher 本机回环 HTTP Bridge 转发，绝不从 MCP 进程直接执行任意宿主命令：
   - **`pluginAction`**：`{ "kind": "pluginAction", "actionId": "<actions.custom[].id>", "timeoutSec"?: 120 }` → `POST /plugins/action`，携带 `{ id, actionId, args }`（通过 `DISCRATCHER_ACTION_ARGS_JSON` 传入）。
   - **`pluginLaunch`**：`{ "kind": "pluginLaunch", "target": "<actions.launch[].id>" }` → `POST /plugins/launch`，携带 `{ id, target }`。
   - **`fileImport`**：`{ "kind": "fileImport", "filePathArg"?: "filePath", "defaultOptions"?: {} }` → `POST /plugins/import-file`，携带 `{ filePath, options }`。
   - **`sceneCommand`**：`{ "kind": "sceneCommand", "op": "<op>", "defaults"?: {} }` → `POST /scene/command`，携带 `{ ...defaults, ...args, op }`。
   - **`bridgeHttp`**：`{ "kind": "bridgeHttp", "method": "GET"|"POST", "path": "<path>", "defaults"?: {}, "timeoutSec"?: 120 }` — 仅允许白名单前缀：`/status`、`/scene`、`/presets`、`/drives`、`/advisor`、`/render-preview`、`/export-iso`、`/burn/`、`/import/`、`/plugins/importers`、`/plugins/import-file`；含 `..`、查询注入、外部 URL 或插件变更端点（如 `/plugins/remove`）一律拒绝。

4. **`mcp.resources[].source` 数据源类型**：
   - **`inline`**：`{ "kind": "inline", "data"?: <json> | "text"?: "<string>" }`
   - **`pluginAction`**：`{ "kind": "pluginAction", "actionId": "<actions.custom[].id>", "timeoutSec"?: 60 }`
   - 每条资源 URI **必须**以 `discratcher://plugin/<pluginId>/` 开头。

5. **命名、优先级与兼容性约束**：
   - 工具名必须匹配 `^[a-z][a-z0-9_]{2,63}$`。
   - 内置核心 `discratcher_*` 工具名为保留名称，插件不得覆盖。
   - 自定义工具名或资源 URI 冲突时按 `(-priority, pluginId)` 确定性裁决（取 `max(holoSolver.priority, burnBackend.priority, 50)`）。
   - 仅 `enabled && platformSupported` 的插件会贡献工具、参数扩展与资源。
   - 若连接到尚未透传 `manifest.mcp` 的旧版 Discratcher 主程序，`discratcher-mcp-plugin` 会自动回退读取 `<installDir>/discratcher-plugin.json` 中的 `"mcp"` 字段。

---

## 4. 环境变量与动作标准输出协议

Discratcher 执行插件命令时会自动注入以下环境变量：

- `DISCRATCHER_PLUGIN_DIR` — 当前插件安装目录
- `DISCRATCHER_HOST_PATH` — 已配置或自动探测到的宿主路径（无则为空）
- `DISCRATCHER_BRIDGE_URL` — 当前激活的回环地址（如 `http://127.0.0.1:47821`）
- `DISCRATCHER_BRIDGE_JSON` — `bridge.json` 服务发现文件路径
- `DISCRATCHER_CACHE_DIR` — 为每个插件分配的可写临时/导出目录
- `DISCRATCHER_LAUNCH_TARGET` — 执行 `launch` 时注入（`launch[].id`）
- `DISCRATCHER_ACTION_ID` — 执行 `custom` 时注入（`custom[].id`）
- `DISCRATCHER_ACTION_ARGS_JSON` — 通过 `POST /plugins/action` 的可选 `args`（或 MCP `pluginAction` 分发）传入 `custom` 的 JSON 参数对象
- `DISCRATCHER_INPUT_FILE` 与 `DISCRATCHER_IMPORT_OPTIONS_JSON` — 执行 `fileImporters` 时注入

所有动作命令必须在 **stdout** 打印一个 UTF-8 JSON 对象（Windows PowerShell 5.1 请显式设置 `[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)`）：

- **`status` / `installHostAddon` / `uninstallHostAddon`**：`{ "ok": true, "hostDetected": true, "hostPath": "...", "addonInstalled": true, "launchTargets": ["default"], "detail": "Ready", "detailZh": "已就绪" }`
- **`launch`**：`{ "ok": true }`
- **`custom`**（`actions.custom[]`）：`{ "ok": true, "copyText": "...", "message": "...", "messageZh": "..." }`
- **`import-file`**：`{ "ok": true, "import": { "kind": "model" | "picture" | "sequence", "path": "...", ... } }`

---

## 5. 本地 HTTP 桥接接口（`bridge.json` 与 `127.0.0.1:47821–47830`）

Discratcher 启动后会写入服务发现文件：`%APPDATA%\dev.popcornboom.discratcher\bridge.json`（Windows）、`~/Library/Application Support/dev.popcornboom.discratcher/bridge.json`（macOS）或 `$XDG_DATA_HOME/dev.popcornboom.discratcher/bridge.json`（Linux）：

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

在 `127.0.0.1:<port>` 暴露的 HTTP 端点如下：

- `GET /health` — `{ ok, app, version, pluginApiVersion, pid, desktop, hasWindow, busy, port, hasScene, options, linkedKeys, installedPlugins }`
- `GET /status` — `{ bridge, installedPlugins, hasScene, designDir, activePresetId, options, linkedKeys, itemCounts }`
- `GET /scene` 与 `POST /scene` — 读取实时场景（或传入 `{ designDir }` 打开磁盘上的设计目录）
- `POST /scene/command` — 下发场景指令（`new_design`、`set_params`、`manage_position`、`manage_crop`、`update_item`、`reorder_item`、`remove_item`、`set_lighting`、`save_design`、`open_design`）；未知扩展键会原样保留
- `GET /presets` — 列出 `presets.json` 中的 DVD/CD 标定预设
- `GET /drives` — 枚举光驱与当前盘片状态
- `POST /advisor` — 光学物理诊断与可视角度评估（委托给已启用的 `holoSolver` 插件）
- `POST /render-preview` — 对当前或已保存场景求解并返回诊断指标与可选 PNG 预览图（`pngBase64`，委托给 `holoSolver` 插件）
- `POST /export-iso` — 仅生成全息 ISO 镜像（已安装 `holoSolver` 时优先调用插件，否则使用 `disc-core`）
- `GET /burn/status`、`POST /burn/start`、`POST /burn/cancel` — 异步生成 ISO 并刻录光盘（已安装 `burnBackend` 时优先调用插件，否则回退 `disc_core::drive`）
- `POST /import/model` — 暂存并导入 `.glb`/`.gltf`/`.obj`（支持 `path`、`name`、`colour`、`mode`、`tiltDeg`、`motion`、`positionMm`、`rotationDeg`、`scaleMm`、`sourceKey`、`liveUpdate`、`focusWindow` 及插件扩展字段）
- `POST /import/picture` — 暂存并导入 PNG/JPG/WebP（支持 `path`、`name`、`colour`、`exposure`、`sourceKey`、`liveUpdate`、`focusWindow` 及扩展字段）
- `POST /import/sequence` — 暂存并导入帧序列（支持 `frames[]` 或 `dir`、`name`、`colour`、`tiltDeg`、`exposure`、`sourceKey`、`liveUpdate`、`focusWindow` 及扩展字段）
- `GET /plugins`、`POST /plugins/{refresh,install,update,remove,enable,host-path,install-addon,uninstall-addon,launch,action}`、`GET /plugins/importers`、`POST /plugins/import-file` — 通过本地桥接管理 Schema v1 插件与自定义文件导入器（`POST /plugins/action` 支持可选 `args` JSON 对象，通过 `DISCRATCHER_ACTION_ARGS_JSON` 传给插件）
- `POST /window/focus` / `POST /window/takeover` — 将运行中的 Discratcher 窗口前置或协调桌面实例接管

---

## 6. 安全与校验机制

- **压缩包与下载限制**：
  - `MAX_ARCHIVE_BYTES = 50 MB`、`MAX_ARCHIVE_ENTRIES = 500`、`DOWNLOAD_TIMEOUT = 90 s`。
  - 解压前拒绝包含 `..` 或路径穿越（Zip-Slip）的条目；安装时先解包到临时目录，校验通过后配合备份原子替换，失败可回滚。
- **命令执行边界约束**：
  - `validate_command_safety` 强制校验：若 `argv[0]` 为路径形式，其规范化真实路径必须位于 `DISCRATCHER_PLUGIN_DIR` 之内；参数列表禁止出现 `..` 父目录穿越；子进程当前工作目录固定为 `DISCRATCHER_PLUGIN_DIR`。
- **仅限本机回环的 HTTP Bridge**：
  - 仅绑定 `127.0.0.1`（`47821–47830`），校验请求 `Host` 头以防 DNS Rebinding（非法头返回 `403 Forbidden`），同时限制请求头最大 `64 KB`、请求体最大 `16 MB`、读超时 `5 s`。

---

## 7. 插件开发快速上手

1. **创建清单 `discratcher-plugin.json`**（以及脚本或原生可执行程序）：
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
2. **本地调试**：打开 Discratcher 的 **设置 → 插件（Settings → Plugins）**，从本地目录安装测试（或调用 `POST /plugins/install`）。
3. **发布分发**：推送到 GitHub 仓库并在 Release 中附上包含 `windows-x86_64`、`macos-aarch64`、`macos-x86_64`、`macos-universal`、`linux-x86_64` 或 `linux-aarch64` 后缀的 `.zip` 资产，用户在界面点击安装或检查更新即可自动拉取对应平台包。

---

## 8. 开源参考插件生态

以下五个配套开源插件均以 SPDX 兼容协议（如 `GPL-3.0-or-later` / `LicenseRef-GPLv3-NC-1.0`）在独立仓库维护：

| 插件仓库 | 使用的扩展接口 | 功能说明 |
| --- | --- | --- |
| [`discratcher-holo-solver-plugin`](https://github.com/whoiswei114514/discratcher-holo-solver-plugin) | `holoSolver`、`uiPanels`、`viewportEditors`、`mcp` | 多帧联合求解、Uniform / 自适应 Hogel、径向条纹分区、扇区分区俯视展开编辑器、旋转求解、光学物理顾问与无头渲染预览 |
| [`discratcher-win-burner-plugin`](https://github.com/whoiswei114514/discratcher-win-burner-plugin) | `burnBackend`、`mcp` | Windows 直接 SCSI DVD-R DAO 刻录后端（对齐缓冲区、独占锁卷、`0x5C` 缓冲门控、`2,295,104` 扇区上限） |
| [`discratcher-calibration-enhancer`](https://github.com/whoiswei114514/discratcher-calibration-enhancer) | `calibrationHook`、`uiPanels`、`customActions`、`mcp` | 标定增强：按需开关角度修正、核宽/异常阶剔除、手动扭曲/几何微调、刻录安全默认值与历史预设回溯重拟合 |
| [`discratcher-mcp-plugin`](https://github.com/whoiswei114514/discratcher-mcp-plugin) | `actions.custom`、Local Bridge | Model Context Protocol (MCP) 服务端，零合并动态发现插件声明的工具、参数与资源 |
| [`discratcher-blender-bridge`](https://github.com/whoiswei114514/discratcher-blender-bridge) | `hostApp`、`fileImporters`、`mcp`、Local Bridge | Blender 插件集成、`.blend` 文件直接导入与实时场景同步 |
| [`discratcher-koikatsu-bridge`](https://github.com/whoiswei114514/discratcher-koikatsu-bridge) | `hostApp`、`mcp`、Local Bridge | 恋活 Sunshine（`CharaStudio`）BepInEx 扩展，一键导出转盘与帧序列 |

---

## 8. 沙盒化插件视口编辑器（`viewportEditors`）

声明 `"viewportEditors"` 能力的插件可在插件包内自带独立的 HTML/CSS/JS 舞台编辑器（如 `ui/sector-editor.html`）。Discratcher 主程序会以严格限定在 `<pluginsDir>/<id>/` 内的只读方式读取（上限 2 MiB、仅限 `.html`/`.htm`），并挂载在沙盒 `<iframe sandbox="allow-scripts" :srcdoc>` 中，宿主不含任何特定领域的画布实现：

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

- **宿主 → 插件 `postMessage` 事件**：
  - `discratcher:viewport:assets`：`{ thumbnails: { [path]: dataUrl } }`（增量推送）
  - `discratcher:viewport:state`：`{ spec, locale, theme, panelOpen, radii, lampMm, position, image, frames, selectedFrame }`
- **插件 → 宿主 `postMessage` 事件**（校验 `e.source === iframe.contentWindow`）：
  - `discratcher:viewport:ready`：通知宿主已就绪，触发首屏资源与状态推送
  - `discratcher:viewport:step`：记录一次 Undo 撤销快照
  - `discratcher:viewport:selectFrame`：`{ frameIndex: number | null }`
  - `discratcher:viewport:updateFrames`：`{ updates: [{ index, patch }] }`（仅允许 `x`、`y`、`size`、`stretchX`、`stretchY`、`rotationDeg`、`invert`、`contrast`、`brightness` 并做安全范围夹紧）
  - `discratcher:viewport:patchItem`：`{ patch }`（自动剔除 `id`、`kind`、`path`、`frames`、`frameId` 保留键）
  - `discratcher:viewport:bypass`：临时切回内置 3D 视口

此后修改或新增任何 2D 视口编辑器都**只需更新插件本身**，无需再次重新编译或覆盖 `discratcher.exe`。
