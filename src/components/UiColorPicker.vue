<template>
  <button
    ref="trigger"
    type="button"
    class="trigger"
    :aria-label="label"
    :data-tooltip="label"
    aria-haspopup="dialog"
    :aria-expanded="open"
    @click="toggle"
  >
    <slot />
    <!-- Moved to the page itself; the trigger stays the one root, so a parent's class lands on it. -->
    <Teleport to="body">
    <div v-if="open" ref="panel" class="panel" role="dialog" :aria-label="label" :style="place" @keydown.esc.stop.prevent="close(true)">
      <div
        ref="plane"
        class="plane"
        tabindex="0"
        role="slider"
        :aria-label="label"
        :aria-valuetext="hex"
        :style="{ backgroundColor: `hsl(${hsv.h} 100% 50%)` }"
        @pointerdown="dragPlane"
        @keydown="nudgePlane"
      >
        <span class="cursor" :style="{ left: `${hsv.s * 100}%`, top: `${(1 - hsv.v) * 100}%`, backgroundColor: hex }" />
      </div>
      <div
        ref="hueTrack"
        class="hue"
        tabindex="0"
        role="slider"
        aria-valuemin="0"
        aria-valuemax="360"
        :aria-valuenow="Math.round(hsv.h)"
        @pointerdown="dragHue"
        @keydown="nudgeHue"
      >
        <span class="thumb" :style="{ left: `${(hsv.h / 360) * 100}%` }" />
      </div>
      <div class="row">
        <span class="preview" :style="{ backgroundColor: hex }" />
        <input v-model="draft" class="hex mono" spellcheck="false" maxlength="7" :aria-label="label" @input="onDraftInput" @change="commitDraft" @keydown.enter.prevent="commitDraft" />
      </div>
    </div>
    </Teleport>
  </button>
</template>

<script setup lang="ts">
// A colour, picked the same on every system: a saturation and brightness plane, a hue strip and the
// hex, after OpenCard's colour panel. The native colour input looks different on each system.
// The plane's black and white and the hue strip's stops are the colour model itself, not theme colours.
import { computed, nextTick, onBeforeUnmount, reactive, ref, watch } from 'vue'

const props = defineProps<{ modelValue: string; label: string }>()
const emit = defineEmits<{ 'update:modelValue': [string]; edit: [] }>()

const open = ref(false)
const trigger = ref<HTMLButtonElement | null>(null)
const panel = ref<HTMLElement | null>(null)
const plane = ref<HTMLElement | null>(null)
const hueTrack = ref<HTMLElement | null>(null)
const anchor = ref<DOMRect | null>(null)
/** The measured panel size, so it can open above the trigger when there is no room below. */
const panelHeight = ref(0)
const panelWidth = ref(0)
/** Room between the trigger and the panel, and kept from the window's edge. */
const GAP_PX = 6
const EDGE_PX = 8
/** How far an arrow key moves the plane's cursor or the hue, as a share or in degrees. */
const STEP = 0.02
const HUE_STEP = 2

// ---- HSV, the picker's own space ----
const hsv = reactive({ h: 0, s: 0, v: 0 })
function fromHex(value: string) {
  const m = /^#?([0-9a-f]{6})$/i.exec(value.trim())
  if (!m) return false
  const n = Number.parseInt(m[1], 16)
  const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((c) => c / 255)
  const max = Math.max(r, g, b)
  const d = max - Math.min(r, g, b)
  let h = 0
  if (d) h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4
  // A grey has no hue of its own: the one shown stays.
  if (d) hsv.h = (h * 60 + 360) % 360
  hsv.s = max ? d / max : 0
  hsv.v = max
  return true
}
const hex = computed(() => {
  const { h, s, v } = hsv
  const f = (k: number) => {
    const x = (k + h / 60) % 6
    return v - v * s * Math.max(0, Math.min(x, 4 - x, 1))
  }
  return `#${[f(5), f(3), f(1)].map((c) => Math.round(c * 255).toString(16).padStart(2, '0')).join('')}`.toUpperCase()
})
const draft = ref('')
watch(hex, (v) => (draft.value = v))
watch(
  () => props.modelValue,
  (v) => {
    if (v.toUpperCase() !== hex.value) fromHex(v)
  },
  { immediate: true },
)
function emitHex() {
  if (hex.value !== props.modelValue.toUpperCase()) emit('update:modelValue', hex.value)
}
function setFromText(text: string) {
  const v = text.startsWith('#') ? text : `#${text}`
  if (!/^#?[0-9a-f]{6}$/i.test(v)) return false
  const before = hex.value
  if (!fromHex(v)) return false
  if (hex.value !== before) {
    emit('edit')
    emitHex()
    draft.value = hex.value
  }
  return true
}
function onDraftInput(e: Event) {
  setFromText((e.target as HTMLInputElement).value)
}
function commitDraft() {
  setFromText(draft.value)
  draft.value = hex.value
}

// ---- Dragging ----
function follow(el: HTMLElement | null, e: PointerEvent, apply: (x: number, y: number) => void) {
  if (!el) return
  emit('edit')
  const at = (ev: PointerEvent) => {
    const r = el.getBoundingClientRect()
    apply(Math.min(1, Math.max(0, (ev.clientX - r.left) / r.width)), Math.min(1, Math.max(0, (ev.clientY - r.top) / r.height)))
    emitHex()
  }
  el.setPointerCapture(e.pointerId)
  at(e)
  const move = (ev: PointerEvent) => at(ev)
  const up = () => {
    el.removeEventListener('pointermove', move)
    el.removeEventListener('pointerup', up)
  }
  el.addEventListener('pointermove', move)
  el.addEventListener('pointerup', up)
}
const dragPlane = (e: PointerEvent) => follow(plane.value, e, (x, y) => ((hsv.s = x), (hsv.v = 1 - y)))
const dragHue = (e: PointerEvent) => follow(hueTrack.value, e, (x) => (hsv.h = x * 360))
const clamp01 = (x: number) => Math.min(1, Math.max(0, x))
function nudgePlane(e: KeyboardEvent) {
  const d = { ArrowLeft: [-STEP, 0], ArrowRight: [STEP, 0], ArrowUp: [0, STEP], ArrowDown: [0, -STEP] }[e.key]
  if (!d) return
  e.preventDefault()
  const s = clamp01(hsv.s + d[0])
  const v = clamp01(hsv.v + d[1])
  if (s === hsv.s && v === hsv.v) return
  emit('edit')
  hsv.s = s
  hsv.v = v
  emitHex()
}
function nudgeHue(e: KeyboardEvent) {
  const d = { ArrowLeft: -HUE_STEP, ArrowDown: -HUE_STEP, ArrowRight: HUE_STEP, ArrowUp: HUE_STEP }[e.key]
  if (d == null) return
  e.preventDefault()
  emit('edit')
  hsv.h = (hsv.h + d + 360) % 360
  emitHex()
}

// ---- Opening ----
const place = computed(() => {
  const r = anchor.value
  if (!r) return {}
  const h = panelHeight.value
  const w = panelWidth.value
  const below = window.innerHeight - r.bottom - GAP_PX - EDGE_PX
  const above = r.top - GAP_PX - EDGE_PX
  const flip = h > 0 && below < h && above > below
  const rawTop = flip ? r.top - GAP_PX - h : r.bottom + GAP_PX
  const maxTop = Math.max(EDGE_PX, window.innerHeight - h - EDGE_PX)
  const top = Math.min(Math.max(EDGE_PX, rawTop), maxTop)
  const right = w > 0
    ? Math.max(EDGE_PX, Math.min(window.innerWidth - r.right, window.innerWidth - w - EDGE_PX))
    : Math.max(GAP_PX, window.innerWidth - r.right)
  return { top: `${top}px`, right: `${right}px` }
})
function measure() {
  const box = panel.value?.getBoundingClientRect()
  if (!box) return
  panelHeight.value = box.height
  panelWidth.value = box.width
}
function outside(e: PointerEvent) {
  const t = e.target as Node
  if (!panel.value?.contains(t) && !trigger.value?.contains(t)) close()
}
function close(refocus = false) {
  open.value = false
  panelHeight.value = 0
  panelWidth.value = 0
  document.removeEventListener('pointerdown', outside, true)
  window.removeEventListener('resize', onResize)
  if (refocus) trigger.value?.focus()
}
const onResize = () => close()
async function toggle() {
  if (open.value) return close()
  anchor.value = trigger.value?.getBoundingClientRect() ?? null
  panelHeight.value = 0
  panelWidth.value = 0
  fromHex(props.modelValue)
  draft.value = hex.value
  open.value = true
  document.addEventListener('pointerdown', outside, true)
  window.addEventListener('resize', onResize)
  await nextTick()
  measure()
  await nextTick()
  plane.value?.focus()
}
onBeforeUnmount(() => close())
</script>

<style scoped>
.trigger { padding: 0; border: 0; background: none; cursor: pointer; }
.panel { position: fixed; z-index: var(--oc-z-overlay); width: var(--oc-color-panel-width); display: grid; gap: var(--oc-space-sm); padding: var(--oc-space-sm); background: var(--oc-bg-surface); border: 1px solid var(--oc-border-default); border-radius: var(--oc-radius-surface); box-shadow: var(--oc-shadow-lg); }
.plane { position: relative; height: var(--oc-color-plane-height); border-radius: var(--oc-radius-control); background-image: linear-gradient(to top, #000, transparent), linear-gradient(to right, #fff, transparent); cursor: crosshair; touch-action: none; }
.cursor { position: absolute; width: var(--oc-color-cursor-size); height: var(--oc-color-cursor-size); transform: translate(-50%, -50%); border: var(--oc-color-handle-border) solid var(--oc-knob-on); border-radius: 50%; box-shadow: var(--oc-color-handle-shadow); pointer-events: none; }
.hue { position: relative; height: var(--oc-color-track-height); margin: 2px 0; border-radius: var(--oc-radius-pill); background: linear-gradient(to right, #f00, #ff0 17%, #0f0 33%, #0ff 50%, #00f 67%, #f0f 83%, #f00); cursor: pointer; touch-action: none; }
.thumb { position: absolute; top: 50%; width: var(--oc-color-handle-width); height: var(--oc-color-handle-height); transform: translate(-50%, -50%); border: var(--oc-color-handle-border) solid var(--oc-knob-on); border-radius: var(--oc-radius-pill); box-shadow: var(--oc-color-handle-shadow); pointer-events: none; }
.plane:focus-visible, .hue:focus-visible { outline: none; box-shadow: var(--oc-focus-ring); }
.row { display: flex; align-items: center; gap: var(--oc-space-xs); }
.preview { width: var(--oc-size-md); height: var(--oc-size-md); flex: none; border-radius: var(--oc-radius-control); box-shadow: inset 0 0 0 1px var(--oc-border-default); }
.hex { flex: 1; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border: 1px solid transparent; border-radius: var(--oc-radius-control); background: var(--oc-bg-input); color: var(--oc-fg-default); font-family: var(--oc-font-mono); }
.hex:focus { outline: none; border-color: var(--oc-accent); }
</style>
