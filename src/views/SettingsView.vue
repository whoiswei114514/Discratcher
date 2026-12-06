<template>
  <section class="settings page" :aria-label="t('settings.title')">
    <div class="settings-content">
      <h1>{{ t('settings.title') }}</h1>

      <div class="cards">
        <section class="card">
          <header class="card-header">
            <UiIcon :path="mdiCogOutline" :size="16" class="card-icon" />
            <span>{{ t('settings.general') }}</span>
          </header>
          <div class="card-body">
            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.language') }}</span>
                <span class="small muted">{{ t('settings.languageHint') }}</span>
              </div>
              <div class="setting-control">
                <UiButton icon-only variant="ghost" :icon="mdiRefresh" :aria-label="t('settings.localeRefresh')" @click="reloadUserLocales" />
                <UiButton icon-only variant="ghost" :icon="mdiFolderOpenOutline" :aria-label="t('settings.localeFolder')" :disabled="!localeDir" @click="revealPath(localeDir)" />
                <UiSelect
                  class="control-wide"
                  :model-value="preference"
                  :label="t('settings.language')"
                  :options="localeOptions"
                  @update:model-value="setLocale"
                />
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.designLocation') }}</span>
                <span v-if="shownLocation" class="small muted ellipsis selectable" :data-tooltip="shownLocation" data-tooltip-overflow>{{ shownLocation }}</span>
              </div>
              <div class="setting-control">
                <UiButton variant="soft" :icon="mdiFolderOutline" @click="chooseDesignLocation">{{ t('holo.chooseLocation') }}</UiButton>
              </div>
            </div>
          </div>
        </section>

        <section class="card">
          <header class="card-header">
            <UiIcon :path="mdiPaletteOutline" :size="16" class="card-icon" />
            <span>{{ t('settings.appearance') }}</span>
          </header>
          <div class="card-body">
            <div class="setting-row">
              <div class="setting-label">{{ t('settings.theme') }}</div>
              <div class="setting-control">
                <UiSegmented :model-value="themePreference" class="control-wide" :options="themeOptions" @update:model-value="setTheme" />
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">{{ t('settings.accent') }}</div>
              <div class="setting-control">
                <div class="swatches" role="radiogroup" :aria-label="t('settings.accent')">
                  <button
                    v-for="a in ACCENTS"
                    :key="a.id"
                    type="button"
                    role="radio"
                    class="swatch"
                    :class="{ on: accent === a.hex }"
                    :style="{ '--swatch': a.hex }"
                    :aria-checked="accent === a.hex"
                    :aria-label="t(`settings.accentName.${a.id}`)"
                    :data-tooltip="t(`settings.accentName.${a.id}`)"
                    @click="pickAccent(a.hex)"
                  />
                  <UiColorPicker
                    :model-value="accent"
                    :label="t('settings.accentCustom')"
                    class="swatch custom"
                    :class="{ on: customAccent }"
                    :style="customAccent ? { '--swatch': accent } : undefined"
                    @update:model-value="pickAccent"
                  />
                </div>
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.discTuner') }}</span>
                <span class="small muted">{{ t('settings.discTunerHint') }}</span>
              </div>
              <div class="setting-control">
                <UiSwitch v-model="poseTuner.open" :aria-label="t('settings.discTuner')" />
              </div>
            </div>
          </div>
        </section>

        <section class="card">
          <header class="card-header">
            <UiIcon :path="mdiShieldCheckOutline" :size="16" class="card-icon" />
            <span>{{ t('settings.burnSafety') }}</span>
          </header>
          <div class="card-body">
            <div class="setting-row">
              <div class="setting-label">{{ t('carve.servoSafe') }}</div>
              <div class="setting-control">
                <UiSwitch v-model="c.servoSafeDither" :aria-label="t('carve.servoSafe')" />
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">{{ t('carve.maxDuty') }}</div>
              <div class="setting-control">
                <span class="mono muted" :class="{ disabled: !c.servoSafeDither }">{{ Math.round(c.maxDarkDutyCycle * 100) }}%</span>
                <UiSlider
                  v-model="c.maxDarkDutyCycle"
                  class="control-wide"
                  hide-label
                  :label="t('carve.maxDuty')"
                  :min="0.5"
                  :max="0.85"
                  :step="0.01"
                  :disabled="!c.servoSafeDither"
                  :ends="[t('carve.maxDutyLow'), t('carve.maxDutyHigh')]"
                />
              </div>
            </div>

            <div v-if="c.servoSafeDither && c.maxDarkDutyCycle > MAX_SECTOR_DARK" class="notice danger">
              <UiIcon :path="mdiAlertOctagonOutline" />
              <div>{{ t('carve.dutyWarn') }}</div>
            </div>
            <div v-if="!c.servoSafeDither" class="notice danger">
              <UiIcon :path="mdiAlertOctagonOutline" />
              <div>{{ t('carve.servoWarn') }}</div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.burnEngine') }}</span>
                <span class="small muted">{{ t('settings.burnEngineHint') }}</span>
              </div>
              <div class="setting-control">
                <UiSelect
                  v-model="c.burnEngine"
                  class="control-wide"
                  :label="t('settings.burnEngine')"
                  :options="burnEngineOptions"
                />
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.performOpc') }}</span>
                <span class="small muted">{{ t('settings.performOpcHint') }}</span>
              </div>
              <div class="setting-control">
                <UiSwitch v-model="c.performOpc" :aria-label="t('settings.performOpc')" />
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.dvdrIncremental') }}</span>
                <span class="small muted">{{ t('settings.dvdrIncrementalHint') }}</span>
              </div>
              <div class="setting-control">
                <UiSwitch v-model="c.dvdrIncremental" :aria-label="t('settings.dvdrIncremental')" />
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.autoCleanIso') }}</span>
                <span class="small muted">{{ t('settings.autoCleanIsoHint') }}</span>
              </div>
              <div class="setting-control">
                <UiSwitch v-model="c.autoCleanIso" :aria-label="t('settings.autoCleanIso')" />
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.isoCache') }}</span>
                <span class="small muted mono">{{ isoCacheText }}</span>
              </div>
              <div class="setting-control">
                <UiButton
                  variant="ghost"
                  :icon="mdiFolderOpenOutline"
                  :disabled="!isoCache?.dir"
                  @click="isoCache?.dir && revealPath(isoCache.dir)"
                >
                  {{ t('settings.isoCacheOpen') }}
                </UiButton>
                <UiButton
                  variant="soft"
                  :icon="mdiTrashCanOutline"
                  :disabled="isoCacheBusy || !isoCache || isoCache.files === 0"
                  @click="clearIsoCache"
                >
                  {{ t('settings.isoCacheClear') }}
                </UiButton>
              </div>
            </div>
          </div>
        </section>

        <section class="card">
          <header class="card-header">
            <UiIcon :path="mdiConnection" :size="16" class="card-icon" />
            <span>{{ t('settings.blenderMcp') }}</span>
          </header>
          <div class="card-body">
            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.bridgeStatus') }}</span>
                <span class="small muted mono selectable">
                  {{
                    blenderStatus?.bridgeRunning
                      ? t('settings.bridgeRunning', { url: blenderStatus.bridgeUrl ?? `http://127.0.0.1:${blenderStatus.port ?? 47821}` })
                      : blenderStatus?.lastError || t('settings.bridgeStopped')
                  }}
                </span>
              </div>
              <div class="setting-control">
                <UiButton
                  icon-only
                  variant="ghost"
                  :icon="mdiRefresh"
                  :disabled="blenderBusy"
                  :aria-label="t('settings.bridgeRefresh')"
                  :data-tooltip="t('settings.bridgeRefresh')"
                  @click="refreshBlenderStatus"
                />
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.mcpEndpoint') }}</span>
                <span class="small muted ellipsis selectable" :data-tooltip="mcpHintText" data-tooltip-overflow>{{ mcpHintText }}</span>
              </div>
              <div class="setting-control">
                <UiButton variant="soft" :icon="mcpCopied ? mdiCheck : mdiContentCopy" @click="copyMcpConfig">
                  {{ t(mcpCopied ? 'settings.mcpCopied' : 'settings.mcpCopy') }}
                </UiButton>
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.blenderExe') }}</span>
                <span class="small muted ellipsis selectable" :data-tooltip="blenderStatus?.blenderPath || undefined" data-tooltip-overflow>
                  {{ blenderStatus?.blenderPath || t('settings.blenderNotFound') }}
                </span>
              </div>
              <div class="setting-control">
                <UiButton variant="soft" :icon="mdiPlay" :disabled="blenderBusy || !blenderStatus?.blenderDetected" @click="launchBlender">
                  {{ t('settings.blenderLaunch') }}
                </UiButton>
                <UiButton variant="soft" :icon="mdiFolderOutline" :disabled="blenderBusy" @click="chooseBlenderExe">
                  {{ t('settings.blenderBrowse') }}
                </UiButton>
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.blenderAddon') }}</span>
                <span class="small muted ellipsis selectable" :data-tooltip="blenderStatus?.addonDir || undefined" data-tooltip-overflow>
                  {{
                    blenderStatus?.addonInstalled
                      ? t('settings.blenderAddonReady', { dir: blenderStatus.addonDir ?? '' })
                      : t('settings.blenderAddonHint')
                  }}
                </span>
              </div>
              <div class="setting-control">
                <UiButton
                  variant="solid"
                  :icon="mdiPuzzleOutline"
                  :disabled="blenderBusy || !blenderStatus?.blenderPath"
                  @click="installBlenderAddon"
                >
                  {{ t(blenderInstalling ? 'settings.blenderInstalling' : 'settings.blenderInstallAddon') }}
                </UiButton>
              </div>
            </div>

            <div v-if="blenderFeedback" class="notice" :class="blenderFeedback.tone === 'error' ? 'danger' : 'good'">
              <UiIcon :path="blenderFeedback.tone === 'error' ? mdiAlertOctagonOutline : mdiCheck" />
              <div class="grow selectable">{{ blenderFeedback.message }}</div>
            </div>
          </div>
        </section>

        <section class="card">
          <header class="card-header">
            <UiIcon :path="mdiPuzzleOutline" :size="16" class="card-icon" />
            <span>{{ t('settings.koikatsuBridge') }}</span>
          </header>
          <div class="card-body">
            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.koikatsuDir') }}</span>
                <span class="small muted ellipsis selectable" :data-tooltip="koikatsuStatus?.gameDir || undefined" data-tooltip-overflow>
                  {{ koikatsuStatus?.gameDir || t('settings.koikatsuNotFound') }}
                </span>
              </div>
              <div class="setting-control">
                <UiButton icon-only variant="ghost" :icon="mdiRefresh" :disabled="koikatsuBusy" :aria-label="t('settings.bridgeRefresh')" :data-tooltip="t('settings.bridgeRefresh')" @click="refreshKoikatsuStatus" />
                <UiButton variant="soft" :icon="mdiFolderOutline" :disabled="koikatsuBusy" @click="chooseKoikatsuDir">
                  {{ t('settings.blenderBrowse') }}
                </UiButton>
              </div>
            </div>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.koikatsuPlugin') }}</span>
                <span class="small muted ellipsis selectable" :data-tooltip="koikatsuStatus?.pluginPath || undefined" data-tooltip-overflow>
                  {{
                    !koikatsuStatus?.gameDetected
                      ? t('settings.koikatsuNotFound')
                      : !koikatsuStatus.bepinexInstalled
                        ? t('settings.koikatsuNoBepInEx')
                        : koikatsuStatus.pluginInstalled
                          ? t('settings.koikatsuPluginReady')
                          : t('settings.koikatsuPluginHint')
                  }}
                </span>
              </div>
              <div class="setting-control">
                <UiButton
                  variant="solid"
                  :icon="mdiPuzzleOutline"
                  :disabled="koikatsuBusy || !koikatsuStatus?.gameDetected || !koikatsuStatus?.bepinexInstalled"
                  @click="installKoikatsuPlugin"
                >
                  {{ t(koikatsuInstalling ? 'settings.blenderInstalling' : 'settings.koikatsuInstallPlugin') }}
                </UiButton>
              </div>
            </div>

            <div v-if="koikatsuStatus?.studioExe || koikatsuStatus?.gameExe" class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.koikatsuLaunchLabel') }}</span>
                <span class="small muted">{{ t('settings.koikatsuLaunchHint') }}</span>
              </div>
              <div class="setting-control">
                <UiButton v-if="koikatsuStatus?.studioExe" variant="soft" :icon="mdiPlay" :disabled="koikatsuBusy" @click="launchKoikatsu('studio')">
                  {{ t('settings.koikatsuLaunchStudio') }}
                </UiButton>
                <UiButton v-if="koikatsuStatus?.gameExe" variant="soft" :icon="mdiPlay" :disabled="koikatsuBusy" @click="launchKoikatsu('game')">
                  {{ t('settings.koikatsuLaunchGame') }}
                </UiButton>
              </div>
            </div>

            <div v-if="koikatsuFeedback" class="notice" :class="koikatsuFeedback.tone === 'error' ? 'danger' : 'good'">
              <UiIcon :path="koikatsuFeedback.tone === 'error' ? mdiAlertOctagonOutline : mdiCheck" />
              <div class="grow selectable">{{ koikatsuFeedback.message }}</div>
            </div>
          </div>
        </section>

        <section class="card">
          <header class="card-header">
            <UiIcon :path="mdiUpdate" :size="16" class="card-icon" />
            <span>{{ t('settings.updates') }}</span>
          </header>
          <div class="card-body">
            <div class="setting-row">
              <div class="setting-label">{{ t('settings.version') }}</div>
              <div class="setting-control">
                <span class="mono muted selectable">{{ appVersion || '—' }}</span>
                <UiButton
                  v-if="update"
                  variant="soft"
                  :disabled="p.status === 'running'"
                  @click="notesOpen = true"
                >
                  {{ t('update.available', { version: update.version }) }}
                </UiButton>
                <UiButton
                  v-else
                  variant="soft"
                  :icon="mdiUpdate"
                  :disabled="checking || !canCheckUpdate"
                  @click="checkForUpdate(true)"
                >
                  {{ t(checking ? 'update.checking' : 'update.check') }}
                </UiButton>
              </div>
            </div>
          </div>
        </section>
      </div>
    </div>
  </section>
</template>

<script setup lang="ts">
import {
  mdiAlertOctagonOutline,
  mdiCheck,
  mdiCogOutline,
  mdiConnection,
  mdiContentCopy,
  mdiFolderOpenOutline,
  mdiFolderOutline,
  mdiPaletteOutline,
  mdiPlay,
  mdiPuzzleOutline,
  mdiRefresh,
  mdiShieldCheckOutline,
  mdiTrashCanOutline,
  mdiUpdate,
} from '@mdi/js'
import { computed, onMounted, ref } from 'vue'
import { call, defaultDesignLocation, pickBlenderExe, pickFolder, revealPath } from '../api'
import { notifyError, notifySuccess } from '../notices'
import UiButton from '../components/UiButton.vue'
import UiColorPicker from '../components/UiColorPicker.vue'
import UiIcon from '../components/UiIcon.vue'
import UiSegmented from '../components/UiSegmented.vue'
import UiSelect from '../components/UiSelect.vue'
import UiSlider from '../components/UiSlider.vue'
import UiSwitch from '../components/UiSwitch.vue'
import { poseTuner } from '../discPose'
import { locales, missingLocale, preference, setLocale, SYSTEM, t } from '../i18n'
import { localeDir, reloadUserLocales } from '../userLocales'
import { useProcess } from '../stores/process'
import { useStudio, type WindowsBurnEngine } from '../stores/studio'
import { accent, ACCENTS, themePreference, type ThemePreference } from '../theme'
import { appVersion, canCheckUpdate, checkForUpdate, checking, notesOpen, update } from '../updater'

/** The servo safety line the build measures against; going past it is allowed but warned. */
const MAX_SECTOR_DARK = 0.7

const s = useStudio()
const p = useProcess()
const c = s.config

const localeOptions = computed(() => [
  { value: SYSTEM, label: t('settings.languageSystem') },
  ...locales.value.map((l) => ({ value: l.code, label: l.name })),
  // A chosen file that is gone stays chosen, and says so.
  ...(missingLocale.value ? [{ value: missingLocale.value, label: t('settings.localeGone', { file: missingLocale.value }) }] : []),
])
const themeOptions = computed<{ value: ThemePreference; label: string }[]>(() => [
  { value: 'system', label: t('settings.themeSystem') },
  { value: 'light', label: t('settings.themeLight') },
  { value: 'dark', label: t('settings.themeDark') },
])
const burnEngineOptions = computed<{ value: WindowsBurnEngine; label: string }[]>(() => [
  { value: 'growisofs', label: t('settings.burnEngineGrowisofs') },
  { value: 'native', label: t('settings.burnEngineNative') },
  { value: 'imapi', label: t('settings.burnEngineImapi') },
])
function setTheme(v: string) {
  themePreference.value = v as ThemePreference
}
function pickAccent(hex: string) {
  accent.value = hex.toUpperCase()
}
/** A colour picked by hand rather than one of those offered. */
const customAccent = computed(() => !ACCENTS.some((a) => a.hex === accent.value))

const fallbackLocation = ref('')
const shownLocation = computed(() => s.designLocation || fallbackLocation.value)

interface IsoCacheInfo {
  dir: string
  files: number
  totalBytes: number
}

const isoCache = ref<IsoCacheInfo | null>(null)
const isoCacheBusy = ref(false)

function formatBytes(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(2)} GB`
  if (bytes >= 1024 ** 2) return `${(bytes / 1024 ** 2).toFixed(1)} MB`
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`
  return `${bytes} B`
}

const isoCacheText = computed(() => {
  if (!isoCache.value || isoCache.value.files === 0) return t('settings.isoCacheEmpty')
  return t('settings.isoCacheCount', { n: isoCache.value.files, size: formatBytes(isoCache.value.totalBytes) })
})

async function refreshIsoCache() {
  try {
    isoCache.value = await call<IsoCacheInfo>('iso_cache_info')
  } catch {
    isoCache.value = null
  }
}

async function clearIsoCache() {
  isoCacheBusy.value = true
  try {
    const res = await call<{ files: number; bytes: number }>('clear_cached_isos')
    await refreshIsoCache()
    notifySuccess(t('settings.isoCacheCleared', { n: res.files, size: formatBytes(res.bytes) }))
  } catch (e) {
    notifyError(String(e))
  } finally {
    isoCacheBusy.value = false
  }
}

async function chooseDesignLocation() {
  const picked = await pickFolder(shownLocation.value || undefined)
  if (picked) s.designLocation = picked
}

interface BlenderStatus {
  bridgeRunning: boolean
  port: number | null
  bridgeUrl: string | null
  mcpUrl: string | null
  lastError: string | null
  blenderPath: string | null
  blenderDetected: boolean
  addonInstalled: boolean
  addonDir: string | null
}

const blenderStatus = ref<BlenderStatus | null>(null)
const blenderBusy = ref(false)
const blenderInstalling = ref(false)
const blenderFeedback = ref<{ tone: 'success' | 'error'; message: string } | null>(null)
const mcpCopied = ref(false)

const mcpEndpointUrl = computed(
  () => blenderStatus.value?.mcpUrl ?? `http://127.0.0.1:${blenderStatus.value?.port ?? 47821}/mcp`,
)
const mcpHintText = computed(() => t('settings.mcpHint', { url: mcpEndpointUrl.value }))

async function refreshBlenderStatus() {
  blenderBusy.value = true
  try {
    blenderStatus.value = await call<BlenderStatus>('blender_status')
  } catch (e) {
    blenderFeedback.value = { tone: 'error', message: String(e) }
  } finally {
    blenderBusy.value = false
  }
}

async function copyMcpConfig() {
  const json = JSON.stringify(
    {
      mcpServers: {
        discratcher: {
          type: 'http',
          url: mcpEndpointUrl.value,
        },
      },
    },
    null,
    2,
  )
  try {
    await navigator.clipboard.writeText(json)
    mcpCopied.value = true
    window.setTimeout(() => (mcpCopied.value = false), 2000)
    notifySuccess(t('settings.mcpCopied'))
  } catch (e) {
    notifyError(String(e))
  }
}

async function chooseBlenderExe() {
  const picked = await pickBlenderExe()
  if (!picked) return
  blenderBusy.value = true
  blenderFeedback.value = null
  try {
    blenderStatus.value = await call<BlenderStatus>('blender_set_path', { path: picked })
  } catch (e) {
    blenderFeedback.value = { tone: 'error', message: String(e) }
  } finally {
    blenderBusy.value = false
  }
}

async function installBlenderAddon() {
  blenderBusy.value = true
  blenderInstalling.value = true
  blenderFeedback.value = null
  try {
    const next = await call<BlenderStatus>('blender_install_addon')
    blenderStatus.value = next
    const msg = t('settings.blenderAddonReady', { dir: next.addonDir ?? '' })
    blenderFeedback.value = { tone: 'success', message: msg }
    notifySuccess(msg)
  } catch (e) {
    const msg = String(e)
    blenderFeedback.value = { tone: 'error', message: msg }
    notifyError(msg)
  } finally {
    blenderBusy.value = false
    blenderInstalling.value = false
  }
}

async function launchBlender() {
  blenderFeedback.value = null
  try {
    await call('blender_launch')
  } catch (e) {
    const msg = String(e)
    blenderFeedback.value = { tone: 'error', message: msg }
    notifyError(msg)
  }
}

interface KoikatsuStatus {
  gameDir: string | null
  gameDetected: boolean
  studioExe: string | null
  gameExe: string | null
  bepinexInstalled: boolean
  pluginInstalled: boolean
  pluginPath: string | null
  cscAvailable: boolean
}

const koikatsuStatus = ref<KoikatsuStatus | null>(null)
const koikatsuBusy = ref(false)
const koikatsuInstalling = ref(false)
const koikatsuFeedback = ref<{ tone: 'success' | 'error'; message: string } | null>(null)

async function refreshKoikatsuStatus() {
  koikatsuBusy.value = true
  try {
    koikatsuStatus.value = await call<KoikatsuStatus>('koikatsu_status')
  } catch (e) {
    koikatsuFeedback.value = { tone: 'error', message: String(e) }
  } finally {
    koikatsuBusy.value = false
  }
}

async function chooseKoikatsuDir() {
  const picked = await pickFolder(koikatsuStatus.value?.gameDir || undefined)
  if (!picked) return
  koikatsuBusy.value = true
  koikatsuFeedback.value = null
  try {
    koikatsuStatus.value = await call<KoikatsuStatus>('koikatsu_set_dir', { path: picked })
  } catch (e) {
    koikatsuFeedback.value = { tone: 'error', message: String(e) }
  } finally {
    koikatsuBusy.value = false
  }
}

async function installKoikatsuPlugin() {
  koikatsuBusy.value = true
  koikatsuInstalling.value = true
  koikatsuFeedback.value = null
  try {
    const next = await call<KoikatsuStatus>('koikatsu_install_plugin')
    koikatsuStatus.value = next
    const msg = t('settings.koikatsuPluginReady')
    koikatsuFeedback.value = { tone: 'success', message: msg }
    notifySuccess(msg)
  } catch (e) {
    const msg = String(e)
    koikatsuFeedback.value = { tone: 'error', message: msg }
    notifyError(msg)
  } finally {
    koikatsuBusy.value = false
    koikatsuInstalling.value = false
  }
}

async function launchKoikatsu(target: 'studio' | 'game') {
  koikatsuFeedback.value = null
  try {
    await call('koikatsu_launch', { target })
  } catch (e) {
    const msg = String(e)
    koikatsuFeedback.value = { tone: 'error', message: msg }
    notifyError(msg)
  }
}

onMounted(async () => {
  fallbackLocation.value = await defaultDesignLocation()
  void refreshIsoCache()
  void refreshBlenderStatus()
  void refreshKoikatsuStatus()
})

</script>

<style scoped>
.settings {
  flex: 1;
  min-width: 0;
  min-height: 0;
  overflow-y: auto;
  display: block;
}

.settings-content {
  width: 100%;
  max-width: 720px;
  margin-inline: auto;
  padding: 48px var(--oc-space-lg) 64px;
  display: flex;
  flex-direction: column;
  gap: var(--oc-space-lg);
}

.settings-content h1 {
  font-family: 'SF Pro Display', var(--oc-font-sans);
  font-size: 34px;
  font-weight: 600;
  letter-spacing: -0.02em;
  color: var(--oc-fg-strong);
}

.cards {
  display: grid;
  gap: var(--oc-space-lg);
}

.card {
  display: flex;
  flex-direction: column;
  min-width: 0;
}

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

.card-icon {
  flex: none;
  color: var(--oc-fg-muted);
}

.card-body {
  display: grid;
  gap: var(--oc-space-2xs);
  padding: var(--oc-space-sm);
}

.setting-row {
  display: grid;
  grid-template-columns: minmax(180px, 1fr) minmax(220px, 1fr);
  align-items: center;
  gap: var(--oc-space-lg);
  min-height: 44px;
}

.setting-label {
  display: grid;
  gap: 2px;
  min-width: 0;
  color: var(--oc-fg-default);
}

.setting-control {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: var(--oc-space-sm);
  min-width: 0;
}

.control-wide {
  width: 100%;
  max-width: 240px;
}

.disabled {
  opacity: var(--oc-opacity-disabled);
}

.swatches {
  display: flex;
  align-items: center;
  gap: var(--oc-space-sm);
}

.swatch {
  position: relative;
  width: 20px;
  height: 20px;
  flex: none;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: var(--swatch);
  cursor: pointer;
  transition: box-shadow var(--oc-duration-quick) var(--oc-ease);
}

.swatch:hover {
  box-shadow: 0 0 0 2px var(--oc-bg-base), 0 0 0 3px var(--oc-border-strong);
}

.swatch.on {
  box-shadow: 0 0 0 2px var(--oc-bg-base), 0 0 0 4px var(--swatch);
}

.swatch:focus-visible {
  outline: none;
  box-shadow: 0 0 0 2px var(--oc-bg-base), 0 0 0 4px var(--oc-fg-muted);
}

/* Any other colour: a hue wheel until one is picked, then that colour. */
.swatch.custom:not(.on) {
  background: var(--oc-hue-wheel);
}


@media (max-width: 680px) {
  .settings-content {
    padding: var(--oc-space-lg) var(--oc-space-md);
  }

  .setting-row {
    grid-template-columns: minmax(0, 1fr);
    align-items: stretch;
    gap: var(--oc-space-xs);
  }

  .setting-control {
    justify-content: flex-start;
  }
}
</style>
