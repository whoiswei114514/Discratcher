<template>
  <div ref="host" class="preview" :class="{ dragging }" @pointerdown="down" @pointermove="move" @pointerup="up" @pointercancel="up" @pointerleave="leave" @wheel.prevent="wheel">
    <!-- Nothing solved, nothing seen: the canvas keeps the last disc drawn on it. -->
    <canvas v-show="weights" ref="canvas" />
    <div v-if="error" class="notice warn fallback">{{ error }}</div>
  </div>
</template>

<script setup lang="ts">
// The solved disc as it would be seen (holo/simulatedDisc), turned and tilted by hand.
import { Camera, PerspectiveCamera, Quaternion, Scene, Vector2, Vector3, WebGLRenderer } from 'three'
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { DEFAULT_TRANSFORM_TILT_DEG, lampTiltAxisScene, transformTiltDeg, type Vec3 } from '../holo/constants'
import type { HoloMode } from '../holo/scene'
import { createSimulatedDisc, type SimulatedDisc } from '../holo/simulatedDisc'
import { t } from '../i18n'

const props = withDefaults(defineProps<{
  active: boolean
  weights: ArrayBuffer | null
  tables: ArrayBuffer | null
  innerRadiusMm: number
  outerRadiusMm: number
  lampMm: Vec3
  distanceMm: number
  eyeOffsetMm?: [number, number]
  mode?: HoloMode
  /** How far the disc tilts either way in transform mode, degrees. */
  tiltDeg?: number
}>(), {
  eyeOffsetMm: () => [0, 0],
  mode: 'real',
  tiltDeg: DEFAULT_TRANSFORM_TILT_DEG,
})
/** The angle of the disc at the top, degrees. */
const turn = defineModel<number>('turn', { required: true })
/** Shared animation parameter t in [0, 1] for transform mode: the tilt from -tiltDeg to +tiltDeg. */
const previewT = defineModel<number>('previewT', { default: 0.5 })

const MAX_TILT = 5
/** Share of what is left to go, per second: how quickly the disc follows. */
const FOLLOW = 14
const host = ref<HTMLElement | null>(null)
const canvas = ref<HTMLCanvasElement | null>(null)
const dragging = ref(false)
const error = ref('')

let renderer: WebGLRenderer | null = null
let scene: Scene | null = null
let camera: PerspectiveCamera | null = null
let disc: SimulatedDisc | null = null
let observer: ResizeObserver | null = null
let raf = 0
let last = 0
let tilt = 0
let wantTilt = 0
let shownTurn = turn.value
let dirty = true


function loadWeights() {
  if (!disc || !props.weights) return
  disc.setWeights(props.weights)
  dirty = true
}

function loadTables() {
  if (!disc || !props.tables) return
  disc.setTables(props.tables)
  dirty = true
}

function buildDisc() {
  disc?.setRing(props.innerRadiusMm, props.outerRadiusMm)
  dirty = true
}

const shortWay = (d: number) => ((((d + 180) % 360) + 360) % 360) - 180

function tick(now: number) {
  raf = requestAnimationFrame(tick)
  const dt = Math.min((now - last) / 1000, 0.05)
  const k = 1 - Math.exp(-dt * FOLLOW)
  last = now
  const isTransform = props.mode === 'transform'
  if (isTransform) {
    const tiltLeft = transformTiltDeg(props.tiltDeg, previewT.value) - tilt
    if (Math.abs(tiltLeft) > 0.004) {
      tilt += tiltLeft * k
      dirty = true
    }
  } else {
    // Turning happens flat, so that the axis stays put; the tilt comes back afterwards.
    const tiltLeft = (dragging.value ? 0 : wantTilt) - tilt
    if (Math.abs(tiltLeft) > 0.004) {
      tilt += tiltLeft * k
      dirty = true
    }
  }
  const turnLeft = shortWay(turn.value - shownTurn)
  if (Math.abs(turnLeft) > 0.01) {
    shownTurn += dragging.value ? turnLeft : turnLeft * k
    dirty = true
  }
  if (dirty) draw()
}

function draw() {
  if (!renderer || !scene || !camera || !disc?.ready() || !props.weights) return
  dirty = false
  const [ax, ay, az] = lampTiltAxisScene(props.lampMm)
  const qTilt = new Quaternion().setFromAxisAngle(new Vector3(ax, ay, az), (tilt * Math.PI) / 180)
  const qTurn = new Quaternion().setFromAxisAngle(new Vector3(0, 0, 1), (shownTurn * Math.PI) / 180)
  disc.group.quaternion.copy(qTilt).multiply(qTurn)
  const [ox, oy] = props.eyeOffsetMm ?? [0, 0]
  disc.aim([ox, oy, props.distanceMm], props.lampMm)
  renderer.render(scene, camera as Camera)
}

function resize() {
  if (!host.value?.offsetParent || !renderer || !camera) return
  const [w, h] = [Math.max(1, host.value.clientWidth), Math.max(1, host.value.clientHeight)]
  // The whole disc, with room for the bars at the top and bottom.
  const need = (props.outerRadiusMm * 1.24) / Math.min(1, w / h)
  camera.aspect = w / h
  camera.position.z = props.distanceMm
  camera.fov = (2 * Math.atan(need / props.distanceMm) * 180) / Math.PI
  camera.updateProjectionMatrix()
  dirty = true
  const ratio = Math.min(devicePixelRatio, 2)
  const size = renderer.getSize(new Vector2())
  if (size.x === w && size.y === h && renderer.getPixelRatio() === ratio) return
  renderer.setPixelRatio(ratio)
  renderer.setSize(w, h, false)
  // A canvas given a new size is blank until drawn: not a frame is shown of that.
  draw()
}

/** Where the pointer is about the middle of the disc: a share of the stage, and an angle. */
function about(e: PointerEvent) {
  const box = host.value!.getBoundingClientRect()
  const [x, y] = [e.clientX - box.left - box.width / 2, e.clientY - box.top - box.height / 2]
  const r = Math.min(box.width, box.height) / 2 || 1
  return { x: x / r, y: y / r, r: Math.hypot(x, y) / r, deg: (Math.atan2(y, x) * 180) / Math.PI }
}

let lastDeg = 0
function down(e: PointerEvent) {
  if (e.button !== 0) return
  dragging.value = true
  lastDeg = about(e).deg
  host.value?.setPointerCapture(e.pointerId)
}
/** Sway with the pointer projected along the lamp axis: in transform mode across t from 0 to 1. */
function sway(px: number, py: number) {
  const [lx, ly] = props.lampMm
  const lr = Math.hypot(lx, ly)
  const [ux, uy] = lr < 1e-6 ? [1, 0] : [lx / lr, ly / lr]
  const at = Math.max(-1, Math.min(1, px * ux + -py * uy))
  if (props.mode === 'transform') {
    previewT.value = Math.round(((at + 1) / 2) * 1000) / 1000
    dirty = true
  } else {
    wantTilt = at * MAX_TILT
  }
}
function move(e: PointerEvent) {
  const at = about(e)
  if (!dragging.value) {
    sway(at.x, at.y)
    return
  }
  // The disc follows the hand round its centre, where a direction means nothing close in.
  const by = shortWay(at.deg - lastDeg)
  lastDeg = at.deg
  if (at.r > 0.08) turn.value = (turn.value - by + 360) % 360
}
function up(e: PointerEvent) {
  dragging.value = false
  const at = about(e)
  sway(at.x, at.y)
}
function leave() {
  if (props.mode !== 'transform' && !dragging.value) wantTilt = 0
}
function wheel(e: WheelEvent) {
  turn.value = (turn.value + (Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY) * 0.15 + 360) % 360
}

onMounted(() => {
  try {
    renderer = new WebGLRenderer({ canvas: canvas.value!, antialias: true, alpha: true, preserveDrawingBuffer: false })
  } catch (e) {
    error.value = String(e)
    return
  }
  scene = new Scene()
  camera = new PerspectiveCamera(20, 1, 1, 4000)
  disc = createSimulatedDisc()
  scene.add(disc.group)
  buildDisc()
  loadTables()
  loadWeights()
  if (props.mode === 'transform') tilt = transformTiltDeg(props.tiltDeg, previewT.value)
  observer = new ResizeObserver(resize)
  observer.observe(host.value!)
  resize()
  start()
})

function start() {
  cancelAnimationFrame(raf)
  if (props.active && renderer) {
    last = performance.now()
    dirty = true
    raf = requestAnimationFrame(tick)
  }
}
watch(() => props.active, start)
watch(() => props.mode, (m) => {
  if (m === 'transform') tilt = transformTiltDeg(props.tiltDeg, previewT.value)
  else wantTilt = 0
  dirty = true
})
watch(previewT, () => {
  if (props.mode === 'transform') dirty = true
})
watch(() => props.weights, loadWeights)
watch(() => props.tables, loadTables)
watch(() => [props.innerRadiusMm, props.outerRadiusMm], buildDisc)
watch(() => [props.lampMm, props.distanceMm, props.eyeOffsetMm], resize, { deep: true })
onBeforeUnmount(() => {
  cancelAnimationFrame(raf)
  observer?.disconnect()
  disc?.dispose()
  renderer?.dispose()
  // dispose() keeps the WebGL context; WebKit allows only a few, and every hot reload or remount
  // would leak one until the page stalls.
  renderer?.forceContextLoss()
})
</script>

<style scoped>
.preview { position: absolute; inset: 0; cursor: grab; touch-action: none; }
.preview.dragging { cursor: grabbing; }
canvas { display: block; width: 100%; height: 100%; }
.fallback { position: absolute; inset: auto var(--oc-space-md) var(--oc-space-md); }
</style>
