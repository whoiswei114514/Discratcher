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
                <span>{{ t('settings.tours') }}</span>
                <span class="small muted">{{ t(spentTutorials.length ? 'settings.toursHint' : 'settings.toursAll') }}</span>
              </div>
              <div class="setting-control tours">
                <UiButton v-for="id in spentTutorials" :key="id" variant="soft" :icon="mdiClose" :aria-label="t('settings.toursRestore', { name: t(TOUR_NAMES[id]) })" @click="restoreTutorial(id)">{{ t(TOUR_NAMES[id]) }}</UiButton>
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

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.tempDir') }}</span>
                <span v-if="temp" class="small muted ellipsis selectable" :data-tooltip="temp.path" data-tooltip-overflow>{{ temp.path }}</span>
                <span class="small muted">{{ t('settings.tempDirHint') }}</span>
                <span v-if="temp?.missing" class="small danger-text">{{ t('settings.tempDirMissing') }}</span>
              </div>
              <div class="setting-control">
                <UiButton variant="ghost" :disabled="!temp?.custom" @click="changeTempDir(null)">{{ t('settings.restoreDefault') }}</UiButton>
                <UiButton variant="soft" :icon="mdiFolderOutline" @click="chooseTempDir">{{ t('holo.chooseLocation') }}</UiButton>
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
          </div>
        </section>

        <PluginManagerCard />

        <section class="card">
          <header class="card-header">
            <UiIcon :path="mdiCreationOutline" :size="16" class="card-icon" />
            <span>{{ t('settings.ai') }}</span>
          </header>
          <div class="card-body">
            <div class="setting-row wordy">
              <div class="setting-label">
                <span>{{ t('settings.mcp') }}</span>
                <span class="small muted">{{ t('settings.mcpHint') }}</span>
                <span v-if="mcp?.enabled && mcp.trouble" class="small danger-text selectable">{{ t('settings.mcpTrouble', { why: mcp.trouble }) }}</span>
              </div>
              <div class="setting-control">
                <UiCopyButton v-if="mcp?.running" :icon="mdiMessageTextOutline" :text="t('settings.mcpPrompt', { url: mcp.url })" @copied="notifySuccess(t('settings.mcpCopied'))">{{ t('settings.mcpCopyPrompt') }}</UiCopyButton>
                <UiSwitch :model-value="!!mcp?.enabled" :disabled="!mcp" :aria-label="t('settings.mcp')" @update:model-value="setMcp($event)" />
              </div>
            </div>
            <table v-if="mcp?.enabled" class="data abilities">
              <thead><tr><th>{{ t('settings.mcpAbility') }}</th><th>{{ t('settings.mcpAbilityWhat') }}</th><th class="end">{{ t('settings.mcpAbilityOn') }}</th></tr></thead>
              <tbody>
                <tr v-for="a in abilities" :key="a.id">
                  <td class="name">{{ a.label }}</td>
                  <td class="muted">{{ a.what }}</td>
                  <td class="end"><UiSwitch :model-value="a.on" :disabled="a.disabled" :aria-label="a.label" @update:model-value="allow(a.id, $event)" /></td>
                </tr>
              </tbody>
            </table>
            <UiAdvanced v-if="mcp?.enabled">
              <div class="setting-row">
                <div class="setting-label">
                  <span>{{ t('settings.mcpPort') }}</span>
                  <span class="small muted">{{ t('settings.mcpPortHint') }}</span>
                </div>
                <div class="setting-control">
                  <UiButton v-if="mcp.port !== mcp.defaultPort" icon-only variant="ghost" :icon="mdiRestore" :aria-label="t('settings.restoreDefault')" @click="setPort(mcp.defaultPort)" />
                  <input class="text-input mono port" inputmode="numeric" maxlength="5" autocomplete="off" spellcheck="false" :value="mcp.port" :aria-label="t('settings.mcpPort')" @change="typePort($event.target as HTMLInputElement)" @keydown.enter="($event.target as HTMLInputElement).blur()" />
                </div>
              </div>
            </UiAdvanced>

            <div class="setting-row">
              <div class="setting-label">
                <span>{{ t('settings.depth') }}</span>
                <span class="small muted">{{ depthModel ? t('settings.depthInstalled', { n: Math.round(depthModel / 2 ** 20) }) : t('settings.depthHint', { n: DEPTH_MODEL_MB }) }}</span>
              </div>
              <div class="setting-control">
                <UiButton v-if="depthModel" variant="ghost" :icon="mdiTrashCanOutline" @click="dropDepthModel">{{ t('settings.depthRemove') }}</UiButton>
                <template v-else>
                  <UiButton icon-only variant="ghost" :icon="mdiFolderOpenOutline" :aria-label="t('depth.fromFile')" :disabled="p.status === 'running'" @click="depthFromFile" />
                  <UiButton variant="soft" :icon="mdiDownload" :disabled="p.status === 'running'" @click="installDepthModel(null)">{{ t('depth.download') }}</UiButton>
                </template>
              </div>
            </div>
          </div>
        </section>

        <section class="card">
          <header class="card-header">
            <UiIcon :path="mdiInformationOutline" :size="16" class="card-icon" />
            <span>{{ t('settings.about') }}</span>
          </header>
          <div class="card-body">
            <div class="setting-row">
              <div class="setting-label">{{ t('settings.licence') }}</div>
              <div class="setting-control">
                <UiButton v-for="file in ['NOTICE', 'LICENSE']" :key="file" variant="soft" external @click="browse(`${REPOSITORY_URL}/blob/main/${file}`)">{{ file }}</UiButton>
              </div>
            </div>
            <div class="setting-row">
              <div class="setting-label">{{ t('settings.version') }}</div>
              <div class="setting-control">
                <span class="version-value">
                  <span class="mono muted selectable">{{ appVersion || '—' }}</span>
                  <VersionMark :version="appVersion" />
                </span>
                <UiButton
                  v-if="update"
                  variant="soft"
                  :disabled="p.status === 'running'"
                  @click="notesOpen = true"
                >
                  <span class="with-mark">{{ t('update.available', { version: update.version }) }}<VersionMark :version="update.version" /></span>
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
import { restoreTutorial, spentTutorials, type TutorialId } from '../tutorial/tutorials'
import { mdiClose, mdiAlertOctagonOutline, mdiCogOutline, mdiCreationOutline, mdiDownload, mdiFolderOpenOutline, mdiFolderOutline, mdiInformationOutline, mdiMessageTextOutline, mdiPaletteOutline, mdiRefresh, mdiRestore, mdiShieldCheckOutline, mdiTrashCanOutline, mdiUpdate } from '@mdi/js'
import { computed, onMounted, ref } from 'vue'
import { defaultDesignLocation, openInBrowser, pickDepthModel, pickFolder, revealPath, setTempDir, tempDirInfo, type TempDirInfo } from '../api'
import { REPOSITORY_URL } from '../catalog'
import PluginManagerCard from '../components/PluginManagerCard.vue'
import UiAdvanced from '../components/UiAdvanced.vue'
import UiButton from '../components/UiButton.vue'
import UiCopyButton from '../components/UiCopyButton.vue'
import UiColorPicker from '../components/UiColorPicker.vue'
import UiIcon from '../components/UiIcon.vue'
import UiSegmented from '../components/UiSegmented.vue'
import UiSelect from '../components/UiSelect.vue'
import UiSlider from '../components/UiSlider.vue'
import UiSwitch from '../components/UiSwitch.vue'
import VersionMark from '../components/VersionMark.vue'
import { poseTuner } from '../discPose'
import { locales, missingLocale, preference, setLocale, SYSTEM, t } from '../i18n'
import { DEPTH_MODEL_MB, depthModel, installDepthModel, readDepthModel, removeDepthModel } from '../depthModel'
import { mcpAllow, mcpEnable, mcpNow as mcp, mcpPort, mcpState, type McpAllow } from '../mcp'
import { notifyError, notifySuccess } from '../notices'
import { localeDir, reloadUserLocales } from '../userLocales'
import { useProcess } from '../stores/process'
import { useStudio } from '../stores/studio'
import { accent, ACCENTS, themePreference, type ThemePreference } from '../theme'
import { appVersion, canCheckUpdate, checkForUpdate, checking, notesOpen, update } from '../updater'

const TOUR_NAMES: Record<TutorialId, string> = { overview: 'nav.home', models: 'nav.models', calibrate: 'nav.calibrate', design: 'nav.holo' }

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

async function chooseDesignLocation() {
  const picked = await pickFolder(shownLocation.value || undefined)
  if (picked) s.designLocation = picked
}

const temp = ref<TempDirInfo | null>(null)

async function changeTempDir(path: string | null) {
  try {
    temp.value = await setTempDir(path)
  } catch (e) {
    notifyError(String(e))
  }
}

async function chooseTempDir() {
  const picked = await pickFolder()
  if (picked) await changeTempDir(picked)
}

// ---- An AI assistant's way in ----
async function setMcp(on: boolean) {
  try {
    mcp.value = await mcpEnable(on)
  } catch (e) {
    notifyError(String(e))
  }
}
const abilities = computed(() => {
  const may = mcp.value?.allow
  if (!may) return []
  return [
    { id: 'view' as const, label: t('settings.mcpView'), what: t('settings.mcpViewWhat'), on: may.view, disabled: false },
    // Without viewing there is nothing to change: the choice is kept for when it is back.
    { id: 'edit' as const, label: t('settings.mcpEdit'), what: t('settings.mcpEditWhat'), on: may.view && may.edit, disabled: !may.view },
    { id: 'render' as const, label: t('settings.mcpRender'), what: t('settings.mcpRenderWhat'), on: may.render, disabled: false },
    { id: 'files' as const, label: t('settings.mcpFiles'), what: t('settings.mcpFilesWhat'), on: may.view && may.files, disabled: !may.view },
    { id: 'prepare' as const, label: t('settings.mcpPrepare'), what: t('settings.mcpPrepareWhat'), on: may.view && may.prepare, disabled: !may.view },
    { id: 'disc' as const, label: t('settings.mcpDisc'), what: t('settings.mcpDiscWhat'), on: may.view && may.disc, disabled: !may.view },
  ]
})
async function allow(id: keyof McpAllow, on: boolean) {
  if (!mcp.value) return
  const was = mcp.value
  // Shown at once, so a second switch pressed meanwhile builds on this one.
  mcp.value = { ...was, allow: { ...was.allow, [id]: on } }
  try {
    await mcpAllow(mcp.value.allow)
  } catch (e) {
    mcp.value = await mcpState().catch(() => was)
    notifyError(String(e))
  }
}
async function setPort(port: number) {
  try {
    mcp.value = await mcpPort(port)
  } catch (e) {
    notifyError(String(e))
  }
}
async function typePort(input: HTMLInputElement) {
  const port = Number(input.value)
  if (Number.isInteger(port) && port >= 1024 && port <= 65535) await setPort(port)
  else notifyError(t('settings.mcpPortRange'))
  // What is really in use, when it was not taken.
  input.value = String(mcp.value?.port ?? '')
}

const browse = (url: string) => openInBrowser(url).catch((e) => notifyError(String(e)))

async function depthFromFile() {
  const file = await pickDepthModel()
  if (file) installDepthModel(file)
}
async function dropDepthModel() {
  try {
    await removeDepthModel()
  } catch (e) {
    notifyError(String(e))
  }
}

onMounted(async () => {
  void readDepthModel()
  void mcpState().then((m) => (mcp.value = m)).catch(() => {})
  fallbackLocation.value = await defaultDesignLocation()
  temp.value = await tempDirInfo().catch(() => null)
})

</script>

<style scoped>
.tours { flex-wrap: wrap; justify-content: flex-end; }
.danger-text {
  color: var(--oc-fg-danger);
}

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

/* A long hint takes what the controls leave. */
.setting-row.wordy {
  grid-template-columns: minmax(0, 1fr) auto;
}

.abilities {
  margin-block: var(--oc-space-2xs) var(--oc-space-sm);
}
.abilities th {
  background: none;
}
.abilities td {
  height: 36px;
}
/* Its edges in line with the rows above and below. */
.abilities :is(th, td):first-child {
  padding-left: 0;
}
.abilities :is(th, td):last-child {
  padding-right: 0;
}
.abilities .name {
  font-size: var(--oc-text-base);
  white-space: nowrap;
}
.abilities .end {
  width: 1px;
  text-align: right;
  white-space: nowrap;
}
.abilities .end > * {
  vertical-align: middle;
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
.version-value {
  display: inline-flex;
  align-items: center;
  gap: var(--oc-space-2xs);
}
.with-mark {
  display: inline-flex;
  align-items: center;
  gap: var(--oc-space-2xs);
}

.port {
  width: 88px;
  text-align: right;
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

  .setting-row, .setting-row.wordy {
    grid-template-columns: minmax(0, 1fr);
    align-items: stretch;
    gap: var(--oc-space-xs);
  }

  .setting-control {
    justify-content: flex-start;
  }
}
</style>
