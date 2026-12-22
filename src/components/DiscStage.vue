<template>
  <canvas ref="canvas" class="disc-stage" aria-hidden="true" />
  <!-- The magnifier that aims at the stamped code while the code field is in use. -->
  <div ref="lens" class="lens" aria-hidden="true"><canvas ref="lensCanvas" /></div>
</template>

<script setup lang="ts">
// The one disc in the app. It sits under every page; each page only says where it wants
// the disc to be, and the disc travels there.
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { CARVE_FIT, lookOf } from '../discLook'
import { createDiscRenderer, MAX_LAYERS, NO_ART, type ArtPlacement, type DiscState } from '../discRenderer'
import { isCd } from '../etaModel'
import { physicalOuterMm, physicalOuterOfSize } from '../holo/constants'
import { layerExtent } from '../layers'
import { ringBand } from '../ringMap'
import { useComposition } from '../stores/composition'
import { useProcess } from '../stores/process'
import { useStudio } from '../stores/studio'
import { scheme } from '../theme'
import { backdropUniform, hexToRgb, poseTuner, rgbToHex, tunable, type PoseTune } from '../discPose'

interface Pose {
  x: number
  y: number
  scale: number
  tiltX: number
  tiltY: number
  dim: number
  fx: number
  /** How far the pointer may lean the disc, in radians. */
  lean: number
  spin: number
}

const POSE_RATE = 3.6
const LOOK_RATE = 2.6
/** Disc diameter changes smoothly instead of snapping when the preview swaps 8/12 cm. */
const SIZE_RATE = 3.0
const ART_RATE = 5
const SPIN_RATE = 2
/** The lens answers a click at once; the disc's own glides stay slow. */
const LENS_RATE = 14
const IDLE_SPIN = 0.09
const BURN_SPIN = 1.6
/** Travelling across the window rolls the disc, like something with mass. */
const ROLL_PER_UNIT = 0.9
/** On the carve page the disc follows pan and zoom at once after arriving, so the
 *  handles drawn over it stay on the picture. */
const CARVE_SETTLE_MS = 700
/** A blank disc on the carve page keeps a hint of light; a loaded image gets none. */
const CARVE_FX = 0.25

const s = useStudio()
const process = useProcess()
const comp = useComposition()
const canvas = ref<HTMLCanvasElement | null>(null)
const look = computed(() => lookOf(s.discPreview ?? s.preset))
const discGeo = computed(() => {
  if (s.view === 'process' && process.request?.picture?.halfMm) {
    const outer = physicalOuterMm(process.request.picture.halfMm)
    return { discOuterMm: outer, dataOuterMm: s.preset && physicalOuterMm(s.preset.outerRadiusMm) === outer ? s.preset.outerRadiusMm : outer - 1.5 }
  }
  if (s.view === 'calibrate' && s.drive?.totalSectors && !isCd(s.drive)) {
    const outer = s.drive.totalSectors < 1_000_000 ? 40 : 60
    return { discOuterMm: outer, dataOuterMm: outer - 1.5 }
  }
  const active = s.discPreview ?? s.preset
  const dataOut = active && 'outerRadiusMm' in active && typeof active.outerRadiusMm === 'number' ? active.outerRadiusMm : undefined
  const outer = active && 'size' in active && (active.size === 8 || active.size === 12) ? physicalOuterOfSize(active.size) : physicalOuterMm(dataOut)
  return { discOuterMm: outer, dataOuterMm: dataOut ?? outer - 1.5 }
})

const state: DiscState = {
  x: 0, y: 0, scale: 1, dim: 1, fx: 1, tiltX: -0.42, tiltY: -0.52, pointerX: 0.3, pointerY: 0.5, spin: 0, time: 0,
  dye: [...look.value.dye], pitch: look.value.pitch, seed: look.value.seed, etchMix: 0, artMix: 0, art: NO_ART, codeLight: 0,
  discOuterMm: discGeo.value.discOuterMm, dataOuterMm: discGeo.value.dataOuterMm,
}
let spinSpeed = IDLE_SPIN
let leanX = 0
let leanY = 0
let target: { x: number; y: number } | null = null
let renderer: ReturnType<typeof createDiscRenderer> = null
let frame = 0
let observer: ResizeObserver | null = null
let last = 0
let reduced = false
let fading = false
let lensMix = 0
const lens = ref<HTMLElement | null>(null)
const lensCanvas = ref<HTMLCanvasElement | null>(null)
let lensRenderer: ReturnType<typeof createDiscRenderer> = null
/** Lens diameter on screen, and how much of the ring's width it frames. */
const LENS_PX = 200
/** How much the tilt squashes the stamped ring. */
const RING_SQUASH = 0.82
/** Where on the ring the lens aims (radians, from the right, screen y down): towards the form. */
const LENS_AIM = 3.75
/** Half the width of disc the lens frames, as a share of the drawn radius: about 2.5x. */
const LENS_FRAME = 0.12
const lensWanted = () => s.view === 'models' && (s.codeFocus || !!s.discPreview)

/** Re-renders the stamped ring up close in the lens, so the text stays sharp. */
function updateLens() {
  const el = lens.value
  const src = canvas.value
  if (!el || !src) return
  el.style.opacity = String(lensMix)
  el.style.visibility = lensMix > 0.01 ? 'visible' : 'hidden'
  if (lensMix <= 0.01 || !lensRenderer) return
  const box = src.getBoundingClientRect()
  const unit = box.height / 2
  const radius = state.scale * unit
  const ringText = 20.6 / (state.discOuterMm ?? 60)
  const cx = box.width / 2 + state.x * unit + Math.cos(LENS_AIM) * ringText * radius
  const cy = box.height / 2 - state.y * unit + Math.sin(LENS_AIM) * ringText * radius * RING_SQUASH
  el.style.transform = `translate(${cx - LENS_PX / 2}px, ${cy - LENS_PX / 2}px) scale(${0.85 + 0.15 * lensMix})`
  lensRenderer.draw({ ...state, etchMix: 0, window: [(cx - box.width / 2) / unit, -(cy - box.height / 2) / unit, (LENS_FRAME * radius) / unit] })
}

/** The layers the disc has pictures for, bottom first: the order setArt was given. */
const shownLayers = computed(() => comp.layers.filter((l) => comp.fields.has(l.path)).slice(0, MAX_LAYERS))

/** The carve settings as the carver reads them, so the disc can follow every change at once. */
function placement(): ArtPlacement {
  const p = s.preset
  if (!p) return NO_ART
  // A burn writes from the hub outwards at an even density, so written area tracks progress.
  const burning = growing()
  const [ri, ro] = [p.innerRadiusMm, p.outerRadiusMm]
  const revealMm = burning ? (process.written > 0 ? Math.sqrt(ri * ri + process.written * (ro * ro - ri * ri)) : 0) : 100
  // Tone::from_duty in carver.rs.
  const duty = Math.min(0.85, Math.max(0.5, s.config.maxDarkDutyCycle))
  return {
    innerMm: p.innerRadiusMm,
    outerMm: p.outerRadiusMm,
    floor: s.config.servoSafeDither ? Math.round(255 * (1 - duty)) / 255 : 0,
    layers: shownLayers.value.map((l) => {
      const [width, height] = layerExtent(l)
      return { x: l.x, y: l.y, width, height, rotationRad: (l.rotationDeg * Math.PI) / 180, contrast: l.contrast, brightness: l.brightness, invert: l.invert, pixelated: !!l.pixelated, pixelsW: l.width, pixelsH: l.height, repeat: l.repeat ? Math.min(1, Math.max(0.1, l.repeatDensity / 100)) : 0, repeatAngleRad: (l.repeatAngle * Math.PI) / 180, repeatStagger: Math.min(1, Math.max(0, l.repeatStagger / 100)), ring: !!l.ring, ringBand: ringBand(l, (width || 1) / (height || 1)) }
    }),
    turn: burning ? state.spin - spinAtBurn : 0,
    revealMm,
  }
}

/** The burn page is writing this composition, so it shows on the spinning disc. */
const revealing = () => s.view === 'process' && !!process.request?.reveal
/** Either grows on the disc from the hub as the burn writes it, turning with the disc. */
const growing = () => revealing() || (s.view === 'process' && !!process.request?.picture)
let spinAtBurn = 0
watch(growing, (on) => on && (spinAtBurn = state.spin))

const showPicture = () => renderer?.setPicture(process.request?.picture?.image ?? null, process.request?.picture?.halfMm ?? 0)
watch(() => process.request?.picture, () => {
  showPicture()
  snap()
})

let carveSince = 0
watch(() => s.view, (v) => v === 'carve' && (carveSince = performance.now()))
watch(() => s.view, () => (poseTuner.tune = null))
const hasArt = computed(() => shownLayers.value.length > 0)

function carvePose(fallback: Pose): Pose {
  const box = canvas.value!.getBoundingClientRect()
  const area = document.querySelector('[data-disc-area]')?.getBoundingClientRect()
  if (!area?.width) return fallback
  const unit = box.height / 2
  return {
    x: (area.left + area.width / 2 - box.left - box.width / 2) / unit + s.discPan.x / unit,
    y: (box.top + box.height / 2 - area.top - area.height / 2) / unit - s.discPan.y / unit,
    scale: (Math.min(area.width, area.height) / 2 / unit) * CARVE_FIT * s.discZoom,
    tiltX: 0,
    tiltY: 0,
    dim: 1,
    fx: hasArt.value ? 0 : CARVE_FX,
    lean: hasArt.value ? 0 : 0.05,
    spin: 0,
  }
}

function poseFor(aspect: number): Pose {
  const hero: Pose = { x: aspect * 0.62, y: 0.02, scale: 1, tiltX: -0.42, tiltY: -0.52, dim: 1, fx: 1, lean: 0.2, spin: IDLE_SPIN }
  switch (s.view) {
    case 'calibrate':
      // Lying low in the middle, seen steeply from above, under the page's few controls.
      return { x: 0, y: -0.95, scale: 1.25, tiltX: -1.15, tiltY: 0, dim: 0.62, fx: 1, lean: 0.1, spin: IDLE_SPIN }
    case 'models':
      // Typing a code turns the disc to face the reader, moved to the middle and enlarged
      // so the stamped ring is what the field is about.
      // The disc stays put; a magnifier does the pointing (see updateLens).
      return { x: aspect * 0.72, y: -0.05, scale: 1.05, tiltX: -0.6, tiltY: -0.3, dim: 0.62, fx: 1, lean: 0.14, spin: IDLE_SPIN }
    case 'carve':
      return carvePose(hero)
    case 'holo':
    case 'settings':
      // The editor draws its own disc and settings is a plain page: this one rolls out of the window.
      return { ...hero, x: aspect + 1.6, lean: 0 }
    case 'process':
      return { ...hero, spin: process.status === 'running' ? BURN_SPIN : IDLE_SPIN }
    default:
      return hero
  }
}

function aim(e: PointerEvent) {
  const box = canvas.value!.getBoundingClientRect()
  target = { x: ((e.clientX - box.left) / box.width) * 2 - 1, y: 1 - ((e.clientY - box.top) / box.height) * 2 }
}
const release = () => (target = null)

/** A pose with what the tuner can also set: pointer response and the face's colouring. */
interface Tuned extends Pose {
  follow: number
  sway: number
  /** Replaces the disc's own pitch and, by dyeMix, its dye; null leaves them be. */
  pitch: number | null
  dye: [number, number, number] | null
  dyeMix: number
}

/** The page's pose, with a saved one in its place, and the tuner's live values over both
 *  while it is open. */
function tunedPose(aspect: number): Tuned {
  const pose = poseFor(aspect)
  const plain: Tuned = { ...pose, follow: POSE_RATE, sway: 1, pitch: null, dye: null, dyeMix: 0 }
  if (!tunable(s.view)) return plain
  const p = poseTuner.open ? poseTuner.tune ?? startTuning(pose, aspect) : poseTuner.saved[s.view]
  if (!p) return plain
  const { xShare, dyeColor, spin, ...rest } = p
  // A running burn keeps its fast turn: that is what says the laser is at work.
  return { ...pose, ...rest, x: xShare * aspect, spin: pose.spin === BURN_SPIN ? pose.spin : spin, dye: hexToRgb(dyeColor) }
}

/** The sliders start from what the page shows now. */
function startTuning(pose: Pose, aspect: number): PoseTune {
  const own = poseTuner.saved[s.view] ?? {
    xShare: pose.x / aspect, y: pose.y, scale: pose.scale, tiltX: pose.tiltX, tiltY: pose.tiltY,
    lean: pose.lean, follow: POSE_RATE, sway: 1, dim: pose.dim, fx: pose.fx, spin: pose.spin,
    pitch: look.value.pitch, dyeColor: rgbToHex(look.value.dye), dyeMix: 0,
  }
  poseTuner.base = { ...own }
  poseTuner.tune = { ...own }
  return poseTuner.tune
}

function advance(now: number, dt: number) {
  const box = canvas.value!.getBoundingClientRect()
  const pose = tunedPose(box.width / Math.max(box.height, 1))
  // Frame-rate independent, so the glide feels the same on any display.
  const settled = s.view === 'carve' && now - carveSince > CARVE_SETTLE_MS
  const k = 1 - Math.exp(-dt * POSE_RATE)
  const kPlace = settled ? 1 : k
  const kLook = 1 - Math.exp(-dt * LOOK_RATE)
  const kSize = 1 - Math.exp(-dt * SIZE_RATE)
  const kArt = 1 - Math.exp(-dt * ART_RATE)
  const kSpin = 1 - Math.exp(-dt * SPIN_RATE)

  const dx = (pose.x - state.x) * kPlace
  const dy = (pose.y - state.y) * kPlace
  state.x += dx
  state.y += dy
  state.scale += (pose.scale - state.scale) * kPlace
  state.dim += (pose.dim - state.dim) * k
  state.fx += (pose.fx - state.fx) * k

  const kFollow = 1 - Math.exp(-dt * pose.follow)
  const t = target ?? { x: (0.3 + 0.35 * Math.sin(now / 5200)) * pose.sway, y: 0.5 * Math.cos(now / 4100) * pose.sway }
  leanX += (-t.y * pose.lean - leanX) * kFollow
  leanY += (t.x * pose.lean - leanY) * kFollow
  state.tiltX += (pose.tiltX + leanX - state.tiltX) * kFollow
  state.tiltY += (pose.tiltY + leanY - state.tiltY) * kFollow
  state.pointerX += (t.x - state.pointerX) * kFollow
  state.pointerY += (t.y - state.pointerY) * kFollow

  spinSpeed += (pose.spin - spinSpeed) * kSpin
  state.spin += spinSpeed * dt + Math.hypot(dx, dy) * ROLL_PER_UNIT
  state.time = now / 1000

  const l = look.value
  const dye = pose.dye ? l.dye.map((v, i) => v + (pose.dye![i] - v) * pose.dyeMix) : l.dye
  state.dye = state.dye.map((v, i) => v + (dye[i] - v) * kLook) as DiscState['dye']
  state.pitch += ((pose.pitch ?? l.pitch) - state.pitch) * kLook
  state.seed += (l.seed - state.seed) * kLook
  state.back = backdropUniform(poseTuner.backdrop[scheme.value])
  const geo = discGeo.value
  state.discOuterMm = (state.discOuterMm ?? geo.discOuterMm) + (geo.discOuterMm - (state.discOuterMm ?? geo.discOuterMm)) * kSize
  state.dataOuterMm = (state.dataOuterMm ?? geo.dataOuterMm) + (geo.dataOuterMm - (state.dataOuterMm ?? geo.dataOuterMm)) * kSize
  state.art = placement()
  state.artMix += ((hasArt.value && (s.view === 'carve' || revealing()) ? 1 : 0) - state.artMix) * kArt
  lensMix += ((lensWanted() ? 1 : 0) - lensMix) * (1 - Math.exp(-dt * LENS_RATE))
  if (fading) {
    state.etchMix += (1 - state.etchMix) * kLook
    if (state.etchMix > 0.995) {
      renderer?.swapEtch()
      state.etchMix = 0
      fading = false
    }
  }
}

function step(now: number) {
  const dt = Math.min((now - last) / 1000, 0.05)
  last = now
  advance(now, dt)
  renderer?.draw(state)
  updateLens()
  frame = requestAnimationFrame(step)
}

/** With reduced motion the disc jumps to its place instead of gliding. */
function snap() {
  if (!reduced) return
  advance(performance.now(), 10)
  renderer?.draw(state)
  updateLens()
}

// A still disc is drawn again when the room turns light or dark.
watch(scheme, snap)
watch(() => poseTuner.backdrop, snap, { deep: true })

watch(() => look.value.code, (code) => {
  if (fading) {
    renderer?.swapEtch()
    state.etchMix = 0
  }
  renderer?.setEtch(code, false)
  lensRenderer?.setEtch(code, true)
  fading = true
  snap()
})

watch(() => shownLayers.value.map((l) => l.path).join('\n') + comp.fields.size, () => {
  renderer?.setArt(shownLayers.value.map((l) => comp.fields.get(l.path)!))
  snap()
})

watch(() => [s.view, s.codeFocus, s.discPreview, s.discZoom, s.discPan.x, s.discPan.y, look.value, placement()], snap, { deep: true })

onMounted(() => {
  renderer = createDiscRenderer(canvas.value!)
  s.discRendered = !!renderer
  if (!renderer) return
  reduced = matchMedia('(prefers-reduced-motion: reduce)').matches
  renderer.setEtch(look.value.code, true)
  showPicture()
  lensRenderer = createDiscRenderer(lensCanvas.value!)
  lensRenderer?.resize()
  lensRenderer?.setEtch(look.value.code, true)
  const host = canvas.value!.parentElement!
  host.addEventListener('pointermove', aim)
  host.addEventListener('pointerleave', release)
  observer = new ResizeObserver(() => {
    renderer?.resize()
    lensRenderer?.resize()
    renderer?.draw(state)
  })
  observer.observe(canvas.value!)
  renderer.resize()
  const box = canvas.value!.getBoundingClientRect()
  const { x, y, scale, tiltX, tiltY, dim, fx } = tunedPose(box.width / Math.max(box.height, 1))
  Object.assign(state, { x, y, scale, tiltX, tiltY, dim, fx, back: backdropUniform(poseTuner.backdrop[scheme.value]) })
  renderer.draw(state)
  last = performance.now()
  if (reduced) return
  frame = requestAnimationFrame(step)
})
onBeforeUnmount(() => {
  cancelAnimationFrame(frame)
  observer?.disconnect()
  const host = canvas.value?.parentElement
  host?.removeEventListener('pointermove', aim)
  host?.removeEventListener('pointerleave', release)
  renderer?.dispose()
  lensRenderer?.dispose()
})
</script>

<style scoped>
.disc-stage { position: absolute; inset: 0; width: 100%; height: 100%; }
.lens { position: absolute; left: 0; top: 0; width: 200px; height: 200px; opacity: 0; visibility: hidden; pointer-events: none; will-change: transform; }
.lens canvas { position: relative; width: 100%; height: 100%; display: block; border-radius: 50%; border: 3px solid var(--oc-lens-rim); box-shadow: var(--oc-lens-shadow); background: var(--oc-lens-glass); box-sizing: border-box; }
/* A glow that runs round the rim: a blurred band of the accent colours, turning slowly. */
.lens::before { content: ''; position: absolute; inset: -9px; border-radius: 50%; background: conic-gradient(transparent, var(--oc-accent) 15%, var(--oc-glow-blue) 35%, var(--oc-glow-teal) 50%, var(--oc-accent) 65%, transparent 85%); filter: blur(7px); opacity: 1; animation: lens-flow 3.2s linear infinite; }
@keyframes lens-flow { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .lens::before { animation: none; } }
/* The handle, running down and to the right from the rim. */
.lens::after { content: ''; position: absolute; left: 50%; top: 50%; width: 76px; height: 11px; margin: -5px 0 0 -2px; border-radius: 6px; background: var(--oc-lens-handle); transform-origin: 0 50%; transform: rotate(45deg) translateX(100px); box-shadow: var(--oc-lens-handle-shadow); }
</style>
