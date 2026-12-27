<template>
  <div class="shell">
    <TitleBar />
    <div class="body">
      <nav class="rail" :aria-label="t('nav.label')" data-tooltip-placement="right" data-tooltip-group>
        <TransitionGroup name="rail-item">
          <button v-for="n in nav" :key="n.id" type="button" :data-tutorial="`rail.${n.id}`" :class="{ on: n.id === s.view }" :aria-label="n.label" :aria-current="n.id === s.view ? 'page' : undefined" :data-tooltip="n.label" @click="s.view = n.id">
            <UiIcon :path="n.icon" :size="20" />
          </button>
        </TransitionGroup>
        <div class="foot">
          <McpDots />
          <button type="button" :class="{ on: s.view === 'settings' }" :aria-label="t('nav.settings')" :aria-current="s.view === 'settings' ? 'page' : undefined" :data-tooltip="t('nav.settings')" @click="s.view = 'settings'">
            <UiIcon :path="mdiCogOutline" :size="20" />
          </button>
        </div>
      </nav>
      <main class="content">
        <DiscStage />
        <Transition name="page"><HomeView v-if="s.view === 'home'" /></Transition>
        <Transition name="page"><ModelsView v-show="s.view === 'models'" /></Transition>
        <Transition name="page"><CalibrateView v-show="s.view === 'calibrate'" /></Transition>
        <Transition name="page"><HoloView v-if="holoVisited" v-show="s.view === 'holo'" /></Transition>
        <Transition name="page"><SettingsView v-if="s.view === 'settings'" /></Transition>
        <Transition name="page"><ProcessView v-if="s.view === 'process'" /></Transition>
      </main>
      <DiscPosePanel v-if="poseTuner.open" />
      <ThanksPrompt ref="thanks" />
      <StarPrompt v-if="!thanks?.up" />
    </div>
    <UiTutorial />
  </div>
</template>

<script setup lang="ts">
import { mdiAlertCircleOutline, mdiBookshelf, mdiCheckCircleOutline, mdiCogOutline, mdiHomeOutline, mdiLaserPointer, mdiProgressPencil, mdiRulerSquareCompass } from '@mdi/js'
import { computed, defineAsyncComponent, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { call, on } from './api'
import { sizeCm } from './catalog'
import { previewPreset } from './holo/referenceDiscs'
import { say, t } from './i18n'
import { designerWanted, listenForAssistant } from './mcp'
import McpDots from './components/McpDots.vue'
import DiscStage from './components/DiscStage.vue'
import TitleBar from './components/TitleBar.vue'
import StarPrompt from './components/StarPrompt.vue'
import ThanksPrompt from './components/ThanksPrompt.vue'
import UiTutorial from './components/UiTutorial.vue'
import { poseTuner } from './discPose'
import UiIcon from './components/UiIcon.vue'
import { useProcess } from './stores/process'
import { useStudio, type BridgeImportPayload, type BridgeSceneCommand, type View } from './stores/studio'
import { starAsk } from './starPrompt'
import { useTutorialHost } from './tutorial/host'
import { startUpdater } from './updater'
import { reloadUserLocales } from './userLocales'
import CalibrateView from './views/CalibrateView.vue'
import HomeView from './views/HomeView.vue'
import ModelsView from './views/ModelsView.vue'
import ProcessView from './views/ProcessView.vue'
import SettingsView from './views/SettingsView.vue'

// Lazy-loaded so Three.js is split into its own chunk and never slows app startup.
const loadHolo = () => import('./views/HoloView.vue')
const HoloView = defineAsyncComponent(loadHolo)
/** Fetched this long after startup, so the first visit does not wait for it, ms. */
const HOLO_FETCH_MS = 1500
// The decorative disc's pose tuner: loaded only once someone opens it.
const DiscPosePanel = defineAsyncComponent(() => import('./components/DiscPosePanel.vue'))

/** Often enough that inserting a disc feels noticed, with no refresh button to press. */
const DRIVE_POLL_MS = 3000
/** With a disc in, each look makes the drive read it again, and a rewritable one churns audibly: look less often. */
const DISC_POLL_MS = 10000

const s = useStudio()
const process = useProcess()
const thanks = ref<InstanceType<typeof ThanksPrompt> | null>(null)
const holoVisited = ref(s.view === 'holo')
useTutorialHost(() => !!thanks.value?.up || !!starAsk.value)
watch(
  () => s.view,
  (v) => {
    if (v === 'holo') holoVisited.value = true
  },
)
// An AI assistant can ask for the designer before the user has been there.
watch(designerWanted, (wanted) => (holoVisited.value ||= wanted))
// The hologram designer's codebook takes seconds to work out for each disc: done now, in the
// background, the first preview has it ready.
watch(
  () => previewPreset(s.preset, s.preset ? sizeCm(s.preset) : 12),
  (preset) => void call('holo_prepare', { preset }).catch(() => {}),
  { immediate: true },
)
// A job has a page of its own in the rail: it joins when the page opens, stays while the
// job runs and after it ends, and leaves once the user has seen how it ended. A page left
// before its job was started leaves with it.
const jobIcon = computed(() => {
  if (process.status === 'confirm') return s.view === 'process' ? mdiLaserPointer : null
  return { running: mdiLaserPointer, done: mdiCheckCircleOutline, failed: mdiAlertCircleOutline, idle: null }[process.status]
})
const nav = computed<{ id: View; label: string; icon: string }[]>(() => [
  { id: 'home', label: t('nav.home'), icon: mdiHomeOutline },
  { id: 'models', label: t('nav.models'), icon: mdiBookshelf },
  { id: 'calibrate', label: t('nav.calibrate'), icon: mdiRulerSquareCompass },
  { id: 'holo', label: t('nav.holo'), icon: mdiProgressPencil },
  ...(jobIcon.value && process.request ? [{ id: 'process' as View, label: say(process.request.title), icon: jobIcon.value }] : []),
])
let poll = 0
let unmounted = false
let unlistenBridgeImport: (() => void) | null = null
let unlistenSceneCmd: (() => void) | null = null
let unlistenPresetsChanged: (() => void) | null = null
onMounted(async () => {
  void on<BridgeImportPayload>('bridge://import', (payload) => {
    s.pendingBridgeImports.push(payload)
    s.view = 'holo'
  }).then((u) => {
    if (unmounted) u()
    else unlistenBridgeImport = u
  })
  void on<BridgeSceneCommand>('bridge://scene-command', (cmd) => {
    s.pendingSceneCommands.push(cmd)
    s.view = 'holo'
  }).then((u) => {
    if (unmounted) u()
    else unlistenSceneCmd = u
  })
  void on('bridge://presets-changed', () => {
    void s.refreshPresets()
  }).then((u) => {
    if (unmounted) u()
    else unlistenPresetsChanged = u
  })
  void reloadUserLocales()
  void s.refreshPlugins()
  await s.refreshPresets()
  await s.refreshDrives(true)
  process.listen()
  listenForAssistant()
  void startUpdater()
  window.setTimeout(() => void loadHolo().catch(() => {}), HOLO_FETCH_MS)
  const tick = async () => {
    if (!s.job) await s.refreshDrives()
    poll = window.setTimeout(tick, s.drive?.mediaPresent ? DISC_POLL_MS : DRIVE_POLL_MS)
  }
  poll = window.setTimeout(tick, DRIVE_POLL_MS)
})
onBeforeUnmount(() => {
  unmounted = true
  unlistenBridgeImport?.()
  unlistenSceneCmd?.()
  unlistenPresetsChanged?.()
  clearTimeout(poll)
})
</script>

<style scoped>
.shell { height: 100%; display: flex; flex-direction: column; }
.body { flex: 1; min-height: 0; display: flex; }
.rail { width: var(--oc-rail-width); flex: none; padding: var(--oc-space-xs); display: flex; flex-direction: column; background: var(--oc-bg-block); border-right: 1px solid var(--oc-border-muted); }
.rail button { width: var(--oc-size-lg); min-height: var(--oc-size-lg); max-height: var(--oc-size-lg); margin-bottom: var(--oc-space-xs); flex: none; overflow: hidden; border: 0; padding: 0; border-radius: var(--oc-radius-control); background: transparent; color: var(--oc-fg-muted); display: grid; place-items: center; transition: background-color var(--oc-duration) var(--oc-ease), color var(--oc-duration) var(--oc-ease), opacity var(--oc-duration-layout) var(--oc-ease), min-height var(--oc-duration-layout) var(--oc-ease), max-height var(--oc-duration-layout) var(--oc-ease), margin-bottom var(--oc-duration-layout) var(--oc-ease); }
/* A page joining or leaving the rail grows from nothing, as in OpenCard. */
.rail .rail-item-enter-from, .rail .rail-item-leave-to { min-height: 0; max-height: 0; margin-bottom: 0; opacity: 0; }
.rail button:hover { background-color: var(--oc-bg-hover); }
.rail button.on { background-color: var(--oc-bg-active); color: var(--oc-fg-accent); }
.foot { margin-top: auto; }
.rail .foot > button { margin-bottom: 0; }
.content { position: relative; flex: 1; min-width: 0; display: flex; background: var(--oc-bg-stage); }
.content > :not(canvas, .lens) { position: relative; }
</style>
