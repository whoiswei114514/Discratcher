<template>
  <!-- Card 1: Local Bridge HTTP status & discovery file -->
  <section class="card">
    <header class="card-header">
      <UiIcon :path="mdiCogOutline" :size="16" class="card-icon" />
      <span class="grow">{{ t('settings.bridgeTitle') }}</span>
      <UiButton
        icon-only
        variant="ghost"
        :icon="mdiRefresh"
        :disabled="bridgeBusy"
        :aria-label="t('settings.bridgeRefresh')"
        :data-tooltip="t('settings.bridgeRefresh')"
        @click="refreshBridge"
      />
    </header>
    <div class="card-body">
      <div class="setting-row">
        <div class="setting-label">
          <span>{{ t('settings.bridgeStatus') }}</span>
          <span class="small muted">{{ t('settings.bridgeStatusHint') }}</span>
        </div>
        <div class="setting-control">
          <span class="mono small muted selectable">
            {{
              bridge?.running
                ? t('settings.bridgeRunningAt', { url: bridge.bridgeUrl || `http://127.0.0.1:${bridge.port ?? 47821}` })
                : bridge?.lastError || t('settings.bridgeStopped')
            }}
          </span>
          <span v-if="bridge?.running && bridge.linkedKeys.length" class="badge small">
            {{ t('settings.bridgeLinkedCount', { n: bridge.linkedKeys.length }) }}
          </span>
        </div>
      </div>

      <div v-if="bridge?.bridgeFile" class="setting-row">
        <div class="setting-label">
          <span>{{ t('settings.bridgeFile') }}</span>
          <span class="small muted">{{ t('settings.bridgeFileHint') }}</span>
        </div>
        <div class="setting-control">
          <span class="mono small muted ellipsis selectable" :title="bridge.bridgeFile">{{ bridge.bridgeFile }}</span>
          <UiButton variant="ghost" :icon="mdiFolderOpenOutline" @click="revealPath(bridge.bridgeFile)">
            {{ t('settings.localeFolder') }}
          </UiButton>
        </div>
      </div>
    </div>
  </section>

  <!-- Card 2: Standardized Schema v1 External Plugins -->
  <section class="card">
    <header class="card-header">
      <UiIcon :path="mdiPackageVariantClosed" :size="16" class="card-icon" />
      <span class="grow">{{ t('settings.pluginsTitle') }}</span>
      <UiButton
        icon-only
        variant="ghost"
        :icon="mdiRefresh"
        :disabled="pluginsBusy"
        :aria-label="t('settings.pluginsRefresh')"
        :data-tooltip="t('settings.pluginsRefresh')"
        @click="refreshPlugins(true)"
      />
    </header>
    <div class="card-body plugin-body">
      <p class="small muted">{{ t('settings.pluginsIntro') }}</p>

      <div class="plugin-install-bar">
        <input
          v-model="installUrl"
          class="text-input grow"
          type="text"
          :placeholder="t('settings.pluginsInstallPlaceholder')"
          autocomplete="off"
          @keydown.enter.prevent="installFromUrl"
        />
        <UiButton variant="solid" :icon="mdiDownload" :disabled="pluginsBusy || !installUrl.trim()" @click="installFromUrl">
          {{ t('settings.pluginsInstallBtn') }}
        </UiButton>
        <UiButton variant="soft" :icon="mdiFileImportOutline" :disabled="pluginsBusy" @click="installFromZip">
          {{ t('settings.pluginsInstallZip') }}
        </UiButton>
        <UiButton variant="ghost" :icon="mdiFolderPlusOutline" :disabled="pluginsBusy" @click="installFromFolder">
          {{ t('settings.pluginsInstallFolder') }}
        </UiButton>
      </div>

      <div v-if="pluginError" class="notice danger">
        <UiIcon :path="mdiAlertOutline" />
        <div class="grow">{{ pluginError }}</div>
      </div>

      <div v-if="!plugins.length && !pluginsBusy" class="empty-plugins small muted">
        {{ t('settings.pluginsEmpty') }}
      </div>

      <div v-for="pl in plugins" :key="pl.manifest.id" class="plugin-item">
        <div class="plugin-head">
          <div class="plugin-title-group">
            <span class="plugin-name">{{ localized(pl.manifest.name, pl.manifest.nameZh) }}</span>
            <span class="badge mono small">v{{ pl.manifest.version }}</span>
            <span v-if="pl.manifest.license" class="badge small">{{ pl.manifest.license }}</span>
            <span v-if="!pl.platformSupported" class="badge warn small">{{ t('settings.pluginsUnsupportedOs') }}</span>
          </div>
          <div class="plugin-head-actions">
            <UiSwitch
              :model-value="pl.enabled"
              :disabled="busyPlugin === pl.manifest.id"
              @update:model-value="togglePluginEnabled(pl, $event)"
            >
              {{ t('settings.pluginsEnabled') }}
            </UiSwitch>
            <UiButton
              v-if="pl.hasStatusAction"
              icon-only
              variant="ghost"
              :icon="mdiRefresh"
              :disabled="busyPlugin === pl.manifest.id || probingIds.has(pl.manifest.id)"
              :aria-label="t('settings.pluginsCheckStatus')"
              :data-tooltip="t('settings.pluginsCheckStatus')"
              @click="refreshSinglePlugin(pl)"
            />
            <UiButton
              v-if="pl.source"
              icon-only
              variant="ghost"
              :icon="mdiUpdate"
              :disabled="busyPlugin === pl.manifest.id"
              :aria-label="t('settings.pluginsUpdate')"
              :data-tooltip="t('settings.pluginsUpdate')"
              @click="updatePlugin(pl)"
            />
            <UiButton
              icon-only
              variant="ghost"
              :icon="mdiTrashCanOutline"
              :disabled="busyPlugin === pl.manifest.id"
              :aria-label="t('settings.pluginsRemove')"
              :data-tooltip="t('settings.pluginsRemove')"
              @click="removePlugin(pl)"
            />
          </div>
        </div>

        <p v-if="localized(pl.manifest.description, pl.manifest.descriptionZh)" class="small muted plugin-desc">
          {{ localized(pl.manifest.description, pl.manifest.descriptionZh) }}
        </p>

        <div class="plugin-meta small muted">
          <span class="mono">{{ pl.manifest.id }}</span>
          <span v-if="pl.manifest.fileImporters.length">
            · {{ t('settings.pluginsImporters') }}:
            {{ pl.manifest.fileImporters.flatMap((i) => i.extensions.map((e) => `.${e.replace(/^\./, '')}`)).join(', ') }}
          </span>
          <span v-for="cap in pl.manifest.capabilities" :key="cap" class="badge cap small">{{ capabilityLabel(cap) }}</span>
          <a
            v-if="pl.manifest.repository"
            class="repo-link"
            role="button"
            tabindex="0"
            @click="openInBrowser(pl.manifest.repository!)"
            @keydown.enter="openInBrowser(pl.manifest.repository!)"
          >
            {{ t('settings.pluginsRepo') }}
            <UiIcon :path="mdiOpenInNew" :size="13" />
          </a>
        </div>

        <div v-if="pl.manifest.hostApp" class="plugin-host-row">
          <div class="plugin-host-label small">
            <span>{{ localized(pl.manifest.hostApp.label, pl.manifest.hostApp.labelZh) }}:</span>
            <span class="mono muted ellipsis selectable" :title="pl.detectedHostPath || pl.configuredHostPath || ''">
              {{ pl.detectedHostPath || pl.configuredHostPath || t('settings.pluginsHostNotFound') }}
            </span>
          </div>
          <div class="plugin-host-actions">
            <UiButton variant="ghost" :icon="mdiFolderOpenOutline" :disabled="busyPlugin === pl.manifest.id" @click="chooseHostPath(pl)">
              {{ t('settings.pluginsChooseHost') }}
            </UiButton>
            <UiButton
              v-if="pl.configuredHostPath"
              variant="ghost"
              :icon="mdiClose"
              :disabled="busyPlugin === pl.manifest.id"
              @click="clearHostPath(pl)"
            >
              {{ t('settings.pluginsResetHost') }}
            </UiButton>
          </div>
        </div>

        <div v-if="pl.status" class="plugin-status small">
          <UiIcon
            :path="pl.status.ok && !pl.status.error ? mdiCheckCircleOutline : mdiAlertOutline"
            :size="15"
            :class="pl.status.ok && !pl.status.error ? 'status-ok' : 'status-warn'"
          />
          <span class="grow">
            {{
              pl.status.error ||
              localized(pl.status.detail, pl.status.detailZh) ||
              (pl.status.addonInstalled ? t('settings.pluginsAddonInstalled') : t('settings.pluginsAddonNotInstalled'))
            }}
          </span>
        </div>
        <div v-else-if="probingIds.has(pl.manifest.id)" class="plugin-status small muted">
          <UiIcon :path="mdiRefresh" :size="15" />
          <span class="grow">{{ t('settings.pluginsCheckStatus') }}…</span>
        </div>

        <div v-if="pl.hasInstallHostAddon || pl.hasUninstallHostAddon || pl.launchActions.length || pl.customActions.length" class="plugin-actions">
          <UiButton
            v-if="pl.hasInstallHostAddon"
            variant="soft"
            :icon="mdiDownload"
            :disabled="busyPlugin === pl.manifest.id || !pl.platformSupported"
            @click="installHostAddon(pl)"
          >
            {{ localized(pl.installHostAddonLabel || t('settings.pluginsInstallAddon'), pl.installHostAddonLabelZh) }}
          </UiButton>
          <UiButton
            v-if="pl.hasUninstallHostAddon"
            variant="ghost"
            :icon="mdiTrashCanOutline"
            :disabled="busyPlugin === pl.manifest.id || !pl.platformSupported"
            @click="uninstallHostAddon(pl)"
          >
            {{ localized(pl.uninstallHostAddonLabel || t('settings.pluginsUninstallAddon'), pl.uninstallHostAddonLabelZh) }}
          </UiButton>
          <UiButton
            v-for="act in launchActionsVisible(pl)"
            :key="act.id"
            variant="ghost"
            :icon="mdiExportVariant"
            :disabled="busyPlugin === pl.manifest.id || !pl.platformSupported || !pl.enabled"
            @click="launchPlugin(pl, act.id)"
          >
            {{ localized(act.label, act.labelZh) }}
          </UiButton>
          <UiButton
            v-for="act in pl.customActions"
            :key="`custom:${act.id}`"
            variant="ghost"
            :icon="mdiCogOutline"
            :disabled="busyPlugin === pl.manifest.id || !pl.platformSupported || !pl.enabled"
            @click="runCustomAction(pl, act)"
          >
            {{ localized(act.label, act.labelZh) }}
          </UiButton>
        </div>
      </div>
    </div>
  </section>
</template>

<script setup lang="ts">
import {
  mdiAlertOutline,
  mdiCheckCircleOutline,
  mdiClose,
  mdiCogOutline,
  mdiDownload,
  mdiExportVariant,
  mdiFileImportOutline,
  mdiFolderOpenOutline,
  mdiFolderPlusOutline,
  mdiOpenInNew,
  mdiPackageVariantClosed,
  mdiRefresh,
  mdiTrashCanOutline,
  mdiUpdate,
} from '@mdi/js'
import { computed, onMounted, ref } from 'vue'
import { call, openInBrowser, pickFolder, pickHostApp, pickPluginFolder, pickPluginZip, revealPath } from '../api'
import { locale, t } from '../i18n'
import { notifyError, notifySuccess } from '../notices'
import { useStudio } from '../stores/studio'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'
import UiSwitch from './UiSwitch.vue'

interface BridgeStatus {
  running: boolean
  port?: number | null
  bridgeUrl?: string | null
  bridgeFile?: string | null
  linkedKeys: string[]
  lastError?: string | null
}

interface PluginHostApp {
  label: string
  labelZh?: string
  pathKind: 'file' | 'directory'
  fileFilter?: { name: string; extensions: string[] }
}

interface PluginActionDescriptor {
  id: string
  label: string
  labelZh?: string
}

interface PluginCustomActionDescriptor {
  id: string
  label: string
  labelZh?: string
  refreshAfter: boolean
}

interface PluginCustomActionResult {
  ok?: boolean
  copyText?: string
  message?: string
  messageZh?: string
  error?: string
}

interface PluginRuntimeStatus {
  ok: boolean
  hostDetected: boolean
  hostPath?: string
  addonInstalled: boolean
  detail?: string
  detailZh?: string
  launchTargets?: string[]
  error?: string
}

interface PluginInfo {
  manifest: {
    apiVersion: number
    id: string
    name: string
    nameZh?: string
    version: string
    license?: string
    author?: string
    repository?: string
    description?: string
    descriptionZh?: string
    platforms: string[]
    capabilities: string[]
    hostApp?: PluginHostApp
    fileImporters: { extensions: string[]; label: string; labelZh?: string }[]
  }
  enabled: boolean
  platformSupported: boolean
  installDir: string
  source?: string
  installedAt: string
  detectedHostPath?: string
  configuredHostPath?: string
  hasStatusAction: boolean
  hasInstallHostAddon: boolean
  installHostAddonLabel?: string
  installHostAddonLabelZh?: string
  hasUninstallHostAddon: boolean
  uninstallHostAddonLabel?: string
  uninstallHostAddonLabelZh?: string
  launchActions: PluginActionDescriptor[]
  customActions: PluginCustomActionDescriptor[]
  status?: PluginRuntimeStatus
}

const s = useStudio()
const isZh = computed(() => locale.value.toLowerCase().startsWith('zh'))
const localized = (en?: string, zh?: string) => (isZh.value ? zh || en || '' : en || zh || '')

const CAPABILITY_LABELS: Record<string, [string, string]> = {
  '3dModel': ['3D Models', '3D 模型'],
  picture: ['Pictures', '图片'],
  animation: ['Animation', '序列帧'],
  liveSync: ['Live Sync', '实时联动'],
  fileImport: ['File Importer', '文件导入'],
  holoSolver: ['Holo Solver', '光学求解'],
  burnBackend: ['Burn Backend', '刻录后端'],
  uiPanels: ['UI Panels', 'UI 扩展面板'],
  meshLoader: ['Mesh Loader', '网格加载'],
  advisor: ['Optical Advisor', '光学顾问'],
  renderPreview: ['Render Preview', '无头渲染预览'],
  customActions: ['Actions', '扩展操作'],
  mcp: ['MCP', 'MCP'],
  stdio: ['stdio', 'stdio'],
  streamableHttp: ['HTTP', 'HTTP'],
  pluginManager: ['Plugin Manager', '插件管理'],
}

function capabilityLabel(cap: string): string {
  const pair = CAPABILITY_LABELS[cap]
  return pair ? (isZh.value ? pair[1] : pair[0]) : cap
}

const bridge = ref<BridgeStatus | null>(null)
const bridgeBusy = ref(false)
const plugins = ref<PluginInfo[]>([])
const pluginsBusy = ref(false)
const busyPlugin = ref<string | null>(null)
const probingIds = ref<Set<string>>(new Set())
const installUrl = ref('')
const pluginError = ref('')
let refreshSeq = 0

function setProbing(id: string, active: boolean) {
  const next = new Set(probingIds.value)
  if (active) next.add(id)
  else next.delete(id)
  probingIds.value = next
}

async function refreshBridge() {
  bridgeBusy.value = true
  try {
    bridge.value = await call<BridgeStatus>('bridge_status')
  } catch (e) {
    bridge.value = { running: false, linkedKeys: [], lastError: String(e) }
  } finally {
    bridgeBusy.value = false
  }
}

function upsertPlugin(updated: PluginInfo, syncStore = true) {
  const idx = plugins.value.findIndex((p) => p.manifest.id === updated.manifest.id)
  if (idx >= 0) plugins.value[idx] = updated
  else plugins.value.push(updated)
  if (syncStore) void s.refreshPlugins()
}

async function refreshPlugins(forceRefreshStatus = true) {
  const seq = ++refreshSeq
  pluginsBusy.value = true
  pluginError.value = ''
  try {
    // Phase 1: render immediately from local manifests + backend TTL status cache.
    const initial = await call<PluginInfo[]>('plugins_list', { refreshStatus: false })
    if (seq !== refreshSeq) return
    plugins.value = initial
    void s.refreshPlugins()
    pluginsBusy.value = false

    // Phase 2: probe statuses in parallel without blocking cards.
    const targets = initial.filter(
      (pl) => pl.hasStatusAction && pl.platformSupported && (forceRefreshStatus || !pl.status),
    )
    if (!targets.length) return
    await Promise.allSettled(
      targets.map(async (pl) => {
        const id = pl.manifest.id
        setProbing(id, true)
        try {
          const updated = await call<PluginInfo>('plugin_refresh_status', { id })
          if (seq === refreshSeq && plugins.value.some((p) => p.manifest.id === id)) {
            upsertPlugin(updated, false)
          }
        } catch {
          // Keep plugin card interactive even if one status probe fails.
        } finally {
          setProbing(id, false)
        }
      }),
    )
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    if (seq === refreshSeq) pluginsBusy.value = false
  }
}

async function installFromUrl() {
  const source = installUrl.value.trim()
  if (!source) return
  pluginsBusy.value = true
  pluginError.value = ''
  try {
    const info = await call<PluginInfo>('plugin_install_from_url', { source })
    upsertPlugin(info)
    installUrl.value = ''
    notifySuccess(t('settings.pluginsInstalled', { name: localized(info.manifest.name, info.manifest.nameZh) }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    pluginsBusy.value = false
  }
}

async function installFromZip() {
  const path = await pickPluginZip()
  if (!path) return
  pluginsBusy.value = true
  pluginError.value = ''
  try {
    const info = await call<PluginInfo>('plugin_install_from_path', { path })
    upsertPlugin(info)
    notifySuccess(t('settings.pluginsInstalled', { name: localized(info.manifest.name, info.manifest.nameZh) }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    pluginsBusy.value = false
  }
}

async function installFromFolder() {
  const path = await pickPluginFolder()
  if (!path) return
  pluginsBusy.value = true
  pluginError.value = ''
  try {
    const info = await call<PluginInfo>('plugin_install_from_path', { path })
    upsertPlugin(info)
    notifySuccess(t('settings.pluginsInstalled', { name: localized(info.manifest.name, info.manifest.nameZh) }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    pluginsBusy.value = false
  }
}

async function refreshSinglePlugin(pl: PluginInfo) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    upsertPlugin(await call<PluginInfo>('plugin_refresh_status', { id: pl.manifest.id }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

async function togglePluginEnabled(pl: PluginInfo, enabled: boolean) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    upsertPlugin(await call<PluginInfo>('plugin_set_enabled', { id: pl.manifest.id, enabled }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

async function updatePlugin(pl: PluginInfo) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    const info = await call<PluginInfo>('plugin_update', { id: pl.manifest.id })
    upsertPlugin(info)
    notifySuccess(t('settings.pluginsUpdated', { name: localized(info.manifest.name, info.manifest.nameZh), version: info.manifest.version }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

async function removePlugin(pl: PluginInfo) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    const uninstallHost = !!pl.hasUninstallHostAddon && !!pl.status?.addonInstalled
    await call('plugin_remove', { id: pl.manifest.id, uninstallHost })
    plugins.value = plugins.value.filter((p) => p.manifest.id !== pl.manifest.id)
    void s.refreshPlugins()
    notifySuccess(t('settings.pluginsRemoved', { name: localized(pl.manifest.name, pl.manifest.nameZh) }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

async function chooseHostPath(pl: PluginInfo) {
  const host = pl.manifest.hostApp
  if (!host) return
  const picked = host.pathKind === 'directory'
    ? await pickFolder(pl.detectedHostPath || pl.configuredHostPath)
    : await pickHostApp(host.pathKind, host.fileFilter)
  if (!picked) return
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    upsertPlugin(await call<PluginInfo>('plugin_set_host_path', { id: pl.manifest.id, path: picked }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

async function clearHostPath(pl: PluginInfo) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    upsertPlugin(await call<PluginInfo>('plugin_set_host_path', { id: pl.manifest.id, path: '' }))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

async function installHostAddon(pl: PluginInfo) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    const info = await call<PluginInfo>('plugin_install_host_addon', { id: pl.manifest.id })
    upsertPlugin(info)
    notifySuccess(t('settings.pluginsAddonInstalled'))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

async function uninstallHostAddon(pl: PluginInfo) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    const info = await call<PluginInfo>('plugin_uninstall_host_addon', { id: pl.manifest.id })
    upsertPlugin(info)
    notifySuccess(t('settings.pluginsAddonUninstalled'))
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

function launchActionsVisible(pl: PluginInfo): PluginActionDescriptor[] {
  const targets = pl.status?.launchTargets
  if (!targets || !targets.length) return pl.launchActions
  return pl.launchActions.filter((a) => targets.includes(a.id))
}

async function launchPlugin(pl: PluginInfo, target: string) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    await call('plugin_launch', { id: pl.manifest.id, target })
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

async function runCustomAction(pl: PluginInfo, act: PluginCustomActionDescriptor) {
  busyPlugin.value = pl.manifest.id
  pluginError.value = ''
  try {
    const res = await call<PluginCustomActionResult>('plugin_run_action', {
      id: pl.manifest.id,
      actionId: act.id,
    })
    if (res?.copyText) {
      await navigator.clipboard.writeText(res.copyText)
    }
    const msg = localized(res?.message, res?.messageZh)
    if (msg) {
      notifySuccess(msg)
    } else if (res?.copyText) {
      notifySuccess(t('settings.pluginsActionCopied'))
    } else {
      notifySuccess(t('settings.pluginsActionDone'))
    }
    if (act.refreshAfter) {
      upsertPlugin(await call<PluginInfo>('plugin_refresh_status', { id: pl.manifest.id }))
    }
  } catch (e) {
    pluginError.value = String(e)
  } finally {
    busyPlugin.value = null
  }
}

onMounted(() => {
  void refreshBridge()
  void refreshPlugins(false)
})
</script>

<style scoped>
.card { display: flex; flex-direction: column; min-width: 0; }
.card-header {
  display: flex;
  align-items: center;
  gap: var(--oc-space-xs);
  min-height: var(--oc-size-md);
  padding: 0 var(--oc-space-sm) var(--oc-space-2xs);
  border-bottom: 1px solid var(--oc-border-muted);
  color: var(--oc-fg-default);
  font-size: var(--oc-text-base);
  font-weight: 500;
}
.card-icon { flex: none; color: var(--oc-fg-muted); }
.card-body { display: grid; gap: var(--oc-space-xs); padding: var(--oc-space-sm); }
.setting-row {
  display: grid;
  grid-template-columns: minmax(180px, 1fr) minmax(220px, 1fr);
  align-items: center;
  gap: var(--oc-space-lg);
  min-height: 44px;
}
.setting-label { display: grid; gap: 2px; min-width: 0; color: var(--oc-fg-default); }
.setting-control { display: flex; align-items: center; justify-content: flex-end; gap: var(--oc-space-sm); min-width: 0; }
.plugin-body { gap: var(--oc-space-sm); }
.plugin-install-bar { display: flex; flex-wrap: wrap; align-items: center; gap: var(--oc-space-xs); }
.text-input {
  min-width: 180px;
  height: var(--oc-size-md);
  padding: 0 var(--oc-space-sm);
  border: 0;
  border-radius: var(--oc-radius-control);
  background: var(--oc-bg-input);
  color: var(--oc-fg-default);
}
.empty-plugins { padding: var(--oc-space-sm) 0; }
.plugin-item {
  display: grid;
  gap: var(--oc-space-xs);
  padding: var(--oc-space-sm);
  border: 1px solid var(--oc-border-muted);
  border-radius: var(--oc-radius-control);
  background: var(--oc-bg-raised);
}
.plugin-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: var(--oc-space-sm); }
.plugin-title-group { display: flex; flex-wrap: wrap; align-items: center; gap: var(--oc-space-xs); }
.plugin-name { font-weight: 600; color: var(--oc-fg-strong); }
.plugin-head-actions { display: flex; flex-wrap: wrap; align-items: center; gap: var(--oc-space-2xs); }
.plugin-desc { margin: 0; }
.plugin-meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--oc-space-xs); }
.repo-link { display: inline-flex; align-items: center; gap: 3px; color: var(--oc-accent); cursor: pointer; }
.plugin-host-row { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: var(--oc-space-xs); }
.plugin-host-label { display: flex; align-items: center; gap: var(--oc-space-xs); min-width: 0; flex: 1; }
.plugin-host-actions { display: flex; align-items: center; gap: var(--oc-space-2xs); }
.plugin-status { display: flex; align-items: center; gap: var(--oc-space-xs); }
.status-ok { color: var(--oc-fg-success, var(--oc-accent)); flex: none; }
.status-warn { color: var(--oc-fg-warning); flex: none; }
.plugin-actions { display: flex; flex-wrap: wrap; align-items: center; gap: var(--oc-space-xs); padding-top: var(--oc-space-2xs); }
.badge {
  padding: 2px 6px;
  border-radius: var(--oc-radius-pill);
  background: var(--oc-bg-input);
  color: var(--oc-fg-muted);
}
.badge.warn { color: var(--oc-fg-warning); }

@media (max-width: 680px) {
  .setting-row { grid-template-columns: minmax(0, 1fr); align-items: stretch; gap: var(--oc-space-xs); }
  .setting-control { justify-content: flex-start; }
}
</style>
