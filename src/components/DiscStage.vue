<template>
  <canvas ref="canvas" class="disc-stage" aria-hidden="true" />
  <!-- The magnifier that aims at the stamped code while the code field is in use. -->
  <div ref="lens" data-tutorial="models.loupe" class="lens" aria-hidden="true"><canvas ref="lensCanvas" /></div>
</template>

<script setup lang="ts">
// The one disc in the app. It sits under every page; each page only says where it wants
// the disc to be, and the disc travels there.
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { lookOf } from '../discLook'
import { createDiscRenderer, type DiscState } from '../discRenderer'
import { isCd } from '../etaModel'
import { physicalOuterMm, physicalOuterOfSize } from '../holo/constants'
import { useProcess } from '../stores/process'
import { useStudio } from '../stores/studio'
import { scheme } from '../theme'
import { backdropUniform, hexToRgb, poseTuner, rgbToHex, type PoseTune } from '../discPose'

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
const SPIN_RATE = 2
/** The lens answers a click at once; the disc's own glides stay slow. */
const LENS_RATE = 14
const IDLE_SPIN = 0.09
const BURN_SPIN = 1.6
/** Travelling across the window rolls the disc, like something with mass. */
const ROLL_PER_UNIT = 0.9
const s = useStudio()
const process = useProcess()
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
  dye: [...look.value.dye], pitch: look.value.pitch, seed: look.value.seed, etchMix: 0, turnSinceBurn: 0, writtenMm: 0, codeLight: 0,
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

/** The design grows on the disc from the hub as the burn writes it, turning with the disc. */
const growing = () => s.view === 'process' && !!process.request?.picture
let spinAtBurn = 0
watch(growing, (on) => on && (spinAtBurn = state.spin))
/** How far out the design shows, mm: on the burn page as far as is written, at an even density, so
 *  written area tracks progress; anywhere else, all of it. */
function writtenMm() {
  const p = s.preset
  if (!growing() || !p) return 100
  if (process.written <= 0) return 0
  const [ri, ro] = [p.innerRadiusMm, p.outerRadiusMm]
  return Math.sqrt(ri * ri + process.written * (ro * ro - ri * ri))
}

const showPicture = () => renderer?.setPicture(process.request?.picture?.image ?? null, process.request?.picture?.halfMm ?? 0)
watch(() => process.request?.picture, () => {
  showPicture()
  snap()
})

watch(() => s.view, () => (poseTuner.tune = null))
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
  const k = 1 - Math.exp(-dt * POSE_RATE)
  const kLook = 1 - Math.exp(-dt * LOOK_RATE)
  const kSize = 1 - Math.exp(-dt * SIZE_RATE)
  const kSpin = 1 - Math.exp(-dt * SPIN_RATE)

  const dx = (pose.x - state.x) * k
  const dy = (pose.y - state.y) * k
  state.x += dx
  state.y += dy
  state.scale += (pose.scale - state.scale) * k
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
  state.turnSinceBurn = growing() ? state.spin - spinAtBurn : 0
  state.writtenMm = writtenMm()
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

watch(() => [s.view, s.codeFocus, s.discPreview, look.value, writtenMm()], snap, { deep: true })

onMounted(() => {
  renderer = createDiscRenderer(canvas.value!)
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
