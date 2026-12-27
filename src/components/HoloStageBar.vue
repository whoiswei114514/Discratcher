<template>
  <header ref="bar" class="stage-bar">
    <UiSegmented v-model="tab" class="mode-seg" data-tutorial="holo.tabs" :options="tabs" :data-tooltip="t('holo.toggleViewKey')" />
    <div class="toolbar">
      <UiButton v-for="f in FILE" :key="f.does" icon-only variant="ghost" :icon="f.icon" :external="f.external" :disabled="f.does === 'render' && !canRender" :aria-label="t(f.label)" :data-tooltip="f.key ? `${t(f.label)} (${MOD}${f.key})` : t(f.label)" @click="$emit('do', f.does)" />
    </div>
    <Transition name="bar" mode="out-in" @after-enter="note">
      <div v-if="shown === 'edit'" class="toolbar" role="toolbar" :aria-label="t('holo.modeEdit')">
        <UiButton v-for="g in GIZMOS" :key="g.mode" icon-only :variant="mode === g.mode ? 'soft' : 'ghost'" :icon="g.icon" :aria-label="t(g.label)" :aria-pressed="mode === g.mode" @click="mode = g.mode" />
        <span class="sep" aria-hidden="true" />
        <UiButton icon-only :variant="snap ? 'soft' : 'ghost'" :icon="mdiGrid" :aria-label="t('holo.snap')" :aria-pressed="snap" @click="snap = !snap" />
        <UiButton icon-only :variant="isolate ? 'soft' : 'ghost'" :icon="mdiImageFilterCenterFocus" :aria-label="t('holo.isolate')" :aria-pressed="isolate" :data-tooltip="`${t('holo.isolate')} (H)`" @click="isolate = !isolate" />
        <span class="sep" aria-hidden="true" />
        <UiButton icon-only variant="ghost" :icon="mdiUndo" :disabled="!canUndo" :aria-label="t('holo.undo')" :data-tooltip="`${t('holo.undo')} (${MOD}Z)`" @click="$emit('do', 'undo')" />
        <UiButton icon-only variant="ghost" :icon="mdiRedo" :disabled="!canRedo" :aria-label="t('holo.redo')" :data-tooltip="`${t('holo.redo')} (⇧${MOD}Z)`" @click="$emit('do', 'redo')" />
        <span class="sep" aria-hidden="true" />
        <UiButton icon-only variant="ghost" :icon="mdiNumeric2BoxMultipleOutline" :disabled="!hasSelection" :aria-label="t('holo.duplicate')" :data-tooltip="`${t('holo.duplicate')} (${MOD}D)`" @click="$emit('do', 'duplicate')" />
        <UiButton icon-only variant="ghost" :icon="mdiTrashCanOutline" :disabled="!hasSelection" :aria-label="t('holo.delete')" @click="$emit('do', 'delete')" />
        <span class="sep" aria-hidden="true" />
        <UiButton icon-only variant="ghost" :icon="mdiCrosshairsGps" :disabled="!canFocus" :aria-label="t('holo.focus')" @click="$emit('do', 'focus')" />
        <UiButton icon-only variant="ghost" :icon="mdiRestore" :aria-label="t('holo.resetCamera')" @click="$emit('do', 'resetCamera')" />
        <slot />
      </div>
      <div v-else class="toolbar">
        <span class="mono muted small">{{ readout }}</span>
      </div>
    </Transition>
  </header>
</template>

<script lang="ts">
import { mdiAxisArrow, mdiCursorMove, mdiResize, mdiRotateOrbit } from '@mdi/js'
import type { GizmoMode } from './HoloViewport3D.vue'

/** The disc's tools, each with its key. */
export const GIZMOS: { mode: GizmoMode; icon: string; label: string; key: string }[] = [
  { mode: 'all', icon: mdiAxisArrow, label: 'holo.transformAll', key: 'q' },
  { mode: 'translate', icon: mdiCursorMove, label: 'holo.move', key: 'w' },
  { mode: 'rotate', icon: mdiRotateOrbit, label: 'holo.rotate', key: 'e' },
  { mode: 'scale', icon: mdiResize, label: 'holo.scaleTool', key: 'r' },
]
export type StageAction = 'undo' | 'redo' | 'close' | 'open' | 'save' | 'template' | 'render' | 'submit' | 'duplicate' | 'delete' | 'focus' | 'resetCamera'
</script>

<script setup lang="ts">
// Over the disc: edit or preview, what is done with the design as a file, and the tools of the edit
// side. The slot adds to those.
import { mdiCameraOutline, mdiCloseBoxOutline, mdiNumeric2BoxMultipleOutline, mdiContentSaveOutline, mdiCrosshairsGps, mdiEarthArrowUp, mdiFolderOpenOutline, mdiGrid, mdiImageFilterCenterFocus, mdiRedo, mdiRestore, mdiShapePlusOutline, mdiTrashCanOutline, mdiUndo } from '@mdi/js'
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiSegmented from './UiSegmented.vue'

type Tab = 'edit' | 'preview'
defineProps<{
  /** The view on screen, which may lag the tab. */
  shown: Tab
  canUndo: boolean
  canRedo: boolean
  canRender: boolean
  canFocus: boolean
  /** Something to copy or delete. */
  hasSelection: boolean
  /** The turn and tilt the preview shows. */
  readout: string
}>()
const emit = defineEmits<{ do: [action: StageAction]; /** How tall it is, px: a narrow stage wraps it. */ height: [px: number] }>()
const tab = defineModel<Tab>('tab', { required: true })
const mode = defineModel<GizmoMode>('mode', { required: true })
const snap = defineModel<boolean>('snap', { required: true })
const isolate = defineModel<boolean>('isolate', { required: true })

const MOD = navigator.userAgent.includes('Mac') ? '⌘' : 'Ctrl+'
const FILE: { does: StageAction; icon: string; label: string; key?: string; external?: boolean }[] = [
  { does: 'close', icon: mdiCloseBoxOutline, label: 'holo.closeDesign' },
  { does: 'open', icon: mdiFolderOpenOutline, label: 'holo.openDesign', key: 'O' },
  { does: 'save', icon: mdiContentSaveOutline, label: 'holo.saveDesign', key: 'S' },
  { does: 'template', icon: mdiShapePlusOutline, label: 'holo.saveAsTemplate' },
  { does: 'render', icon: mdiCameraOutline, label: 'render.title' },
  { does: 'submit', icon: mdiEarthArrowUp, label: 'holo.submitTemplate', external: true },
]
const tabs = computed(() => [
  { value: 'edit', label: t('holo.modeEdit') },
  { value: 'preview', label: t('holo.modePreview') },
])

// ---- Wrapping: a toolbar that changes rows glides to its new place ----
const bar = ref<HTMLElement | null>(null)
let height = 0
let places = new Map<HTMLElement, { x: number; y: number }>()
function note() {
  places = new Map([...bar.value!.querySelectorAll<HTMLElement>(':scope > .toolbar')].map((el) => [el, { x: el.offsetLeft, y: el.offsetTop }]))
}
function settle() {
  const now = bar.value?.offsetHeight
  // Nothing to tell while the stage is hidden.
  if (!now) return
  const was = places
  note()
  if (now === height) return
  const first = !height
  height = now
  emit('height', now)
  if (first || matchMedia('(prefers-reduced-motion: reduce)').matches) return
  const root = getComputedStyle(document.documentElement)
  const timing = { duration: Number.parseFloat(root.getPropertyValue('--oc-duration-fold')) || 0, easing: root.getPropertyValue('--oc-ease').trim() || 'ease' }
  for (const [el, to] of places) {
    const from = was.get(el)
    if (from && (from.x !== to.x || from.y !== to.y)) el.animate([{ transform: `translate(${from.x - to.x}px, ${from.y - to.y}px)` }, { transform: 'none' }], timing)
  }
}
// Called between layout and paint, so a toolbar is never seen in its new place before it sets off.
const observer = new ResizeObserver(settle)
onMounted(() => observer.observe(bar.value!))
onBeforeUnmount(() => observer.disconnect())
</script>

<style scoped>
.stage-bar { display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: var(--oc-space-sm); pointer-events: none; }
.stage-bar > * { pointer-events: auto; }
.mode-seg { flex: none; width: 148px; margin-right: auto; }
.toolbar { display: flex; align-items: center; gap: 2px; padding: 2px; border-radius: var(--oc-radius-control); background: var(--oc-bg-glass); box-shadow: var(--oc-glass-edge); backdrop-filter: blur(var(--oc-glass-blur)); }
.sep { width: 1px; height: 16px; margin: 0 var(--oc-space-2xs); background: var(--oc-border-muted); }
.bar-enter-active, .bar-leave-active { transition: opacity 120ms var(--oc-ease), transform 120ms var(--oc-ease); }
.bar-enter-from, .bar-leave-to { opacity: 0; transform: translateY(-2px); }
@media (prefers-reduced-motion: reduce) { .bar-enter-active, .bar-leave-active { transition: none; } }
</style>
