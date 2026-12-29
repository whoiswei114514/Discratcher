<template>
  <aside ref="panel" class="settings-panel" :style="{ '--right': `${spot.right}px`, '--top': `${spot.top}px` }" :aria-label="name">
    <header class="row" @pointerdown="grab" @pointermove="drag" @pointerup="drop" @pointercancel="drop">
      <span class="name grow ellipsis" :data-tooltip="name" data-tooltip-overflow>{{ name }}</span>
      <a v-if="resets" class="action-link" role="button" tabindex="0" @click="$emit('reset')" @keydown.enter="$emit('reset')">{{ t('holo.reset') }}</a>
      <UiButton icon-only variant="ghost" :icon="mdiClose" :aria-label="t('titlebar.close')" @click="$emit('close')" />
    </header>
    <div class="body"><slot /></div>
  </aside>
</template>

<script lang="ts">
import { ref, shallowRef } from 'vue'

/** Where it was last left, from the stage's top right corner: it comes back there. */
const spot = shallowRef({ right: 0, top: 0 })
</script>

<script setup lang="ts">
// Settings floating over the stage, for the picked crop, model or picture or the group's own light.
// Its heading drags it off what it covers.
import { mdiClose } from '@mdi/js'
import { t } from '../i18n'
import UiButton from './UiButton.vue'

defineProps<{
  name: string
  /** All of it can be reset at once. */
  resets: boolean
}>()
defineEmits<{ reset: []; close: [] }>()

const panel = ref<HTMLElement | null>(null)
let held: { x: number; y: number; right: number; top: number } | null = null
function grab(e: PointerEvent) {
  const el = panel.value
  if (!el || e.button !== 0 || (e.target as Element).closest('button, a')) return
  ;(e.currentTarget as Element).setPointerCapture(e.pointerId)
  held = { x: e.clientX, y: e.clientY, right: (el.offsetParent as HTMLElement).clientWidth - el.offsetLeft - el.offsetWidth, top: el.offsetTop }
}
const drop = () => (held = null)
function drag(e: PointerEvent) {
  if (held) spot.value = { right: held.right + held.x - e.clientX, top: held.top + e.clientY - held.y }
}
</script>

<style scoped>
/* Kept on the stage: under the toolbar, and clear of the legend and the hints along the bottom. */
.settings-panel {
  --panel-w: min(320px, calc(100% - 2 * var(--oc-space-md)));
  --at: clamp(var(--oc-space-md) + var(--bar) + 12px, var(--top), 100% - 240px);
  position: absolute; z-index: 1; top: var(--at);
  right: clamp(var(--oc-space-md), var(--right), 100% - var(--panel-w) - var(--oc-space-md));
  width: var(--panel-w);
  max-height: calc(100% - var(--at) - 48px);
  display: flex; flex-direction: column;
  border-radius: var(--oc-radius-surface);
  background: var(--oc-bg-glass);
  box-shadow: var(--oc-glass-edge);
  backdrop-filter: blur(var(--oc-glass-blur));
  opacity: 0.84;
  transition: opacity var(--oc-duration) var(--oc-ease);
}
.settings-panel:is(:hover, :active, :focus-within, :has(:focus-visible), :has(.sel.open)) { opacity: 1; }
header { flex: none; cursor: grab; touch-action: none; user-select: none; padding: var(--oc-space-xs) var(--oc-space-xs) var(--oc-space-xs) var(--oc-space-md); }
header:active { cursor: grabbing; }
.name { font-weight: 600; }
.body { min-height: 0; overflow-y: auto; overflow-x: hidden; display: flex; flex-direction: column; gap: var(--oc-space-md); padding: var(--oc-space-2xs) var(--oc-space-md) var(--oc-space-md); }
.body > :deep(*) { flex: none; min-width: 0; }
</style>
