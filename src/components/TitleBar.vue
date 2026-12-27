<template>
  <header class="titlebar" :class="{ mac }" data-tauri-drag-region="deep">
    <div class="left">
      <UiButton icon-only variant="ghost" :icon="mdiArrowLeft" :aria-label="t('titlebar.back')" :disabled="!s.canBack" @click="s.back()" />
      <UiMenubar :menus="menus" />
    </div>

    <div class="middle">
      <div class="brand" :class="{ busy: tasks.length }" :tabindex="tasks.length ? 0 : undefined" @pointerenter="openTasks" @pointerleave="closeTasks" @focusin="openTasks" @focusout="closeTasks" @click="tasks.length && (s.view = 'process')">
        <BrandMark class="mark" colourful />
        <span>Discratcher</span>
        <VersionMark :version="appVersion" />
        <section v-if="taskPanel && tasks.length" class="panel tasks" aria-live="polite" data-tauri-drag-region="false">
          <div v-for="t in tasks" :key="t.key" class="task">
            <div class="row small"><span class="grow ellipsis">{{ t.title }}</span><span class="mono muted">{{ Math.round(t.progress * 100) }}%</span></div>
            <div v-if="t.detail" class="small muted ellipsis">{{ t.detail }}</div>
            <div class="track"><i :style="{ width: `${t.progress * 100}%` }" /></div>
          </div>
        </section>
      </div>
    </div>

    <div class="right">
      <div class="notice-host" @pointerenter="noticePanel = notices.length > 0" @pointerleave="noticePanel = false">
        <div v-if="latest" :key="latest.id" class="flash" :class="[latest.tone, { faded }]" role="status" aria-live="polite">
          <UiIcon :path="latest.icon" /><span class="ellipsis">{{ latest.message }}</span>
        </div>
        <section v-if="noticePanel" class="panel history selectable" :aria-label="t('titlebar.history')" data-tauri-drag-region="false">
          <div v-for="n in [...notices].reverse()" :key="n.id" class="line small" :class="n.tone">
            <UiIcon :path="n.icon" /><span class="grow">{{ n.message }}</span>
            <button v-if="n.report" type="button" class="report" :aria-label="t('diag.report')" :data-tooltip="t('diag.reportTip')" @click.stop="openIssue()">
              <UiIcon :path="mdiMessageAlertOutline" :size="14" /><UiIcon :path="mdiOpenInNew" :size="12" />
            </button>
          </div>
        </section>
      </div>

      <UiButton v-if="update" class="update" variant="ghost" :icon="mdiArrowUpCircleOutline" :disabled="p.status === 'running'" data-tauri-drag-region="false" @click="notesOpen = true"><span class="with-mark">{{ t('update.available', { version: update.version }) }}<VersionMark :version="update.version" /></span></UiButton>

      <div class="preset" data-tutorial="titlebar.disc" data-tauri-drag-region="false">
        <UiSelect class="picker" filterable :label="t('presets.label')" :placeholder="t('presets.none')" :model-value="s.preset?.id ?? ''" :options="presetOptions" :disabled="!!s.job" @update:model-value="s.presetId = $event" @preview="preview" />
        <UiButton v-if="s.preset" icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('presets.delete', { name: labelOf(s.preset) })" :disabled="!!s.job" @click="confirmDelete = true" />
      </div>

      <div v-if="!mac" class="controls" data-tauri-drag-region="false">
        <button class="wc" type="button" :aria-label="t('titlebar.minimize')" :data-tooltip="t('titlebar.minimize')" @click="windowControl('minimize')">
          <UiIcon :path="mdiWindowMinimize" :size="14" />
        </button>
        <button class="wc" type="button" :aria-label="maxed ? t('titlebar.restore') : t('titlebar.maximize')" :data-tooltip="maxed ? t('titlebar.restore') : t('titlebar.maximize')" @click="toggleMaximized">
          <UiIcon :path="maxed ? mdiWindowRestore : mdiWindowMaximize" :size="14" />
        </button>
        <button class="wc close" type="button" :aria-label="t('titlebar.close')" :data-tooltip="t('titlebar.close')" @click="windowControl('close')">
          <UiIcon :path="mdiClose" :size="14" />
        </button>
      </div>
    </div>

    <UiDialog v-if="confirmDelete && s.preset" :title="t('presets.deleteTitle')" data-tauri-drag-region="false" @close="confirmDelete = false">
      <p>{{ t('presets.deleteBody', { name: labelOf(s.preset) }) }}</p>
      <template #actions>
        <UiButton variant="ghost" @click="confirmDelete = false">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="danger" @click="removePreset">{{ t('common.delete') }}</UiButton>
      </template>
    </UiDialog>

    <UiDialog v-if="notesOpen && update" :title="t('update.available', { version: update.version })" data-tauri-drag-region="false" @close="notesOpen = false">
      <template #title><span class="with-mark">{{ t('update.available', { version: update.version }) }}<VersionMark :version="update.version" /></span></template>
      <div class="notes selectable">
        <template v-if="notes.length">
          <p v-for="(n, i) in notes" :key="i" :class="{ bullet: n.bullet }">{{ n.text }}</p>
        </template>
        <p v-else class="muted">{{ t('update.noNotes') }}</p>
      </div>
      <template #actions>
        <UiButton variant="ghost" @click="notesOpen = false">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="solid" @click="confirmUpdate">{{ t('update.download') }}</UiButton>
      </template>
    </UiDialog>

    <div v-if="overallProgress != null" class="titlebar-progress" role="progressbar" :aria-label="t('titlebar.progress')" aria-valuemin="0" aria-valuemax="100" :aria-valuenow="Math.round(overallProgress * 100)"><i :style="{ width: `${overallProgress * 100}%` }" /></div>
    <ContributeDialog v-if="devShare" :preset="devShare" data-tauri-drag-region="false" @close="devShare = null" />
  </header>
</template>

<script setup lang="ts">
import { mdiArrowLeft, mdiArrowUpCircleOutline, mdiClose, mdiCloseBoxOutline, mdiContentSaveOutline, mdiDotsGrid, mdiEject, mdiExportVariant, mdiFire, mdiFlowerOutline, mdiFolderOpenOutline, mdiGithub, mdiHomeOutline, mdiMagnify, mdiMessageAlertOutline, mdiNumeric2BoxMultipleOutline, mdiOpenInNew, mdiPlus, mdiRedo, mdiRulerSquareCompass, mdiSchoolOutline, mdiShareVariantOutline, mdiTrashCanOutline, mdiTuneVariant, mdiUndo, mdiWindowMaximize, mdiWindowMinimize, mdiWindowRestore } from '@mdi/js'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { call, isWindowMaximized, openInBrowser, windowControl } from '../api'
import { labelOf, REPOSITORY_URL, sizeCm } from '../catalog'
import { DOT_LOOKS, playDots, showDots, startMockHoloBurn, startMockJob, startMockMidCheck } from '../devJobs'
import { openDiagnosticsReport } from '../diag'
import { poseTuner } from '../discPose'
import { locale, t } from '../i18n'
import { notices, notifyError, notifySuccess } from '../notices'
import { useProcess } from '../stores/process'
import { useStudio, type HoloCommands } from '../stores/studio'
import { replayTutorial } from '../tutorial/host'
import { overallProgress, tasks } from '../tasks'
import { appVersion, installUpdate, notesOpen, releaseNotes, update } from '../updater'
import type { DiscGeometryPreset } from '../types'
import BrandMark from './BrandMark.vue'
import ContributeDialog from './ContributeDialog.vue'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'
import UiIcon from './UiIcon.vue'
import UiMenubar, { type Menu } from './UiMenubar.vue'
import UiSelect from './UiSelect.vue'
import VersionMark from './VersionMark.vue'

const FADE_MS = 2200
const ERROR_FADE_MS = 6000
const PANEL_CLOSE_DELAY_MS = 120

/** macOS draws its own traffic lights over the window; elsewhere the page draws the buttons. */
const mac = navigator.userAgent.includes('Mac')

const s = useStudio()
const p = useProcess()
const notes = computed(() => (update.value ? releaseNotes(update.value, locale.value) : []))
const confirmDelete = ref(false)
const taskPanel = ref(false)
const noticePanel = ref(false)
const devShare = ref<DiscGeometryPreset | null>(null)
const faded = ref(false)
let fadeTimer = 0
let closeTimer = 0

/** The disc the next burn will use, chosen from every calibration on this machine. */
const presetOptions = computed(() => {
  const wantSize = s.view === 'holo' && s.holo?.editing() ? s.holo.discSize() : null
  return s.presets.map((p) => {
    const base = !p.stamperCode && !p.mediaId && p.media === 'cd' ? `CD ${(p.createdAt || '').slice(0, 10) || '—'}` : labelOf(p)
    const pSize = sizeCm(p)
    const mismatch = wantSize != null && pSize !== wantSize
    const label = mismatch ? `${base} (${t('presets.sizeMismatchTag', { size: pSize })})` : base
    return { value: p.id, label, keywords: `${p.stamperCode} ${p.mediaId} ${p.brand ?? ''} ${pSize}cm` }
  })
})
const preview = (id: string | null) => (s.discPreview = s.presets.find((p) => p.id === id) ?? null)

async function removePreset() {
  const id = s.preset?.id
  confirmDelete.value = false
  if (!id) return
  try {
    await call('delete_preset', { id })
    if (s.presetId === id) s.presetId = ''
    await s.refreshPresets()
    notifySuccess(t('presets.deleted'))
  } catch (e) {
    notifyError(String(e))
  }
}

/** Opens the tray even when a timed read left the disc unmounted and the button does nothing. */
async function eject() {
  try {
    await s.eject()
  } catch (e) {
    notifyError(String(e))
  }
}

/** The window is frameless, so its buttons are ours and the icon has to follow it. */
const maxed = ref(false)
async function syncMaximized() {
  maxed.value = await isWindowMaximized()
}
async function toggleMaximized() {
  await windowControl('toggleMaximize')
  await syncMaximized()
}

const latest = computed(() => notices.value[notices.value.length - 1] ?? null)
watch(latest, (n) => {
  clearTimeout(fadeTimer)
  faded.value = false
  if (n) fadeTimer = window.setTimeout(() => (faded.value = true), n.tone === 'danger' ? ERROR_FADE_MS : FADE_MS)
})

function confirmUpdate() {
  notesOpen.value = false
  installUpdate()
}

function openTasks() {
  clearTimeout(closeTimer)
  taskPanel.value = tasks.value.length > 0
}
function closeTasks() {
  clearTimeout(closeTimer)
  closeTimer = window.setTimeout(() => (taskPanel.value = false), PANEL_CLOSE_DELAY_MS)
}

const modKey = mac ? '⌘' : 'Ctrl+'

/** A calibration that can be contributed in Dev without touching the burn flow. */
function devContributePreset(): DiscGeometryPreset {
  const local = s.preset ?? s.presets.find((p) => p.burnedAt) ?? s.presets[0]
  if (local) return { ...local, id: 'issue-dev', color: local.color ?? '#87a8a0' }
  return {
    id: 'issue-dev', driveModel: 'Dev drive', mediaId: 'CMC MAG. AM3', stamperCode: 'MOCK-0001', brand: 'Debug', color: '#87a8a0',
    media: 'dvd', totalSectors: 2295104, channelBitLengthNm: 133.3, innerRadiusMm: 24.17, outerRadiusMm: 57.88,
    pitchLinear: 0, pitchQuadratic: 0, pitchCubic: 0, basePitchUm: 0.74, rmsResidualDeg: 0.4,
    measuredSpanMm: [25, 57], createdAt: new Date().toISOString(),
  }
}

let openingReport = false
/** Opens the bug form with the scrubbed session diagnostics; the user still submits it. */
async function openIssue() {
  if (openingReport) return
  openingReport = true
  try {
    await openDiagnosticsReport(appVersion.value, s.drive)
  } catch (e) {
    notifyError(String(e))
  } finally {
    openingReport = false
  }
}

/** File actions act on the design: from another page they open the designer first. */
async function onHolo(run: (h: HoloCommands) => void) {
  s.view = 'holo'
  // The designer loads on first visit, so its commands may arrive a moment later.
  const h = s.holo ?? (await new Promise<HoloCommands>((resolve) => {
    const stop = watch(() => s.holo, (v) => { if (v) { stop(); resolve(v) } })
  }))
  run(h)
}

const fileMenu = computed<Menu>(() => {
  const h = s.holo
  const editing = !!h?.editing()
  return {
    key: 'file',
    label: t('menu.file'),
    actions: [
      { key: 'home', title: t('menu.home'), icon: mdiHomeOutline, run: () => (s.view = 'home') },
      { key: 'd1', divider: true },
      { key: 'new', title: t('menu.newDesign'), icon: mdiPlus, run: () => onHolo((c) => c.newDesign()) },
      { key: 'open', title: t('menu.openDesign'), icon: mdiFolderOpenOutline, shortcut: `${modKey}O`, run: () => onHolo((c) => c.openDesign()) },
      { key: 'save', title: t('menu.saveDesign'), icon: mdiContentSaveOutline, shortcut: `${modKey}S`, disabled: !editing, run: () => onHolo((c) => c.save()) },
      { key: 'saveAs', title: t('menu.saveDesignAs'), shortcut: `${mac ? '⇧⌘' : 'Ctrl+Shift+'}S`, disabled: !editing, run: () => onHolo((c) => c.saveAs()) },
      { key: 'd2', divider: true },
      { key: 'export', title: t('menu.export'), icon: mdiExportVariant, disabled: !editing || !h?.canBurn(), run: () => onHolo((c) => c.exportIso()) },
      { key: 'd3', divider: true },
      { key: 'close', title: t('holo.closeDesign'), icon: mdiCloseBoxOutline, disabled: !editing, run: () => onHolo((c) => c.close()) },
    ],
  }
})

/** Undo and the selection commands, for the design on the designer page. */
const editMenu = computed<Menu>(() => {
  const h = s.view === 'holo' ? s.holo : null
  return {
    key: 'edit',
    label: t('menu.edit'),
    actions: [
      { key: 'undo', title: t('holo.undo'), icon: mdiUndo, shortcut: `${modKey}Z`, disabled: !h?.canUndo(), run: () => h?.undo() },
      { key: 'redo', title: t('holo.redo'), icon: mdiRedo, shortcut: `${mac ? '⇧⌘' : 'Ctrl+Shift+'}Z`, disabled: !h?.canRedo(), run: () => h?.redo() },
      { key: 'd1', divider: true },
      { key: 'duplicate', title: t('holo.duplicate'), icon: mdiNumeric2BoxMultipleOutline, shortcut: `${modKey}D`, disabled: !h?.hasSelection(), run: () => h?.duplicate() },
      { key: 'delete', title: t('holo.delete'), icon: mdiTrashCanOutline, shortcut: mac ? '⌫' : 'Delete', disabled: !h?.hasSelection(), run: () => h?.remove() },
    ],
  }
})
const burnAction = computed(() => {
  const h = s.view === 'holo' ? s.holo : null
  return { key: 'burn', title: t('menu.burnDesign'), icon: mdiFire, disabled: !h?.editing() || !h.canBurn() || !!s.job, run: () => h?.burn() }
})

const menus = computed<Menu[]>(() => [
  fileMenu.value,
  editMenu.value,
  {
    key: 'disc',
    label: t('menu.disc'),
    actions: [
      { key: 'models', title: t('menu.models'), icon: mdiMagnify, run: () => (s.view = 'models') },
      { key: 'calibrate', title: t('menu.calibrate'), icon: mdiRulerSquareCompass, run: () => (s.view = 'calibrate') },
      { key: 'd1', divider: true },
      burnAction.value,
      { key: 'eject', title: t('menu.eject'), icon: mdiEject, disabled: !s.drive?.mediaPresent || !!s.job, run: eject },
    ],
  },
  {
    key: 'help',
    label: t('menu.help'),
    actions: [
      { key: 'tour', title: t('menu.tour'), icon: mdiSchoolOutline, disabled: !!s.job || s.view === 'process', run: replayTutorial },
      { key: 'repo', title: t('menu.repo'), icon: mdiGithub, external: true, run: () => void openInBrowser(`${REPOSITORY_URL}/issues?q=label%3Acalibration`) },
      { key: 'issue', title: t('menu.issue'), icon: mdiMessageAlertOutline, external: true, run: () => void openIssue() },
    ],
  },
  // Dev builds only, and so never translated: pretend jobs for looking at the process page.
  ...(import.meta.env.DEV
    ? [{
        key: 'dev',
        label: 'Dev',
        actions: [
          { key: 'mockJob', title: 'Mock job', icon: mdiFire, disabled: !!s.job, run: () => startMockJob() },
          { key: 'mockFail', title: 'Mock job that fails', icon: mdiFire, disabled: !!s.job, run: () => startMockJob(true) },
          { key: 'mockHolo', title: 'Mock hologram burn', icon: mdiFire, disabled: !!s.job, run: () => startMockHoloBurn() },
          { key: 'mockMid', title: 'Mock MID mismatch', icon: mdiFire, disabled: !!s.job, run: () => startMockMidCheck() },
          { key: 'contribute', title: 'Contribute calibration…', icon: mdiShareVariantOutline, run: () => (devShare.value = devContributePreset()) },
          { key: 'pose', title: 'Disc pose…', icon: mdiTuneVariant, run: () => (poseTuner.open = true) },
          { key: 'dots', title: 'MCP dots', icon: mdiDotsGrid, children: [
            { key: 'play', title: 'Play all', run: () => playDots() },
            ...DOT_LOOKS.map((x) => ({ key: x.title, title: x.title, run: () => showDots(x) })),
            { key: 'off', title: 'Hide', run: () => showDots(null) },
          ] },
          // The seen keys must match ThanksPrompt's seenKey.
          { key: 'thanksReset', title: 'Reset thanks prompt', icon: mdiFlowerOutline, run: () => {
            for (const k of Object.keys(localStorage)) if (k.startsWith('discratcher.thanks.')) localStorage.removeItem(k)
            notifySuccess('Thanks prompt reset: it shows again on next launch')
          } },
        ],
      }]
    : []),
])

function onShortcut(e: KeyboardEvent) {
  if (e.metaKey && e.key === '[') {
    e.preventDefault()
    s.back()
  }
}
onMounted(() => {
  window.addEventListener('keydown', onShortcut)
  // Maximising can also come from a double click on the drag region, so follow the window.
  window.addEventListener('resize', syncMaximized)
  void syncMaximized()
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onShortcut)
  window.removeEventListener('resize', syncMaximized)
})
</script>

<style scoped>
.titlebar { position: relative; height: var(--oc-shell-titlebar-height); flex: none; display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); align-items: center; gap: var(--oc-space-sm); padding: 0 0 0 var(--oc-space-md); background: var(--oc-bg-block); border-bottom: 1px solid var(--oc-border-muted); z-index: 10; }
/* Room for the window buttons macOS draws, placed at the bar's middle (tauri.macos.conf.json). */
.titlebar.mac { padding: 0 var(--oc-space-md) 0 78px; }
.notes { max-height: 320px; overflow-y: auto; display: flex; flex-direction: column; gap: var(--oc-space-xs); line-height: 1.6; }
.with-mark { display: inline-flex; align-items: center; gap: var(--oc-space-2xs); }
.notes p { margin: 0; }
.notes .bullet { position: relative; padding-left: var(--oc-space-md); }
.notes .bullet::before { content: ''; position: absolute; left: 4px; top: 0.75em; width: 4px; height: 4px; border-radius: 50%; background: var(--oc-fg-muted); }
.left { display: flex; align-items: center; gap: var(--oc-space-2xs); min-width: 0; }
/* The name sits at the window's centre: placed on the bar itself, so neither side's content nor the
   room kept for the window buttons (wider on the left on macOS) moves it. */
.middle { position: absolute; left: 50%; top: 50%; transform: translate(-50%, -50%); display: flex; justify-content: center; }
.brand { position: relative; display: inline-flex; align-items: center; gap: var(--oc-space-xs); height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border-radius: var(--oc-radius-control); color: var(--oc-fg-muted); font-size: var(--oc-text-sm); }
.mark { width: 11px; height: 14px; color: var(--oc-accent); }
.brand .version-mark { margin-left: -2px; pointer-events: none; }
.brand.busy { color: var(--oc-fg-default); cursor: pointer; }
.brand.busy:hover { background-color: var(--oc-bg-hover); }
.right { display: flex; justify-content: flex-end; align-items: stretch; align-self: stretch; min-width: 0; gap: var(--oc-space-xs); }
/* A newer release: centred like the picker beside it, and in the accent so it reads as news. */
.update { align-self: center; background-color: var(--oc-bg-accent-subtle); color: var(--oc-fg-accent); }
.preset { display: flex; align-items: center; align-self: center; gap: var(--oc-space-2xs); flex: 0 1 clamp(160px, 22vw, 260px); min-width: 120px; }
.picker { flex: 1; min-width: 0; }
.controls { display: flex; align-items: stretch; }
.wc { width: 36px; display: grid; place-items: center; border: 0; padding: 0; background: transparent; color: var(--oc-fg-muted); transition: background-color var(--oc-duration) var(--oc-ease), color var(--oc-duration) var(--oc-ease); }
.wc:hover { background: var(--oc-bg-hover); color: var(--oc-fg-default); }
.wc.close:hover { background: var(--oc-window-close); color: var(--oc-window-close-fg); }
.notice-host { position: relative; align-self: center; min-width: var(--oc-size-lg); min-height: var(--oc-size-sm); display: flex; align-items: center; justify-content: flex-end; }
.flash { display: inline-flex; align-items: center; gap: var(--oc-space-2xs); max-width: min(36vw, 420px); font-size: var(--oc-text-xs); color: var(--oc-fg-muted); opacity: 1; transition: opacity var(--oc-duration) var(--oc-ease); }
.flash.faded { opacity: 0; }
.notice-host:hover .flash, .titlebar:hover .flash { opacity: 1; }
.flash svg, .line svg { flex: none; }
.success svg { color: var(--oc-fg-success); }
.warning svg { color: var(--oc-fg-warning); }
.danger svg { color: var(--oc-fg-danger); }
.panel { position: absolute; top: calc(100% + 4px); z-index: var(--oc-z-overlay); background: var(--oc-bg-surface); border: 1px solid var(--oc-border-default); border-radius: var(--oc-radius-control); box-shadow: var(--oc-shadow-md); cursor: default; }
.tasks { left: 50%; transform: translateX(-50%); width: 320px; padding: var(--oc-space-sm); display: grid; gap: var(--oc-space-sm); }
.task { display: grid; gap: var(--oc-space-xs); min-width: 0; color: var(--oc-fg-default); }
.track { height: 3px; overflow: hidden; border-radius: var(--oc-radius-pill); background: var(--oc-bg-hover); }
.track i { display: block; height: 100%; background: var(--oc-accent); transition: width var(--oc-duration) linear; }
.history { right: 0; width: max-content; max-width: 420px; max-height: 360px; overflow-y: auto; padding: var(--oc-space-sm); display: grid; gap: var(--oc-space-sm); }
.line { display: flex; gap: var(--oc-space-2xs); overflow-wrap: anywhere; }
.line .grow { flex: 1; min-width: 0; }
.line .report { flex: none; height: var(--oc-size-sm); display: flex; align-items: center; gap: 2px; border: 0; padding: 0 var(--oc-space-2xs); border-radius: 4px; background: transparent; color: var(--oc-fg-muted); opacity: 0.72; }
.line .report:hover, .line .report:focus-visible { opacity: 1; background-color: var(--oc-bg-hover); }
.line .report svg { color: var(--oc-fg-muted); }
.line .report:hover svg { color: var(--oc-fg-default); }
.titlebar-progress { position: absolute; left: 0; right: 0; bottom: -1px; height: 2px; }
.titlebar-progress i { display: block; height: 100%; background: var(--oc-accent); transition: width var(--oc-duration) linear; }
</style>
