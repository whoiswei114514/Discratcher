<template>
  <div ref="box" class="stage" role="img" :aria-label="t('holo.guideTitle')" />
</template>

<script setup lang="ts">
// How to look at the burned disc, drawn with the designer's own lamp and eye camera: the disc
// turns (real mode) or tilts left and right (transform mode) under them. Millimetres, as in the
// designer: x right, y up the disc, z from the disc toward the eye.
import {
  AmbientLight,
  CircleGeometry,
  DirectionalLight,
  DoubleSide,
  Group,
  HemisphereLight,
  Mesh,
  MeshBasicMaterial,
  MeshStandardMaterial,
  PerspectiveCamera,
  Quaternion,
  RingGeometry,
  Scene,
  Vector3,
  WebGLRenderer,
} from 'three'
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js'
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { retint, themeColor, themeTick, tint } from '../theme'
import { DISC_HOLE_RADIUS_MM, DISC_PHYSICAL_OUTER_MM, lampTiltAxisScene } from '../holo/constants'
import { createEyeCamera } from '../holo/eyeCamera'
import { createLampModel } from '../holo/lampModel'
import type { ViewingSetup } from '../stores/process'
import { t } from '../i18n'

const props = defineProps<ViewingSetup>()

const box = ref<HTMLDivElement>()
let renderer: WebGLRenderer | null = null
let controls: OrbitControls | null = null
let observer: ResizeObserver | null = null
let frame = 0
let stopTint: (() => void) | null = null
const disposables: { dispose(): void }[] = []

function keep<T extends { dispose(): void }>(x: T): T {
  disposables.push(x)
  return x
}

/** The disc, with a mark near the rim so its turning shows. */
function buildDisc(discOuter: number): Group {
  const disc = new Group()
  const face = new Mesh(
    keep(new RingGeometry(DISC_HOLE_RADIUS_MM, discOuter, 128)),
    keep(tint(new MeshStandardMaterial({ roughness: 0.35, metalness: 0.18, side: DoubleSide }), '--oc-3d-disc-face')),
  )
  const edge = new Mesh(
    keep(new RingGeometry(discOuter - 0.8, discOuter, 128)),
    keep(tint(new MeshBasicMaterial({ side: DoubleSide }), '--oc-3d-disc-edge')),
  )
  edge.position.z = 0.1
  const lr = Math.hypot(props.lampMm[0], props.lampMm[1])
  const [ux, uy] = lr < 1e-6 ? [0, 1] : [props.lampMm[0] / lr, props.lampMm[1] / lr]
  const mark = new Mesh(keep(new CircleGeometry(3, 24)), keep(tint(new MeshBasicMaterial(), '--oc-accent')))
  mark.position.set(ux * discOuter * 0.8, uy * discOuter * 0.8, 0.2)
  disc.add(face, edge, mark)
  return disc
}

onMounted(() => {
  const el = box.value
  if (!el) return
  try {
    renderer = new WebGLRenderer({ antialias: true, alpha: true })
  } catch {
    return
  }
  renderer.setPixelRatio(Math.min(window.devicePixelRatio, 2))
  renderer.setClearColor(0x000000, 0)
  el.prepend(renderer.domElement)

  const scene = new Scene()
  scene.add(new HemisphereLight(themeColor('--oc-3d-light'), themeColor('--oc-3d-light-ground'), 0.9))
  scene.add(new AmbientLight(themeColor('--oc-3d-light'), 0.35))
  const key = new DirectionalLight(themeColor('--oc-3d-light'), 1.15)
  key.position.set(80, 40, 240)
  scene.add(key)

  const discOuter = props.discOuterMm ?? DISC_PHYSICAL_OUTER_MM
  const disc = buildDisc(discOuter)
  scene.add(disc)
  const lamp = keep(createLampModel())
  lamp.mesh.position.set(...props.lampMm)
  lamp.aim(lamp.mesh.position, discOuter)
  scene.add(lamp.mesh, lamp.cone)
  const eye = keep(createEyeCamera())
  eye.fade(1)
  eye.place(props.distanceMm, props.eyeOffsetMm)
  scene.add(eye.group)
  stopTint = watch(themeTick, () => retint(scene))

  // From in front and to the side, the disc below and the lamp and eye above it.
  const top = Math.max(props.distanceMm, props.lampMm[2])
  const target = new Vector3(props.lampMm[0] / 3, props.lampMm[1] / 3, top * 0.42)
  const camera = new PerspectiveCamera(32, 2, 10, 8000)
  camera.up.set(0, 0, 1)
  camera.position.set(target.x + top * 1.5, target.y - top * 1.9, target.z + top * 0.35)
  camera.lookAt(target)

  controls = new OrbitControls(camera, renderer.domElement)
  controls.target.copy(target)
  controls.enableZoom = false
  controls.enablePan = false
  controls.enableDamping = true
  controls.update()

  const size = () => {
    const w = el.clientWidth
    const h = el.clientHeight
    if (!renderer || !w || !h) return
    renderer.setSize(w, h, false)
    camera.aspect = w / h
    camera.updateProjectionMatrix()
    // A canvas given a new size is blank until drawn: not a frame is shown of that.
    renderer.render(scene, camera)
  }
  observer = new ResizeObserver(size)
  observer.observe(el)
  size()

  const tiltAxis = new Vector3(...lampTiltAxisScene(props.lampMm))
  const qTilt = new Quaternion()
  const loop = (now: number) => {
    frame = requestAnimationFrame(loop)
    if (!renderer || document.hidden) return
    // Rocked toward/away from the lamp through the solved tilt (pitch for overhead, roll for side), or turned.
    if (props.mode === 'transform') {
      qTilt.setFromAxisAngle(tiltAxis, (props.tiltDeg * Math.sin(now / 600) * Math.PI) / 180)
      disc.quaternion.copy(qTilt)
    } else {
      disc.rotation.z = -now / 2600
    }
    controls?.update()
    renderer.render(scene, camera)
  }
  frame = requestAnimationFrame(loop)
})

onBeforeUnmount(() => {
  cancelAnimationFrame(frame)
  stopTint?.()
  observer?.disconnect()
  controls?.dispose()
  for (const d of disposables) d.dispose()
  renderer?.dispose()
  // dispose() keeps the WebGL context; WebKit allows only a few, and every hot reload or remount
  // would leak one until the page stalls.
  renderer?.forceContextLoss()
  renderer?.domElement.remove()
  renderer = null
})
</script>

<style scoped>
.stage {
  position: relative;
  width: 100%;
  aspect-ratio: 360 / 170;
  border-radius: var(--oc-radius-control);
  border: 1px solid var(--oc-border-muted);
  background: var(--oc-bg-glass);
  cursor: grab;
  overflow: hidden;
}
.stage:active { cursor: grabbing; }
.stage :deep(canvas) {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  display: block;
}
</style>
