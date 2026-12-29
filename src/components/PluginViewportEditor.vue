<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { pluginReadUiAsset, type PluginViewportEditorSpec } from '../api'
import { framesOf } from '../holo/animation'
import type { HoloImage, HoloPosition } from '../holo/scene'
import { locale } from '../i18n'
import type { Layer } from '../types'

const htmlCache = new Map<string, string>()
const RESERVED_ITEM_KEYS = new Set(['id', 'kind', 'path', 'frames', 'frameId'])

const props = defineProps<{
  spec: PluginViewportEditorSpec
  image: HoloImage
  position: HoloPosition
  selectedFrame: number | null
  thumbnails: Readonly<Record<string, string>>
  innerRadiusMm: number
  dataOuterMm?: number
  outerRadiusMm: number
  lampMm: [number, number, number]
  panelOpen: boolean
}>()

const emit = defineEmits<{
  step: []
  'select-frame': [frameIndex: number | null]
  patch: [patch: Record<string, unknown>]
  bypass: []
}>()

const frameRef = ref<HTMLIFrameElement | null>(null)
const html = ref('')
const loadError = ref('')
let iframeReady = false
let sentThumbs: Record<string, string> = {}

function cacheKey(spec: PluginViewportEditorSpec): string {
  return `${spec.pluginId}:${spec.pluginVersion}:${spec.entry}`
}

function readThemeTokens(): Record<string, string> {
  const cs = getComputedStyle(document.documentElement)
  const keys = [
    '--oc-accent',
    '--oc-bg-default',
    '--oc-bg-subtle',
    '--oc-bg-glass',
    '--oc-fg-default',
    '--oc-fg-muted',
    '--oc-border-muted',
    '--oc-glass-edge',
    '--oc-glass-blur',
    '--oc-radius-surface',
    '--oc-radius-sm',
    '--oc-radius-pill',
  ]
  const out: Record<string, string> = {}
  for (const k of keys) out[k] = cs.getPropertyValue(k).trim()
  return out
}

function cloneSafe(val: unknown): unknown {
  if (val === null || val === undefined) return val
  if (typeof val === 'string' || typeof val === 'number' || typeof val === 'boolean') return val
  try {
    return JSON.parse(JSON.stringify(val))
  } catch {
    return undefined
  }
}

function plainLayer(l: Layer): Record<string, unknown> {
  return {
    id: l.id,
    path: l.path,
    name: l.name,
    width: l.width,
    height: l.height,
    x: l.x,
    y: l.y,
    size: l.size,
    rotationDeg: l.rotationDeg,
    invert: !!l.invert,
    contrast: l.contrast,
    brightness: l.brightness,
    pixelated: !!l.pixelated,
    stretchX: l.stretchX,
    stretchY: l.stretchY,
  }
}

function plainItemMeta(img: HoloImage): Record<string, unknown> {
  const out: Record<string, unknown> = {}
  for (const [k, v] of Object.entries(img as unknown as Record<string, unknown>)) {
    if (k === 'frames') continue
    const safe = cloneSafe(v)
    if (safe !== undefined) out[k] = safe
  }
  return out
}

function post(type: string, payload: Record<string, unknown>) {
  const win = frameRef.value?.contentWindow
  if (!win || !iframeReady) return
  win.postMessage({ type, ...payload }, '*')
}

function pushAssets(forceAll = false) {
  if (!iframeReady) return
  const diff: Record<string, string> = {}
  let count = 0
  const list = framesOf(props.image)
  const paths = new Set(list.map((f) => f.path))
  for (const p of paths) {
    const url = props.thumbnails[p]
    if (!url) continue
    if (forceAll || sentThumbs[p] !== url) {
      diff[p] = url
      sentThumbs[p] = url
      count++
    }
  }
  if (count > 0) post('discratcher:viewport:assets', { thumbnails: diff })
}

function pushState() {
  if (!iframeReady) return
  post('discratcher:viewport:state', {
    spec: cloneSafe(props.spec),
    locale: locale.value,
    theme: readThemeTokens(),
    panelOpen: props.panelOpen,
    radii: {
      innerMm: props.innerRadiusMm,
      outerMm: props.outerRadiusMm,
      dataOuterMm: props.dataOuterMm ?? null,
    },
    lampMm: [props.lampMm[0], props.lampMm[1], props.lampMm[2]],
    position: {
      id: props.position.id,
      phiDeg: props.position.phiDeg,
      spin: !!props.position.spin,
    },
    image: plainItemMeta(props.image),
    frames: framesOf(props.image).map(plainLayer),
    selectedFrame: props.selectedFrame,
  })
}

function clamp(v: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, v))
}

function applyFrameUpdates(rawUpdates: unknown) {
  if (!Array.isArray(rawUpdates)) return
  const list = framesOf(props.image)
  for (const entry of rawUpdates) {
    if (!entry || typeof entry !== 'object') continue
    const rec = entry as Record<string, unknown>
    const idx = rec.index
    const patch = rec.patch
    if (typeof idx !== 'number' || !Number.isInteger(idx) || idx < 0 || idx >= list.length) continue
    if (!patch || typeof patch !== 'object') continue
    const target = list[idx]
    const p = patch as Record<string, unknown>
    if (typeof p.x === 'number' && Number.isFinite(p.x)) target.x = clamp(p.x, -0.5, 0.5)
    if (typeof p.y === 'number' && Number.isFinite(p.y)) target.y = clamp(p.y, -0.5, 0.5)
    if (typeof p.size === 'number' && Number.isFinite(p.size)) target.size = clamp(p.size, 0.05, 3.0)
    if (typeof p.stretchX === 'number' && Number.isFinite(p.stretchX)) target.stretchX = clamp(p.stretchX, 0.1, 4.0)
    if (typeof p.stretchY === 'number' && Number.isFinite(p.stretchY)) target.stretchY = clamp(p.stretchY, 0.1, 4.0)
    if (typeof p.rotationDeg === 'number' && Number.isFinite(p.rotationDeg)) target.rotationDeg = clamp(p.rotationDeg, -180, 180)
    if (typeof p.invert === 'boolean') target.invert = p.invert
    if (typeof p.contrast === 'number' && Number.isFinite(p.contrast)) target.contrast = clamp(p.contrast, -100, 100)
    if (typeof p.brightness === 'number' && Number.isFinite(p.brightness)) target.brightness = clamp(p.brightness, -100, 100)
  }
}

function onMessage(e: MessageEvent) {
  const win = frameRef.value?.contentWindow
  if (!win || e.source !== win) return
  const data = e.data
  if (!data || typeof data !== 'object') return
  const msg = data as Record<string, unknown>
  switch (msg.type) {
    case 'discratcher:viewport:ready':
      iframeReady = true
      sentThumbs = {}
      pushAssets(true)
      pushState()
      break
    case 'discratcher:viewport:step':
      emit('step')
      break
    case 'discratcher:viewport:selectFrame': {
      const fi = msg.frameIndex
      if (fi === null || (typeof fi === 'number' && Number.isInteger(fi) && fi >= 0 && fi < framesOf(props.image).length)) {
        emit('select-frame', fi)
      }
      break
    }
    case 'discratcher:viewport:updateFrames':
      applyFrameUpdates(msg.updates)
      break
    case 'discratcher:viewport:patchItem': {
      const rawPatch = msg.patch
      if (!rawPatch || typeof rawPatch !== 'object' || Array.isArray(rawPatch)) break
      const clean: Record<string, unknown> = {}
      for (const [k, v] of Object.entries(rawPatch as Record<string, unknown>)) {
        if (!RESERVED_ITEM_KEYS.has(k)) clean[k] = cloneSafe(v)
      }
      if (Object.keys(clean).length > 0) emit('patch', clean)
      break
    }
    case 'discratcher:viewport:bypass':
      emit('bypass')
      break
  }
}

async function loadHtml() {
  const key = cacheKey(props.spec)
  iframeReady = false
  sentThumbs = {}
  loadError.value = ''
  const cached = htmlCache.get(key)
  if (cached !== undefined) {
    html.value = cached
    return
  }
  try {
    const content = await pluginReadUiAsset(props.spec.pluginId, props.spec.entry)
    if (!content) throw new Error(`Empty UI asset: ${props.spec.entry}`)
    htmlCache.set(key, content)
    html.value = content
  } catch (err) {
    html.value = ''
    loadError.value = String(err)
  }
}

watch(() => cacheKey(props.spec), () => void loadHtml(), { immediate: true })

watch(
  () => [props.thumbnails, framesOf(props.image).map((f) => f.path).join('|')],
  () => pushAssets(false),
  { deep: false },
)

watch(
  () => [
    props.spec,
    locale.value,
    props.panelOpen,
    props.innerRadiusMm,
    props.outerRadiusMm,
    props.dataOuterMm,
    props.lampMm[0],
    props.lampMm[1],
    props.lampMm[2],
    props.position.id,
    props.position.phiDeg,
    props.position.spin,
    props.selectedFrame,
    props.image.id,
    props.image.colour,
    JSON.stringify(plainItemMeta(props.image)),
    framesOf(props.image)
      .map((f) => `${f.id}:${f.path}:${f.x}:${f.y}:${f.size}:${f.stretchX}:${f.stretchY}:${f.rotationDeg}:${f.brightness}:${f.contrast}:${f.invert}:${f.pixelated}`)
      .join('|'),
  ],
  () => pushState(),
  { deep: false },
)

onMounted(() => window.addEventListener('message', onMessage))
onBeforeUnmount(() => window.removeEventListener('message', onMessage))
</script>

<template>
  <div class="plugin-viewport-host">
    <iframe
      v-if="html && !loadError"
      ref="frameRef"
      class="plugin-ve-frame"
      sandbox="allow-scripts"
      :srcdoc="html"
      :title="spec.titleZh || spec.title || spec.id"
    />
    <div v-else-if="loadError" class="plugin-ve-error">
      <div class="small">{{ loadError }}</div>
      <button type="button" class="plugin-ve-fallback" @click="emit('bypass')">
        {{ locale.toLowerCase().startsWith('zh') ? '切换回 3D 视角' : 'Back to 3D view' }}
      </button>
    </div>
  </div>
</template>

<style scoped>
.plugin-viewport-host {
  position: absolute;
  inset: 0;
  overflow: hidden;
}
.plugin-ve-frame {
  display: block;
  width: 100%;
  height: 100%;
  border: 0;
  background: transparent;
}
.plugin-ve-error {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 24px;
  color: var(--oc-fg-muted);
  text-align: center;
}
.plugin-ve-fallback {
  height: 30px;
  padding: 0 12px;
  border: 1px solid var(--oc-border-muted);
  border-radius: var(--oc-radius-sm);
  background: var(--oc-bg-glass);
  color: var(--oc-fg-default);
  cursor: pointer;
}
</style>
