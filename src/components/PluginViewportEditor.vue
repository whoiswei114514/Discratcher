<script setup lang="ts">
import {
  mdiAxisArrow,
  mdiCrosshairsGps,
  mdiCubeOutline,
  mdiImageFilterCenterFocus,
  mdiRestore,
} from '@mdi/js'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { PluginViewportEditorSpec } from '../api'
import { framesOf } from '../holo/animation'
import type { HoloImage, HoloPosition } from '../holo/scene'
import { locale } from '../i18n'
import type { Layer } from '../types'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'

interface EditorOptions {
  allowLinkAll?: boolean
  allowLockX?: boolean
  clampToSector?: boolean
  defaultLinkAll?: boolean
  defaultLockX?: boolean
}

interface SectorGeometry {
  m: number
  across: number
  sectorSpan: number
  half: number
  basePhi: number
  sectorPhis: number[]
  boxW: number
  boxH: number
  boxCy: number
  wedgeHalfW: number
  wedgeHalfH: number
}

interface FrameMetrics {
  pw: number
  ph: number
  coverSize: number
  userScale: number
  effSize: number
  wNorm: number
  hNorm: number
  halfW: number
  halfH: number
  cxNorm: number
  cyNorm: number
  limX: number
  limY: number
}

interface CanvasView {
  width: number
  height: number
  cx: number
  cy: number
  scale: number
  acrossPx: number
}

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
  bypass: []
}>()

const isZh = computed(() => locale.value.toLowerCase().startsWith('zh'))
const editorOpts = computed<EditorOptions>(() => (props.spec.options ?? {}) as EditorOptions)
const allowLinkAll = computed(() => editorOpts.value.allowLinkAll !== false)
const allowLockX = computed(() => editorOpts.value.allowLockX !== false)
const clampToSector = computed(() => editorOpts.value.clampToSector !== false)

const frames = computed(() => framesOf(props.image))
const activeSectorIdx = ref(Math.max(0, props.selectedFrame ?? 0))
const linkAll = ref(Boolean(editorOpts.value.defaultLinkAll ?? false))
const lockX = ref(Boolean(editorOpts.value.defaultLockX ?? false))
const viewZoom = ref(1)
const viewPan = ref({ x: 0, y: 0 })
const hoveredIdx = ref<number | null>(null)
const isDragging = ref(false)
const canvasSize = ref({ width: 800, height: 600 })

const rootRef = ref<HTMLElement | null>(null)
const canvasRef = ref<HTMLCanvasElement | null>(null)
const imgCache = new Map<string, HTMLImageElement>()
let resizeObs: ResizeObserver | null = null
let rafId = 0
let wheelStepTimer = 0
let wheelStepActive = false

const offsetDeg = computed(() => {
  const field = props.spec.offsetField || 'sectorOffsetDeg'
  const raw = (props.image as unknown as Record<string, unknown>)[field]
  return typeof raw === 'number' && Number.isFinite(raw) ? raw : 0
})

const geom = computed<SectorGeometry>(() => {
  const list = frames.value
  const m = Math.max(1, list.length)
  const rIn = Math.max(0, props.innerRadiusMm)
  const rOut = Math.max(rIn + 1, props.outerRadiusMm)
  const across = 2 * rOut
  const sectorSpan = (Math.PI * 2) / m
  const half = 0.5 * sectorSpan
  const basePhi = ((props.position.phiDeg + offsetDeg.value) * Math.PI) / 180
  const sectorPhis = Array.from({ length: m }, (_, k) => basePhi + k * sectorSpan)

  let boxW = across
  let boxH = across
  let boxCy = 0
  if (m === 2) {
    boxW = across
    boxH = rOut
    boxCy = -0.5 * rOut
  } else if (m >= 3) {
    const yTop = -rOut
    const yBot = -rIn * Math.cos(half)
    const xHalf = rOut * Math.sin(half)
    boxW = 2 * xHalf
    boxH = yBot - yTop
    boxCy = 0.5 * (yTop + yBot)
  }

  return {
    m,
    across,
    sectorSpan,
    half,
    basePhi,
    sectorPhis,
    boxW,
    boxH,
    boxCy,
    wedgeHalfW: (0.5 * boxW) / across,
    wedgeHalfH: (0.5 * boxH) / across,
  }
})

function ensureImage(path: string): HTMLImageElement | null {
  const url = props.thumbnails[path]
  if (!url) return null
  const existing = imgCache.get(path)
  if (existing && existing.dataset.srcUrl === url) return existing
  const img = new Image()
  img.dataset.srcUrl = url
  img.onload = () => scheduleDraw()
  img.src = url
  imgCache.set(path, img)
  return img
}

function frameMetrics(layer: Layer, g: SectorGeometry): FrameMetrics {
  const el = imgCache.get(layer.path)
  const pw = Math.max(1, layer.width || el?.naturalWidth || 1)
  const ph = Math.max(1, layer.height || el?.naturalHeight || 1)
  const long = Math.max(pw, ph)
  const needW = g.boxW / g.across
  const needH = g.boxH / g.across
  const coverSize = Math.max((needW * long) / pw, (needH * long) / ph) * 1.01
  const userScale = Number.isFinite(layer.size) && layer.size > 0 ? layer.size : 1
  const effSize = coverSize * userScale
  const sx = Number.isFinite(layer.stretchX) && layer.stretchX > 0 ? layer.stretchX : 1
  const sy = Number.isFinite(layer.stretchY) && layer.stretchY > 0 ? layer.stretchY : 1
  const wNorm = (effSize * sx * pw) / long
  const hNorm = (effSize * sy * ph) / long
  const halfW = 0.5 * wNorm
  const halfH = 0.5 * hNorm
  const ux = Number.isFinite(layer.x) ? layer.x : 0
  const uy = Number.isFinite(layer.y) ? layer.y : 0
  const limX = Math.min(0.5, Math.max(g.wedgeHalfW * 0.85, halfW - g.wedgeHalfW * 0.15))
  const limY = Math.min(0.5, Math.max(g.wedgeHalfH * 0.85, halfH - g.wedgeHalfH * 0.15))
  return {
    pw,
    ph,
    coverSize,
    userScale,
    effSize,
    wNorm,
    hNorm,
    halfW,
    halfH,
    cxNorm: ux,
    cyNorm: g.boxCy / g.across + uy,
    limX,
    limY,
  }
}

function getCanvasView(): CanvasView {
  const width = Math.max(1, canvasSize.value.width)
  const height = Math.max(1, canvasSize.value.height)
  const panelInset = props.panelOpen ? 296 : 0
  const availW = Math.max(200, width - panelInset)
  const availH = Math.max(200, height - 150)
  const rOut = Math.max(1, props.outerRadiusMm)
  const baseScale = Math.min(availW, availH) / (2 * rOut * 1.24)
  const scale = baseScale * viewZoom.value
  return {
    width,
    height,
    cx: availW * 0.5 + viewPan.value.x,
    cy: 52 + availH * 0.5 + viewPan.value.y,
    scale,
    acrossPx: 2 * rOut * scale,
  }
}

function badgeCenter(k: number, g: SectorGeometry, v: CanvasView): { x: number; y: number } {
  const phi = g.sectorPhis[k]
  const r = props.outerRadiusMm * v.scale + 16
  return { x: v.cx + Math.sin(phi) * r, y: v.cy - Math.cos(phi) * r }
}

function sectorAtPoint(px: number, py: number): { sector: number | null; badge: number | null } {
  const g = geom.value
  const v = getCanvasView()
  for (let k = 0; k < g.m; k++) {
    const b = badgeCenter(k, g, v)
    if (Math.hypot(px - b.x, py - b.y) <= 13) return { sector: k, badge: k }
  }
  const dx = px - v.cx
  const dy = py - v.cy
  const rMm = Math.hypot(dx, dy) / Math.max(1e-6, v.scale)
  if (rMm < props.innerRadiusMm || rMm > props.outerRadiusMm) return { sector: null, badge: null }
  const ang = Math.atan2(dx, -dy)
  const rel = ((ang - g.basePhi + g.half) % (Math.PI * 2) + Math.PI * 2) % (Math.PI * 2)
  const k = Math.min(g.m - 1, Math.floor(rel / g.sectorSpan))
  return { sector: k, badge: null }
}

function clampCoord(val: number, lim: number): number {
  const next = clampToSector.value ? Math.max(-lim, Math.min(lim, val)) : Math.max(-0.5, Math.min(0.5, val))
  return Math.round(next * 10000) / 10000
}

function contrastGainCss(contrast: number): number {
  const c = Math.max(-100, Math.min(100, contrast || 0))
  return Math.max(0, 1 + c / 100)
}

function brightnessCss(brightness: number): number {
  const b = Math.max(-100, Math.min(100, brightness || 0))
  return Math.max(0, 1 + b / 100)
}

function layerFilter(layer: Layer): string {
  const parts: string[] = []
  if (!props.image.colour) parts.push('grayscale(1)')
  if (layer.brightness) parts.push(`brightness(${brightnessCss(layer.brightness).toFixed(3)})`)
  if (layer.contrast) parts.push(`contrast(${contrastGainCss(layer.contrast).toFixed(3)})`)
  if (layer.invert) parts.push('invert(1)')
  return parts.length ? parts.join(' ') : 'none'
}

function drawRoundedRect(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  ctx.beginPath()
  ctx.moveTo(x + r, y)
  ctx.lineTo(x + w - r, y)
  ctx.quadraticCurveTo(x + w, y, x + w, y + r)
  ctx.lineTo(x + w, y + h - r)
  ctx.quadraticCurveTo(x + w, y + h, x + w - r, y + h)
  ctx.lineTo(x + r, y + h)
  ctx.quadraticCurveTo(x, y + h, x, y + h - r)
  ctx.lineTo(x, y + r)
  ctx.quadraticCurveTo(x, y, x + r, y)
  ctx.closePath()
}

function scheduleDraw() {
  if (rafId) return
  rafId = window.requestAnimationFrame(() => {
    rafId = 0
    draw()
  })
}

function draw() {
  const canvas = canvasRef.value
  if (!canvas) return
  const ctx = canvas.getContext('2d')
  if (!ctx) return

  const v = getCanvasView()
  const g = geom.value
  const dpr = Math.min(window.devicePixelRatio || 1, 2)
  const targetW = Math.max(1, Math.round(v.width * dpr))
  const targetH = Math.max(1, Math.round(v.height * dpr))
  if (canvas.width !== targetW || canvas.height !== targetH) {
    canvas.width = targetW
    canvas.height = targetH
  }

  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  ctx.clearRect(0, 0, v.width, v.height)

  const rInPx = props.innerRadiusMm * v.scale
  const rOutPx = props.outerRadiusMm * v.scale
  const style = getComputedStyle(document.documentElement)
  const accent = style.getPropertyValue('--oc-accent').trim() || '#7c3aed'
  const fg = style.getPropertyValue('--oc-fg-default').trim() || '#1f2328'
  const muted = style.getPropertyValue('--oc-fg-muted').trim() || '#6e7781'

  // Subtle disc substrate ring
  ctx.save()
  ctx.beginPath()
  ctx.arc(v.cx, v.cy, rOutPx, 0, Math.PI * 2)
  ctx.arc(v.cx, v.cy, rInPx, 0, Math.PI * 2, true)
  ctx.fillStyle = 'rgba(130, 138, 156, 0.14)'
  ctx.fill('evenodd')
  ctx.restore()

  // Draw each sector image clipped cleanly inside its annular wedge
  const list = frames.value
  const safeActive = Math.max(0, Math.min(g.m - 1, activeSectorIdx.value))
  for (let k = 0; k < g.m; k++) {
    const layer = list[k]
    const phi = g.sectorPhis[k]
    const imgEl = ensureImage(layer.path)
    const m = frameMetrics(layer, g)
    const startAng = -Math.PI / 2 - g.half
    const endAng = -Math.PI / 2 + g.half

    ctx.save()
    ctx.translate(v.cx, v.cy)
    ctx.rotate(phi)

    // Clip to annular wedge
    ctx.beginPath()
    if (g.m === 1) {
      ctx.arc(0, 0, rOutPx, 0, Math.PI * 2)
      ctx.arc(0, 0, rInPx, 0, Math.PI * 2, true)
    } else {
      ctx.arc(0, 0, rOutPx, startAng, endAng, false)
      ctx.arc(0, 0, rInPx, endAng, startAng, true)
      ctx.closePath()
    }
    ctx.clip('evenodd')

    if (imgEl && imgEl.complete && imgEl.naturalWidth > 0) {
      ctx.save()
      ctx.translate(m.cxNorm * v.acrossPx, m.cyNorm * v.acrossPx)
      ctx.rotate(((layer.rotationDeg || 0) * Math.PI) / 180)
      ctx.imageSmoothingEnabled = !layer.pixelated
      ctx.filter = layerFilter(layer)
      const dw = m.wNorm * v.acrossPx
      const dh = m.hNorm * v.acrossPx
      ctx.drawImage(imgEl, -dw * 0.5, -dh * 0.5, dw, dh)
      ctx.restore()
    }

    // Highlight tint for non-active sectors slightly dimmed when editing one
    if (!linkAll.value && k !== safeActive && hoveredIdx.value !== k) {
      ctx.fillStyle = 'rgba(15, 23, 42, 0.14)'
      ctx.fillRect(-rOutPx, -rOutPx, rOutPx * 2, rOutPx * 2)
    }
    ctx.restore()
  }

  // Optional data ring dashed outline
  if (props.dataOuterMm && props.dataOuterMm > props.innerRadiusMm && props.dataOuterMm < props.outerRadiusMm) {
    ctx.save()
    ctx.beginPath()
    ctx.arc(v.cx, v.cy, props.dataOuterMm * v.scale, 0, Math.PI * 2)
    ctx.setLineDash([5, 5])
    ctx.strokeStyle = 'rgba(124, 58, 237, 0.45)'
    ctx.lineWidth = 1.25
    ctx.stroke()
    ctx.restore()
  }

  // Disc inner & outer borders
  ctx.save()
  ctx.strokeStyle = 'rgba(100, 110, 128, 0.55)'
  ctx.lineWidth = 1.5
  ctx.beginPath()
  ctx.arc(v.cx, v.cy, rOutPx, 0, Math.PI * 2)
  ctx.stroke()
  ctx.beginPath()
  ctx.arc(v.cx, v.cy, rInPx, 0, Math.PI * 2)
  ctx.stroke()
  ctx.restore()

  // Sector divider lines
  if (g.m > 1) {
    ctx.save()
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.85)'
    ctx.lineWidth = 2
    for (let k = 0; k < g.m; k++) {
      const divPhi = g.sectorPhis[k] - g.half
      ctx.beginPath()
      ctx.moveTo(v.cx + Math.sin(divPhi) * rInPx, v.cy - Math.cos(divPhi) * rInPx)
      ctx.lineTo(v.cx + Math.sin(divPhi) * rOutPx, v.cy - Math.cos(divPhi) * rOutPx)
      ctx.stroke()
    }
    ctx.strokeStyle = 'rgba(30, 41, 59, 0.35)'
    ctx.lineWidth = 1
    for (let k = 0; k < g.m; k++) {
      const divPhi = g.sectorPhis[k] - g.half
      ctx.beginPath()
      ctx.moveTo(v.cx + Math.sin(divPhi) * rInPx, v.cy - Math.cos(divPhi) * rInPx)
      ctx.lineTo(v.cx + Math.sin(divPhi) * rOutPx, v.cy - Math.cos(divPhi) * rOutPx)
      ctx.stroke()
    }
    ctx.restore()
  }

  // Active sector wedge border + local tangent (X) & radial (Y) axes
  for (let k = 0; k < g.m; k++) {
    const isTarget = linkAll.value || k === safeActive
    const isHover = hoveredIdx.value === k
    if (!isTarget && !isHover) continue

    const phi = g.sectorPhis[k]
    const startAng = -Math.PI / 2 - g.half
    const endAng = -Math.PI / 2 + g.half

    ctx.save()
    ctx.translate(v.cx, v.cy)
    ctx.rotate(phi)
    ctx.beginPath()
    if (g.m === 1) {
      ctx.arc(0, 0, rOutPx, 0, Math.PI * 2)
      ctx.arc(0, 0, rInPx, 0, Math.PI * 2, true)
    } else {
      ctx.arc(0, 0, rOutPx, startAng, endAng, false)
      ctx.arc(0, 0, rInPx, endAng, startAng, true)
      ctx.closePath()
    }
    ctx.strokeStyle = k === safeActive ? accent : 'rgba(124, 58, 237, 0.55)'
    ctx.lineWidth = k === safeActive ? 2.5 : 1.5
    ctx.stroke()

    // Draw local frame guides only on primary active sector
    if (k === safeActive) {
      const layer = list[k]
      const m = frameMetrics(layer, g)
      const imgCx = m.cxNorm * v.acrossPx
      const imgCy = m.cyNorm * v.acrossPx

      // Radial Y guide (along disc diameter / sector bisector)
      ctx.beginPath()
      ctx.moveTo(0, -rInPx)
      ctx.lineTo(0, -rOutPx)
      ctx.strokeStyle = 'rgba(16, 185, 129, 0.9)'
      ctx.lineWidth = 1.6
      ctx.setLineDash([4, 3])
      ctx.stroke()
      ctx.setLineDash([])

      // Tangent X guide (perpendicular to radius at image center)
      const txHalf = Math.min(rOutPx * Math.sin(g.half), 48)
      ctx.beginPath()
      ctx.moveTo(imgCx - txHalf, imgCy)
      ctx.lineTo(imgCx + txHalf, imgCy)
      ctx.strokeStyle = lockX.value ? 'rgba(148, 163, 184, 0.7)' : 'rgba(239, 68, 68, 0.9)'
      ctx.lineWidth = lockX.value ? 1.4 : 1.6
      ctx.setLineDash(lockX.value ? [3, 4] : [4, 3])
      ctx.stroke()
      ctx.setLineDash([])

      // Image center dot
      ctx.beginPath()
      ctx.arc(imgCx, imgCy, 4.5, 0, Math.PI * 2)
      ctx.fillStyle = accent
      ctx.fill()
      ctx.strokeStyle = '#fff'
      ctx.lineWidth = 1.5
      ctx.stroke()

      // Small axis pill labels
      ctx.font = '600 10px system-ui, -apple-system, sans-serif'
      ctx.textAlign = 'center'
      ctx.textBaseline = 'middle'
      const yLabel = isZh.value ? 'Y 径向' : 'Y Radial'
      ctx.fillStyle = 'rgba(15, 23, 42, 0.78)'
      drawRoundedRect(ctx, -22, -rOutPx + 8, 44, 16, 8)
      ctx.fill()
      ctx.fillStyle = '#34d399'
      ctx.fillText(yLabel, 0, -rOutPx + 16)

      const xLabel = lockX.value ? (isZh.value ? 'X 已锁' : 'X Lock') : isZh.value ? 'X 切向' : 'X Tan'
      ctx.fillStyle = 'rgba(15, 23, 42, 0.78)'
      drawRoundedRect(ctx, imgCx + 10, imgCy - 8, 44, 16, 8)
      ctx.fill()
      ctx.fillStyle = lockX.value ? '#cbd5e1' : '#f87171'
      ctx.fillText(xLabel, imgCx + 32, imgCy)
    }
    ctx.restore()
  }

  // Lamp azimuth indicator on outer rim (▲ pointing toward lamp)
  const thetaLamp =
    Math.hypot(props.lampMm[0], props.lampMm[1]) < 1e-6 ? 0 : Math.atan2(props.lampMm[0], props.lampMm[1])
  ctx.save()
  ctx.translate(v.cx, v.cy)
  ctx.rotate(thetaLamp)
  ctx.beginPath()
  ctx.moveTo(0, -(rOutPx + 29))
  ctx.lineTo(-5.5, -(rOutPx + 21))
  ctx.lineTo(5.5, -(rOutPx + 21))
  ctx.closePath()
  ctx.fillStyle = accent
  ctx.fill()
  ctx.restore()

  // Clickable numbered rim badges (1..m)
  for (let k = 0; k < g.m; k++) {
    const b = badgeCenter(k, g, v)
    const active = k === safeActive
    const lit = linkAll.value || active || hoveredIdx.value === k
    ctx.save()
    ctx.beginPath()
    ctx.arc(b.x, b.y, active ? 11.5 : 10, 0, Math.PI * 2)
    ctx.fillStyle = active ? accent : lit ? 'rgba(124, 58, 237, 0.16)' : 'rgba(255, 255, 255, 0.85)'
    ctx.fill()
    ctx.strokeStyle = active ? '#fff' : lit ? accent : 'rgba(100, 110, 128, 0.45)'
    ctx.lineWidth = active ? 2 : 1.2
    ctx.stroke()
    ctx.font = '600 11px system-ui, -apple-system, sans-serif'
    ctx.textAlign = 'center'
    ctx.textBaseline = 'middle'
    ctx.fillStyle = active ? '#fff' : lit ? accent : fg
    ctx.fillText(String(k + 1), b.x, b.y + 0.5)
    ctx.restore()
  }

  // Subtle center text indicator when zoomed / link mode
  ctx.save()
  ctx.font = '500 11px system-ui, -apple-system, sans-serif'
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  ctx.fillStyle = muted
  ctx.fillText(linkAll.value ? (isZh.value ? '联动' : 'LINK') : `#${safeActive + 1}`, v.cx, v.cy)
  ctx.restore()
}

// ---- Pointer & wheel interactions ----
interface DragState {
  kind: 'frame' | 'pan'
  sectorIdx: number
  startX: number
  startY: number
  startPanX: number
  startPanY: number
  moved: boolean
  stepped: boolean
  snapshots: { layer: Layer; x: number; y: number }[]
}

let drag: DragState | null = null

function pointerLocal(e: PointerEvent): { x: number; y: number } {
  const rect = canvasRef.value?.getBoundingClientRect()
  if (!rect) return { x: 0, y: 0 }
  return { x: e.clientX - rect.left, y: e.clientY - rect.top }
}

function onPointerDown(e: PointerEvent) {
  const canvas = canvasRef.value
  if (!canvas) return
  const pt = pointerLocal(e)

  if (e.button === 1 || e.button === 2) {
    canvas.setPointerCapture(e.pointerId)
    drag = {
      kind: 'pan',
      sectorIdx: activeSectorIdx.value,
      startX: pt.x,
      startY: pt.y,
      startPanX: viewPan.value.x,
      startPanY: viewPan.value.y,
      moved: false,
      stepped: false,
      snapshots: [],
    }
    isDragging.value = true
    return
  }

  if (e.button !== 0) return
  const hit = sectorAtPoint(pt.x, pt.y)
  if (hit.sector === null) return

  const k = hit.sector
  if (hit.badge !== null) {
    activeSectorIdx.value = k
    linkAll.value = false
    emit('select-frame', k)
    scheduleDraw()
    return
  }

  activeSectorIdx.value = k
  if (!linkAll.value) {
    emit('select-frame', k)
  }

  const targets = linkAll.value ? frames.value : [frames.value[k]]
  canvas.setPointerCapture(e.pointerId)
  drag = {
    kind: 'frame',
    sectorIdx: k,
    startX: pt.x,
    startY: pt.y,
    startPanX: viewPan.value.x,
    startPanY: viewPan.value.y,
    moved: false,
    stepped: false,
    snapshots: targets.map((layer) => ({
      layer,
      x: Number.isFinite(layer.x) ? layer.x : 0,
      y: Number.isFinite(layer.y) ? layer.y : 0,
    })),
  }
  isDragging.value = true
  scheduleDraw()
}

function onPointerMove(e: PointerEvent) {
  const pt = pointerLocal(e)
  if (!drag) {
    const hit = sectorAtPoint(pt.x, pt.y)
    if (hoveredIdx.value !== hit.sector) {
      hoveredIdx.value = hit.sector
      scheduleDraw()
    }
    return
  }

  const dsx = pt.x - drag.startX
  const dsy = pt.y - drag.startY
  if (!drag.moved && Math.hypot(dsx, dsy) > 1.5) {
    drag.moved = true
  }

  if (drag.kind === 'pan') {
    viewPan.value = { x: drag.startPanX + dsx, y: drag.startPanY + dsy }
    scheduleDraw()
    return
  }

  if (!drag.moved) return
  if (!drag.stepped) {
    drag.stepped = true
    emit('step')
  }

  const g = geom.value
  const v = getCanvasView()
  const phi = g.sectorPhis[drag.sectorIdx] ?? g.basePhi
  let localDx = (Math.cos(phi) * dsx + Math.sin(phi) * dsy) / Math.max(1, v.acrossPx)
  const localDy = (-Math.sin(phi) * dsx + Math.cos(phi) * dsy) / Math.max(1, v.acrossPx)
  if (lockX.value || e.shiftKey) {
    localDx = 0
  }

  for (const snap of drag.snapshots) {
    const m = frameMetrics(snap.layer, g)
    if (!lockX.value && !e.shiftKey) {
      snap.layer.x = clampCoord(snap.x + localDx, m.limX)
    }
    snap.layer.y = clampCoord(snap.y + localDy, m.limY)
  }
  scheduleDraw()
}

function onPointerUp(e: PointerEvent) {
  const canvas = canvasRef.value
  if (canvas && canvas.hasPointerCapture(e.pointerId)) {
    canvas.releasePointerCapture(e.pointerId)
  }
  drag = null
  isDragging.value = false
  scheduleDraw()
}

function onPointerLeave() {
  if (!drag && hoveredIdx.value !== null) {
    hoveredIdx.value = null
    scheduleDraw()
  }
}

function beginWheelStep() {
  if (!wheelStepActive) {
    wheelStepActive = true
    emit('step')
  }
  window.clearTimeout(wheelStepTimer)
  wheelStepTimer = window.setTimeout(() => {
    wheelStepActive = false
  }, 400)
}

function wrapDeg(d: number): number {
  let v = ((d + 180) % 360 + 360) % 360 - 180
  if (v <= -180) v += 360
  return Math.round(v * 10) / 10
}

function onWheel(e: WheelEvent) {
  const targets = targetFrames()
  if (e.ctrlKey || e.metaKey) {
    beginWheelStep()
    const factor = e.deltaY < 0 ? 1.05 : 1 / 1.05
    for (const f of targets) {
      const cur = Number.isFinite(f.size) && f.size > 0 ? f.size : 1
      f.size = Math.round(Math.max(0.05, Math.min(3.0, cur * factor)) * 1000) / 1000
    }
    scheduleDraw()
    return
  }
  if (e.altKey) {
    beginWheelStep()
    const delta = e.deltaY < 0 ? 1 : -1
    for (const f of targets) {
      f.rotationDeg = wrapDeg((f.rotationDeg || 0) + delta)
    }
    scheduleDraw()
    return
  }
  const factor = e.deltaY < 0 ? 1.1 : 1 / 1.1
  viewZoom.value = Math.max(0.5, Math.min(4.0, viewZoom.value * factor))
  scheduleDraw()
}

function targetFrames(): Layer[] {
  const list = frames.value
  if (linkAll.value) return list
  const k = Math.max(0, Math.min(list.length - 1, activeSectorIdx.value))
  return [list[k]]
}

function setLinkMode(link: boolean) {
  linkAll.value = link
  if (link) {
    emit('select-frame', null)
  } else {
    const k = Math.max(0, Math.min(frames.value.length - 1, activeSectorIdx.value))
    activeSectorIdx.value = k
    emit('select-frame', k)
  }
  scheduleDraw()
}

function centerX() {
  emit('step')
  for (const f of targetFrames()) f.x = 0
  scheduleDraw()
}

function resetFill() {
  emit('step')
  for (const f of targetFrames()) {
    f.x = 0
    f.y = 0
    f.size = 1.0
    f.rotationDeg = 0
  }
  scheduleDraw()
}

function fitView() {
  viewZoom.value = 1
  viewPan.value = { x: 0, y: 0 }
  scheduleDraw()
}

const activeLayer = computed(() => {
  const list = frames.value
  const k = Math.max(0, Math.min(list.length - 1, activeSectorIdx.value))
  return list[k]
})

const readoutText = computed(() => {
  const l = activeLayer.value
  const prefix = linkAll.value
    ? isZh.value
      ? `联动 ${frames.value.length} 帧`
      : `Linked ${frames.value.length}`
    : isZh.value
      ? `扇区 #${Math.min(frames.value.length, activeSectorIdx.value + 1)}`
      : `Sector #${Math.min(frames.value.length, activeSectorIdx.value + 1)}`
  const xPct = `${(l.x * 100 >= 0 ? '+' : '')}${(l.x * 100).toFixed(1)}%`
  const yPct = `${(l.y * 100 >= 0 ? '+' : '')}${(l.y * 100).toFixed(1)}%`
  const sizePct = `${Math.round((l.size || 1) * 100)}%`
  const rotDeg = `${(l.rotationDeg || 0).toFixed(1)}°`
  return `${prefix} · X ${xPct} · Y ${yPct} · ${sizePct} · ${rotDeg}`
})

const gestureHint = computed(() =>
  isZh.value
    ? '拖动移位 · Shift 临时锁 X · Ctrl+滚轮缩放 · Alt+滚轮旋转 · 滚轮视图缩放 · 右/中键平移'
    : 'Drag to move · Shift lock X · Ctrl+Wheel scale · Alt+Wheel rotate · Wheel zoom · Right/Mid pan',
)

const badgeTitle = computed(() =>
  isZh.value
    ? props.spec.titleZh || props.spec.title || '圆盘扇区俯视展开'
    : props.spec.title || props.spec.titleZh || 'Top-down sector layout',
)

watch(
  () => props.selectedFrame,
  (next, prev) => {
    if (next !== null) {
      activeSectorIdx.value = Math.max(0, Math.min(frames.value.length - 1, next))
      linkAll.value = false
    } else if (prev !== null) {
      linkAll.value = true
    }
    scheduleDraw()
  },
)

watch(
  [
    () => props.image,
    () => props.position.phiDeg,
    offsetDeg,
    () => props.innerRadiusMm,
    () => props.outerRadiusMm,
    () => props.dataOuterMm,
    () => props.lampMm,
    () => props.panelOpen,
    () => props.thumbnails,
    () => lockX.value,
    () => linkAll.value,
    () => frames.value.map((f) => `${f.path}:${f.x}:${f.y}:${f.size}:${f.stretchX}:${f.stretchY}:${f.rotationDeg}:${f.brightness}:${f.contrast}:${f.invert}`).join('|'),
  ],
  () => scheduleDraw(),
  { deep: false },
)

onMounted(() => {
  const el = rootRef.value
  if (el) {
    const rect = el.getBoundingClientRect()
    canvasSize.value = { width: Math.max(1, rect.width), height: Math.max(1, rect.height) }
    resizeObs = new ResizeObserver((entries) => {
      const r = entries[0]?.contentRect
      if (!r) return
      canvasSize.value = { width: Math.max(1, r.width), height: Math.max(1, r.height) }
      scheduleDraw()
    })
    resizeObs.observe(el)
  }
  scheduleDraw()
})

onBeforeUnmount(() => {
  resizeObs?.disconnect()
  if (rafId) window.cancelAnimationFrame(rafId)
  window.clearTimeout(wheelStepTimer)
})
</script>

<template>
  <div ref="rootRef" class="plugin-viewport-editor" @contextmenu.prevent>
    <canvas
      ref="canvasRef"
      class="ve-canvas"
      :class="{ dragging: isDragging, clickable: hoveredIdx !== null }"
      @pointerdown="onPointerDown"
      @pointermove="onPointerMove"
      @pointerup="onPointerUp"
      @pointercancel="onPointerUp"
      @pointerleave="onPointerLeave"
      @wheel.prevent="onWheel"
    />

    <div class="ve-top-badge small">
      <UiIcon :path="mdiAxisArrow" :size="14" />
      <span>{{ badgeTitle }}</span>
    </div>

    <div class="ve-toolbar-wrap" :style="{ right: panelOpen ? '296px' : '0px' }">
      <div class="ve-toolbar">
        <div v-if="allowLinkAll" class="ve-seg" role="radiogroup">
          <button
            type="button"
            role="radio"
            :aria-checked="!linkAll"
            :class="{ on: !linkAll }"
            @click="setLinkMode(false)"
          >{{ isZh ? '单张微调' : 'Single' }}</button>
          <button
            type="button"
            role="radio"
            :aria-checked="linkAll"
            :class="{ on: linkAll }"
            @click="setLinkMode(true)"
          >{{ isZh ? '联动全部' : 'Link all' }}</button>
        </div>

        <button
          v-if="allowLockX"
          type="button"
          class="ve-chip"
          :class="{ on: lockX }"
          @click="lockX = !lockX"
        >
          <svg class="lock-svg" viewBox="0 0 24 24" aria-hidden="true">
            <path
              v-if="lockX"
              fill="currentColor"
              d="M12 1a5 5 0 0 0-5 5v3H6a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-9a2 2 0 0 0-2-2h-1V6a5 5 0 0 0-5-5m0 2a3 3 0 0 1 3 3v3H9V6a3 3 0 0 1 3-3m0 10a2 2 0 0 1 1 3.73V18a1 1 0 1 1-2 0v-1.27A2 2 0 0 1 12 13"
            />
            <path
              v-else
              fill="currentColor"
              d="M12 1a5 5 0 0 0-5 5h2a3 3 0 1 1 6 0v3H6a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-9a2 2 0 0 0-2-2h-1V6a5 5 0 0 0-5-5m0 12a2 2 0 0 1 1 3.73V18a1 1 0 1 1-2 0v-1.27A2 2 0 0 1 12 13"
            />
          </svg>
          <span>{{ isZh ? '锁定 X 轴（仅调 Y）' : 'Lock X (Y only)' }}</span>
        </button>

        <span class="ve-sep" />

        <UiButton variant="ghost" :icon="mdiCrosshairsGps" @click="centerX">
          {{ isZh ? 'X 归中' : 'Center X' }}
        </UiButton>
        <UiButton variant="ghost" :icon="mdiRestore" @click="resetFill">
          {{ isZh ? '满铺重置' : 'Reset fill' }}
        </UiButton>
        <UiButton variant="ghost" :icon="mdiImageFilterCenterFocus" @click="fitView">
          {{ isZh ? '适配视图' : 'Fit view' }}
        </UiButton>
        <UiButton variant="ghost" :icon="mdiCubeOutline" @click="emit('bypass')">
          {{ isZh ? '3D 视角' : '3D view' }}
        </UiButton>
      </div>
      <div class="ve-meta small muted">
        <span class="mono">{{ readoutText }}</span>
        <span class="ve-meta-hint">{{ gestureHint }}</span>
      </div>
    </div>
  </div>
</template>

<style scoped>
.plugin-viewport-editor {
  position: absolute;
  inset: 0;
  overflow: hidden;
  user-select: none;
  background: radial-gradient(circle at 50% 48%, rgba(124, 58, 237, 0.04), transparent 62%);
}
.ve-canvas {
  display: block;
  width: 100%;
  height: 100%;
  cursor: grab;
  touch-action: none;
}
.ve-canvas.clickable {
  cursor: move;
}
.ve-canvas.dragging {
  cursor: grabbing;
}
.ve-top-badge {
  position: absolute;
  top: calc(var(--oc-space-md) + var(--bar, 32px) + 10px);
  left: var(--oc-space-lg);
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  border-radius: var(--oc-radius-pill);
  background: var(--oc-bg-glass);
  box-shadow: var(--oc-glass-edge);
  backdrop-filter: blur(var(--oc-glass-blur));
  color: var(--oc-fg-default);
  pointer-events: none;
}
.ve-toolbar-wrap {
  position: absolute;
  left: 0;
  bottom: var(--oc-space-sm);
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 4px;
  padding-inline: var(--oc-space-md);
  pointer-events: none;
}
.ve-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: center;
  gap: 6px;
  padding: 6px 8px;
  border-radius: var(--oc-radius-surface);
  background: var(--oc-bg-glass);
  box-shadow: var(--oc-glass-edge);
  backdrop-filter: blur(var(--oc-glass-blur));
  pointer-events: auto;
  max-width: 100%;
}
.ve-toolbar :deep(.btn) {
  height: 28px;
  padding-inline: 8px;
  font-size: 12px;
}
.ve-seg {
  display: inline-flex;
  padding: 2px;
  border-radius: var(--oc-radius-sm);
  background: var(--oc-bg-subtle);
  gap: 2px;
}
.ve-seg button {
  height: 24px;
  padding: 0 9px;
  border: 0;
  border-radius: calc(var(--oc-radius-sm) - 2px);
  background: transparent;
  color: var(--oc-fg-muted);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
}
.ve-seg button.on {
  background: var(--oc-bg-default);
  color: var(--oc-fg-default);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.12);
}
.ve-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 10px;
  border: 1px solid var(--oc-border-muted);
  border-radius: var(--oc-radius-sm);
  background: transparent;
  color: var(--oc-fg-default);
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
}
.ve-chip.on {
  border-color: var(--oc-accent);
  background: rgba(124, 58, 237, 0.14);
  color: var(--oc-accent);
}
.lock-svg {
  width: 14px;
  height: 14px;
  flex: none;
}
.ve-sep {
  width: 1px;
  height: 18px;
  background: var(--oc-border-muted);
}
.ve-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: center;
  gap: 8px 14px;
  padding: 2px 10px;
  border-radius: var(--oc-radius-pill);
  background: var(--oc-bg-glass);
  box-shadow: var(--oc-glass-edge);
  backdrop-filter: blur(var(--oc-glass-blur));
  max-width: 100%;
  text-align: center;
}
.ve-meta-hint {
  opacity: 0.85;
}
</style>
