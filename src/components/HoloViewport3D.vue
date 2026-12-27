<template>
  <div
    ref="host"
    class="vp3d"
    :class="{
      grabbing: planeDragging || frameCursor === 'grabbing',
      pointing: !!hoveredMarker || (!frameCursor && !!hovered),
      moving: !planeDragging && !hoveredMarker && frameCursor === 'move',
      'resize-nwse': !planeDragging && !hoveredMarker && frameCursor === 'nwse',
      'resize-nesw': !planeDragging && !hoveredMarker && frameCursor === 'nesw',
      'resize-ew': !planeDragging && !hoveredMarker && frameCursor === 'ew',
      'resize-ns': !planeDragging && !hoveredMarker && frameCursor === 'ns',
    }"
    @pointerdown="onPointerDown"
    @pointermove="onPointerMove"
    @pointerup="onPointerUp"
    @pointercancel="onPointerUp"
    @pointerleave="setHovered(null)"
  >
    <canvas ref="canvas" class="vp3d-canvas" />
    <div v-if="webglError" class="vp3d-fallback notice warn">
      {{ webglError }}
    </div>
  </div>
</template>

<script setup lang="ts">
import {
  AmbientLight,
  BufferAttribute,
  BufferGeometry,
  CircleGeometry,
  ClampToEdgeWrapping,
  Color,
  type ColorSpace,
  Euler,
  Matrix3,
  Object3D,
  Quaternion,
  DirectionalLight,
  DoubleSide,
  Float32BufferAttribute,
  Frustum,
  Group,
  HemisphereLight,
  Line,
  LineBasicMaterial,
  LineLoop,
  MathUtils,
  Matrix4,
  Mesh,
  MOUSE,
  Material,
  MeshBasicMaterial,
  MeshLambertMaterial,
  PCFShadowMap,
  PerspectiveCamera,
  Plane,
  PlaneGeometry,
  Raycaster,
  RepeatWrapping,
  RingGeometry,
  Scene,
  ShaderMaterial,
  LinearSRGBColorSpace,
  ShadowMaterial,
  SRGBColorSpace,
  Texture,
  Vector2,
  Vector3,
  WebGLRenderer,
  WebGLRenderTarget,
} from 'three'
import { OrbitControls } from 'three/examples/jsm/controls/OrbitControls.js'
import { TransformControls } from 'three/examples/jsm/controls/TransformControls.js'
import { onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { retint, themeColor, themeTick, tint } from '../theme'
import {
  DEFAULT_TILT_DEG,
  DISC_HOLE_RADIUS_MM,
  physicalOuterMm,
  portraitHalfMm,
  LAMP_ID,
  LAMP_MAX_UP_MM,
  LAMP_MIN_UP_MM,
  LAMP_REACH_MM,
  type Vec3,
} from '../holo/constants'
import { createAxesGizmo } from '../holo/axesGizmo'
import { createEyeCamera, type EyeCamera } from '../holo/eyeCamera'
import { createLampModel, type LampModel } from '../holo/lampModel'
import { createFlatPictures } from '../holo/flatPictures'
import { cropLines, createCropMark } from '../holo/cropMarks'
import { createSimulatedDisc, type SimulatedDisc, type SimulatedLook } from '../holo/simulatedDisc'
import {
  createPictureFrame,
  type CornerHandleKind,
  type EdgeHandleKind,
  type PictureFrameTarget,
  type PictureHandleKind,
} from '../holo/pictureFrame'
import { NO_MATERIAL, type DisplayMeshData } from '../holo/sampleMesh'
import type { Target } from '../holo/selection'
import { round1, type HoloCrop, type HoloImage, type HoloPosition, type HoloSceneObject, type HoloShapeCrop, type Placed } from '../holo/scene'

/** What the viewport draws: each model and picture with the position holding it. */
type Model = Placed<HoloSceneObject>
type Picture = Placed<HoloImage>
import { createPositionCropMasks, inPositionCrop, inSingleCrop } from '../holo/cropGlsl'
import { CROP_EDGE, CROP_EDGE_BACK, spinLookDeg, ZONE_KIND_VALUE, zonesMaterial, type ZoneKind } from '../holo/usability'
import { layerBox, layerExtent } from '../layers'

/** Something the pointer finds on the disc. */
export type DiscThing = Extract<Target, { id: string }> | { kind: 'lamp' }
export type GizmoMode = 'all' | 'translate' | 'rotate' | 'scale'
type SingleGizmoMode = 'translate' | 'rotate' | 'scale'
type FrameCursor = 'move' | 'nwse' | 'nesw' | 'ew' | 'ns' | 'grab' | 'grabbing'
type PictureDragMode = 'move' | 'scale' | 'stretchX' | 'stretchY' | 'rotate'

interface FrameDragTarget {
  targetKind: 'image' | 'crop'
  id: string
  positionId: string
  z: number
  imgWidth: number
  imgHeight: number
  /** A picture bent into a ring fills a square. */
  ring?: boolean
  ringInner?: number
  x: number
  y: number
  size: number
  stretchX: number
  stretchY: number
  rotationDeg: number
}

interface PictureDragState {
  targetKind: 'image' | 'crop'
  id: string
  positionId: string
  mode: PictureDragMode
  handle: PictureHandleKind | null
  plane: Plane
  imgWidth: number
  imgHeight: number
  ring?: boolean
  ringInner?: number
  across: number
  startLocalX: number
  startLocalY: number
  startCenterX: number
  startCenterY: number
  startX: number
  startY: number
  startSize: number
  startStretchX: number
  startStretchY: number
  startRotDeg: number
  startDist: number
  startEdgeDist: number
  startAngle: number
  axisXx: number
  axisXy: number
  axisYx: number
  axisYy: number
  started: boolean
}

/** Spacing of the tracks drawn across the data ring, mm. */
const DATA_TRACK_MM = 1.2
/** Where pictures and models may be drawn from: past the data ring, if there is one. */
const pictureInner = () => Math.max(props.innerRadiusMm, props.dataOuterMm ?? 0)

const props = defineProps<{
  objects: Model[]
  positions: HoloPosition[]
  positionId: string
  meshes: ReadonlyMap<string, DisplayMeshData>
  selectedId: string | null
  mode: GizmoMode
  snap: boolean
  innerRadiusMm: number
  outerRadiusMm: number
  /** Where the design's data ring ends, mm: the picture starts there, not at `innerRadiusMm`. */
  dataOuterMm?: number
  lampMm: Vec3
  showLight: boolean
  /** Draw the eye colour pictures are solved for, as a camera above the disc. */
  showEye: boolean
  distanceMm: number
  eyeOffsetMm?: [number, number]
  /** The flat positions' pictures, and their thumbnails by path. */
  images: Picture[]
  thumbnails: Record<string, string>
  selectedImageId: string | null
  /** The selected crop, picked out on the disc; a shape (circle, polygon, mask) has handles too. */
  selectedCropId: string | null
  /** Show only what is selected, when anything is. */
  isolate: boolean
  /** Models and pictures picked together in the list: with more than one, the handles stand at their middle and move them all. */
  groupIds: string[]
  /** What the zones on the disc show. */
  zones: ZoneKind
  /** Override whether the usability zone overlay uses full-angle spin rings. */
  zonesSpin?: boolean
  /** The design is solved with the dead-zone carriers, so colour pictures can be used further in. */
  /** `colourReachOf` this disc. */
  colourReach: [number, number]
}>()

const emit = defineEmits<{
  /** Pressed on the disc, with the keys held; null for a click on nothing. */
  pick: [thing: DiscThing | null, e: PointerEvent]
  /** A picture moved, turned or sized with the handles: its layer's new place (`Layer`). */
  'image-transform': [payload: { id: string; x: number; y: number; size: number; stretchX: number; stretchY: number; rotationDeg: number }]
  /** A crop shape moved, turned or sized with the handles. */
  'crop-transform': [payload: { id: string; x: number; y: number; size: number; stretchX: number; stretchY: number; rotationDeg: number }]
  position: [id: string]
  /** A transform began: one step of history. The id is the selected thing's, or 'group'. */
  'transform-start': [id: string]
  'transform-change': [payload: { id: string; positionMm: Vec3; rotationDeg: Vec3; scaleMm: Vec3 }]
  'transform-end': [id: string]
}>()

const SNAP_TRANSLATE_MM = 2
const SNAP_ROTATE_DEG = 15
const SNAP_ROTATE_RAD = MathUtils.degToRad(SNAP_ROTATE_DEG)
const SNAP_SCALE_MM = 2
const GIZMO_SINGLE_SIZE = 0.85
const GIZMO_ALL_SIZES: Record<SingleGizmoMode, number> = {
  translate: 0.8,
  rotate: 1.0,
  scale: 1.25,
}
const CAMERA_FOV_DEG = 32
/** Width over height the whole disc needs; a narrower view is drawn smaller to keep it in. */
const DISC_FITS_ASPECT = 0.8
const CAMERA_VIEW_DIST_MM = 275
const LIGHT_FADE_MS = 200

const host = ref<HTMLElement | null>(null)
const canvas = ref<HTMLCanvasElement | null>(null)
const webglError = ref('')
const planeDragging = ref(false)
const frameCursor = ref<FrameCursor | null>(null)

let renderer: WebGLRenderer | null = null
let scene: Scene | null = null
let camera: PerspectiveCamera | null = null
let axes: ReturnType<typeof createAxesGizmo> | null = null
let cropMasks: ReturnType<typeof createPositionCropMasks> | null = null
let pictures: ReturnType<typeof createFlatPictures> | null = null
let pictureFrame: ReturnType<typeof createPictureFrame> | null = null
let pickedMark: ReturnType<typeof createCropMark> | null = null
let hoverMark: ReturnType<typeof createCropMark> | null = null
let orbit: OrbitControls | null = null
let gizmos: Record<SingleGizmoMode, TransformControls> | null = null
let activeGizmo: TransformControls | null = null
let resizeObs: ResizeObserver | null = null
let animFrame = 0

// Scene sub-groups and dynamic references
let discGroup: Group | null = null
let usabilityMesh: Mesh | null = null
let dropLine: Line | null = null
let dropDot: Mesh | null = null
let shadowMat: ShadowMaterial | null = null
let discBaseMat: MeshLambertMaterial | null = null
let ringLineMats: Material[] = []

/** Each position's objects, turned as the disc is turned. */
const positionGroups = new Map<string, Group>()
let markers: Group | null = null
/** The angle at the top as drawn, easing to the current position's. */
let shownPhi = 0
let lamp: LampModel | null = null
let lampMesh: Mesh | null = null
let lightFade = 0
let eyeCamera: EyeCamera | null = null
let eyeFade = 0
let lastFrameMs = 0

/** Each object: the mesh you place in the scene. */
type ObjectEntry = { mesh: Mesh; path: string }
const objectMeshes = new Map<string, ObjectEntry>()
const geometryCache = new Map<string, BufferGeometry>()
const texturePromises = new Map<string, Promise<Texture | null>>()
const loadedTextures: Texture[] = []

function textureFor(path: string, index: number, bytes: Uint8Array, repeat = true): Promise<Texture | null> {
  const key = `${path}#${index}`
  let pending = texturePromises.get(key)
  if (!pending) {
    pending = new Promise((resolve) => {
      const url = URL.createObjectURL(new Blob([bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength)], { type: 'image/png' }))
      const img = new Image()
      img.onload = () => {
        URL.revokeObjectURL(url)
        const tex = new Texture(img)
        // The Rust loader hands UVs with a top-left origin, like glTF.
        tex.flipY = false
        tex.wrapS = repeat ? RepeatWrapping : ClampToEdgeWrapping
        tex.wrapT = repeat ? RepeatWrapping : ClampToEdgeWrapping
        tex.colorSpace = SRGBColorSpace
        tex.needsUpdate = true
        loadedTextures.push(tex)
        resolve(tex)
      }
      img.onerror = () => { URL.revokeObjectURL(url); resolve(null) }
      img.src = url
    })
    texturePromises.set(key, pending)
  }
  return pending
}

function materialsOf(mesh: Mesh): Material[] {
  return Array.isArray(mesh.material) ? mesh.material : [mesh.material]
}

function disposeObjectMaterials(entry: ObjectEntry) {
  const seen = new Set<Material>()
  for (const m of materialsOf(entry.mesh)) {
    if (seen.has(m)) continue
    seen.add(m)
    m.dispose()
  }
}

function makeObjectMaterials(path: string, data: DisplayMeshData): MeshLambertMaterial[] {
  if (data.hasColor) {
    const mat = new MeshLambertMaterial({
      color: new Color(0xffffff),
      vertexColors: !!data.colors,
      side: DoubleSide,
    })
    mat.userData.isPluginColor = true
    if (data.atlasPng && data.atlasPng.byteLength > 0) {
      void textureFor(path, 0, data.atlasPng, !!data.singleTextureRepeat).then((tex) => {
        if (!tex) return
        mat.map = tex
        mat.needsUpdate = true
      })
    }
    return [mat]
  }
  const mats: MeshLambertMaterial[] = data.materials.map((m, i) => {
    const mat = new MeshLambertMaterial({
      color: new Color().setRGB(m.color[0], m.color[1], m.color[2]),
      side: DoubleSide,
    })
    if (m.color[3] < 0.999) {
      mat.transparent = true
      mat.userData.baseOpacity = m.color[3]
    }
    if (m.texture) {
      mat.userData.textureIndex = i
      // Drawn once its texture is in: drawn plain first, its shader would be made twice over.
      mat.visible = false
      void textureFor(path, i, m.texture).then((tex) => {
        mat.map = tex
        mat.visible = true
        mat.needsUpdate = true
        unready = true
        markShadowDirty()
      })
    }
    return mat
  })
  const clay = new MeshLambertMaterial({
    color: themeColor('--oc-3d-model'),
    side: DoubleSide,
  })
  clay.userData.clay = true
  mats.push(clay)
  return mats
}
/** Shadows are static while only the camera moves; mark this when a caster changes. */
let shadowDirty = true

const raycaster = new Raycaster()
// The arrows on the rim are thin lines: let a click come near.
raycaster.params.Line.threshold = 3
const pointerNdc = new Vector2()
const dragPlane = new Plane(new Vector3(0, 0, 1), 0)
const dragHit = new Vector3()
const dragLocal = new Vector3()
const dragOffset = new Vector3()
const pickLocal = new Vector3()

const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)').matches
let gizmoDragging = false
let pointerDownPos = { x: 0, y: 0 }
let dragTargetId: string | null = null
let dragTargetZ = 0
let dragStarted = false
let pictureDrag: PictureDragState | null = null
/** What the pointer went down on, null for nothing; undefined when that was a handle. It decides the click: by the time the pointer is up the disc may have turned to another group. */
let pressed: DiscThing | null | undefined

function makeCirclePoints(radius: number, segments = 128, z = 0.08): Vector3[] {
  const pts: Vector3[] = []
  for (let i = 0; i < segments; i++) {
    const a = (i / segments) * Math.PI * 2
    pts.push(new Vector3(Math.cos(a) * radius, Math.sin(a) * radius, z))
  }
  return pts
}

function buildDisc() {
  if (!scene) return
  if (discGroup) {
    scene.remove(discGroup)
    discGroup.traverse((o) => {
      if (o instanceof Mesh || o instanceof Line) {
        o.geometry.dispose()
      }
    })
  }
  ringLineMats.forEach((m) => m.dispose())
  ringLineMats = []
  discGroup = new Group()
  const rIn = pictureInner()
  const rOut = props.outerRadiusMm
  const discOuter = physicalOuterMm(rOut)

  // 1. Translucent polycarbonate disc: objects below z = 0 show through as behind glass.
  const baseGeo = new RingGeometry(DISC_HOLE_RADIUS_MM, discOuter, 128)
  discBaseMat = new MeshLambertMaterial({
    color: themeColor('--oc-3d-disc-face'),
    transparent: true,
    opacity: 0.38,
    side: DoubleSide,
    depthWrite: false,
  })
  const baseMesh = new Mesh(baseGeo, discBaseMat)
  baseMesh.renderOrder = 1
  discGroup.add(baseMesh)

  // 2. Soft shadow catcher on the disc plane for objects floating above (z > 0).
  const shadowGeo = new RingGeometry(DISC_HOLE_RADIUS_MM, discOuter, 96)
  shadowMat = new ShadowMaterial({ opacity: 0.42, depthWrite: false })
  const shadowMesh = new Mesh(shadowGeo, shadowMat)
  shadowMesh.position.z = 0.04
  shadowMesh.receiveShadow = true
  shadowMesh.renderOrder = 2
  discGroup.add(shadowMesh)

  // 3. Where depth shows, worked out on the graphics card so that a lamp can be dragged.
  usabilityMesh?.geometry.dispose()
  ;(usabilityMesh?.material as ShaderMaterial | undefined)?.dispose()
  usabilityMesh = new Mesh(new RingGeometry(rIn, rOut, 128), zonesMaterial(cropMasks?.get(props.positionId).texture ?? null))
  usabilityMesh.position.z = 0.06
  usabilityMesh.renderOrder = 3
  discGroup.add(usabilityMesh)

  // 3b. The data ring: files, not picture. Drawn as tracks so it reads apart from the hub,
  // which the disc never records on, and from the hatched zones a picture cannot use.
  if (rIn > props.innerRadiusMm) {
    const fill = tint(new MeshBasicMaterial({ transparent: true, opacity: 0.28, side: DoubleSide, depthWrite: false }), '--oc-3d-files')
    ringLineMats.push(fill)
    const band = new Mesh(new RingGeometry(props.innerRadiusMm, rIn, 128), fill)
    band.position.z = 0.05
    band.renderOrder = 3
    discGroup.add(band)
    const tracks = Math.min(40, Math.max(2, Math.round((rIn - props.innerRadiusMm) / DATA_TRACK_MM)))
    const trackMat = tint(new LineBasicMaterial({ transparent: true, opacity: 0.45 }), '--oc-3d-files')
    ringLineMats.push(trackMat)
    for (let i = 0; i <= tracks; i++) {
      const loop = new LineLoop(new BufferGeometry().setFromPoints(makeCirclePoints(props.innerRadiusMm + ((rIn - props.innerRadiusMm) * i) / tracks)), trackMat)
      loop.position.z = 0.07
      loop.renderOrder = 4
      discGroup.add(loop)
    }
  }

  // 4. Crisp ring borders (center hole, data inner, data outer, physical outer).
  // The data band in the accent; the disc's own edges in grey.
  const ringSpecs: [number, string, number][] = [
    [DISC_HOLE_RADIUS_MM, '--oc-3d-hole-edge', 0.65],
    [rIn, '--oc-accent', 0.55],
    [rOut, '--oc-accent', 0.65],
    [discOuter, '--oc-3d-disc-edge', 0.7],
  ]
  for (const [radius, colour, opacity] of ringSpecs) {
    const geo = new BufferGeometry().setFromPoints(makeCirclePoints(radius))
    const mat = new LineBasicMaterial({ transparent: true, opacity })
    tint(mat, colour)
    ringLineMats.push(mat)
    const loop = new LineLoop(geo, mat)
    loop.renderOrder = 4
    discGroup.add(loop)
  }

  scene.add(discGroup)
  updateZones()
}

function groupFor(id: string): Group {
  let g = positionGroups.get(id)
  if (!g) {
    g = new Group()
    positionGroups.set(id, g)
    scene?.add(g)
  }
  return g
}

const currentPosition = () => props.positions.find((p) => p.id === props.positionId)
const currentPhi = () => currentPosition()?.phiDeg ?? 0

/** Turn every position's objects to where they stand with `shownPhi` at the top. */
function turnGroups() {
  const left = turnLeft()
  const settled = Math.abs(left) < 0.05
  for (const p of props.positions) {
    groupFor(p.id).rotation.z = p.id === props.positionId && settled ? 0 : -MathUtils.degToRad(p.phiDeg - shownPhi)
  }
  if (markers) markers.rotation.z = MathUtils.degToRad(shownPhi)
  const u = (usabilityMesh?.material as ShaderMaterial | undefined)?.uniforms
  if (u) u.phi.value = settled ? 0 : MathUtils.degToRad(left)
}

/** Degrees still to turn, the short way round. */
function turnLeft(): number {
  return ((currentPhi() - shownPhi + 540) % 360) - 180
}

/** A small arrow at the viewer's side of the rim for every position, the current one lit. */
/** One arrow outside the rim per position, pointing at where it turns to; click one to go there. */
const hoveredMarker = ref<string | null>(null)

function buildMarkers() {
  if (!scene) return
  markers?.removeFromParent()
  markers?.traverse((o) => {
    if (o instanceof Line) {
      o.geometry.dispose()
      ;(o.material as LineBasicMaterial).dispose()
    }
  })
  markers = new Group()
  const r = physicalOuterMm(props.outerRadiusMm)
  for (const p of props.positions) {
    const arrow = new Group()
    arrow.rotation.z = -MathUtils.degToRad(p.phiDeg)
    arrow.userData.positionId = p.id
    const line = new Line(
      new BufferGeometry().setFromPoints([new Vector3(-3.5, -r - 4.5, 0.08), new Vector3(0, -r - 1.5, 0.08), new Vector3(3.5, -r - 4.5, 0.08)]),
      new LineBasicMaterial({ transparent: true }),
    )
    arrow.add(line)
    markers.add(arrow)
  }
  scene.add(markers)
  markers.visible = !isolated()
  paintMarkers()
  turnGroups()
}

function paintMarkers() {
  for (const m of markers?.children ?? []) {
    const id = m.userData.positionId as string
    const mat = (m.children[0] as Line).material as LineBasicMaterial
    const here = id === props.positionId
    const hot = id === hoveredMarker.value
    mat.color.setHex(here ? themeColor('--oc-fg-accent') : themeColor(hot ? '--oc-3d-marker-hot' : '--oc-3d-marker'))
    mat.opacity = here || hot ? 1 : 0.7
  }
}

/** How near an arrow the pointer must be to take it, CSS pixels, whatever the view. */
const MARKER_REACH_PX = 16
const markerAt_ = new Vector3()

/** The arrow nearest the pointer on screen, if within reach. */
function markerAt(e: PointerEvent): string | null {
  const el = canvas.value
  if (!markers?.visible || !camera || !el) return null
  const rect = el.getBoundingClientRect()
  let best: string | null = null
  let bestD = MARKER_REACH_PX
  const discOuter = physicalOuterMm(props.outerRadiusMm)
  for (const arrow of markers.children) {
    markerAt_.set(0, -discOuter - 3, 0.08).applyMatrix4(arrow.matrixWorld).project(camera)
    if (markerAt_.z > 1) continue
    const x = rect.left + ((markerAt_.x + 1) / 2) * rect.width
    const y = rect.top + ((1 - markerAt_.y) / 2) * rect.height
    const d = Math.hypot(e.clientX - x, e.clientY - y)
    if (d < bestD) {
      bestD = d
      best = arrow.userData.positionId as string
    }
  }
  return best
}

/** How long the zones take to fade from depth to colour, or back. */
const ZONE_FADE_MS = 600
/** Eases the zones' colourMix towards what `zones` shows: 0 for depth, 1 for colour. */
function stepZoneFade(dt: number) {
  const u = (usabilityMesh?.material as ShaderMaterial | undefined)?.uniforms
  if (!u) return
  const want = props.zones === 'colour' ? 1 : 0
  const at = u.colourMix.value as number
  if (at === want) return
  const step = reducedMotion ? 1 : dt / ZONE_FADE_MS
  u.colourMix.value = at < want ? Math.min(want, at + step) : Math.max(want, at - step)
}

function updateZones() {
  cropMasks?.sync(props.positions, props.thumbnails)
  const u = (usabilityMesh?.material as ShaderMaterial | undefined)?.uniforms
  if (!u) return
  ;(u.lamp.value as Vector3).set(...props.lampMm)
  ;(u.eyeOffset.value as Vector2).set(...(props.eyeOffsetMm ?? [0, 0]))
  u.distance.value = props.distanceMm
  u.kind.value = ZONE_KIND_VALUE[props.zones]
  u.edge.value = shownCrop() ? CROP_EDGE_BACK : CROP_EDGE
  ;(u.colourReach.value as Vector2).set(...props.colourReach)
  u.inner.value = pictureInner()
  u.outer.value = props.outerRadiusMm
  const here = currentPosition()
  u.spin.value = (props.zonesSpin ?? here?.spin) ? 1 : 0
  u.lookRad.value = MathUtils.degToRad(spinLookDeg(props.lampMm))
  if (usabilityMesh) usabilityMesh.visible = true
  const left = turnLeft()
  u.phi.value = Math.abs(left) < 0.05 ? 0 : MathUtils.degToRad(left)
  const c = cropMasks?.get(props.positionId)
  if (c) {
    u.cropMap.value = c.texture
    u.hasCrop.value = c.hasCrop ? 1 : 0
  }
}

function ensureDropIndicator() {
  if (!scene) return
  const lineGeo = new BufferGeometry().setFromPoints([new Vector3(0, 0, 0), new Vector3(0, 0, 1)])
  const lineMat = tint(new LineBasicMaterial({ transparent: true, opacity: 0.85 }), '--oc-accent')
  dropLine = new Line(lineGeo, lineMat)
  dropLine.visible = false
  dropLine.renderOrder = 5
  scene.add(dropLine)

  const dotGeo = new CircleGeometry(1.4, 24)
  const dotMat = tint(new MeshBasicMaterial({ transparent: true, opacity: 0.9, side: DoubleSide, depthWrite: false }), '--oc-accent')
  dropDot = new Mesh(dotGeo, dotMat)
  dropDot.position.z = 0.12
  dropDot.visible = false
  dropDot.renderOrder = 5
  scene.add(dropDot)
}

function updateDropIndicator(obj: Model | undefined) {
  if (!dropLine || !dropDot) return
  if (!obj || !obj.visible) {
    dropLine.visible = false
    dropDot.visible = false
    return
  }
  const [x, y, z] = obj.positionMm
  dropDot.position.set(x, y, 0.12)
  dropDot.visible = true

  const posAttr = dropLine.geometry.getAttribute('position') as Float32BufferAttribute
  posAttr.setXYZ(0, x, y, 0.12)
  posAttr.setXYZ(1, x, y, z)
  posAttr.needsUpdate = true
  dropLine.visible = Math.abs(z) > 0.4
}

function getOrCreateGeometry(path: string, data: DisplayMeshData): BufferGeometry {
  let geo = geometryCache.get(path)
  if (geo) return geo
  geo = new BufferGeometry()
  // As they are: the `Float32BufferAttribute` kind would copy each.
  geo.setAttribute('position', new BufferAttribute(data.positions, 3))
  geo.setAttribute('normal', new BufferAttribute(data.normals, 3))
  if (data.uvs.length) geo.setAttribute('uv', new BufferAttribute(data.uvs, 2))
  if (data.colors && data.colors.length === data.positions.length) {
    geo.setAttribute('color', new BufferAttribute(data.colors, 3))
  }
  geo.setIndex(new BufferAttribute(data.indices, 1))
  for (const g of data.groups) {
    geo.addGroup(g.start, g.count, g.material === NO_MATERIAL ? data.materials.length : g.material)
  }
  geo.computeBoundingSphere()
  geo.computeBoundingBox()
  geometryCache.set(path, geo)
  return geo
}

watch(themeTick, () => applyThemeColors())

function applyThemeColors() {
  if (!scene) return
  if (discBaseMat) {
    discBaseMat.color.setHex(themeColor('--oc-3d-disc-face'))
    discBaseMat.opacity = 0.38
  }
  if (shadowMat) {
    shadowMat.opacity = 0.42
  }
  retint(scene)
  const zones = (usabilityMesh?.material as ShaderMaterial | undefined)?.uniforms
  zones?.accent?.value.setHex(themeColor('--oc-accent'), LinearSRGBColorSpace)
  zones?.hatch?.value.setHex(themeColor('--oc-3d-zone-hatch'), LinearSRGBColorSpace)
  paintMarkers()
  updateObjectMaterials()
  updateZones()
}

function markShadowDirty() {
  shadowDirty = true
}

function updateObjectMaterials() {
  for (const [id, entry] of objectMeshes) {
    const selected = id === props.selectedId
    const lit = selected ? 0.18 : hovered.value?.kind === 'item' && hovered.value.id === id ? 0.4 : 0
    // Another position's objects are only there to be kept clear of.
    const here = props.objects.find((o) => o.id === id)?.positionId === props.positionId
    for (const mat of materialsOf(entry.mesh) as MeshLambertMaterial[]) {
      const clay = mat.userData.clay === true
      const baseOpacity = typeof mat.userData.baseOpacity === 'number' ? mat.userData.baseOpacity : 1
      mat.transparent = !here || baseOpacity < 1
      mat.opacity = here ? baseOpacity : 0.22
      mat.depthWrite = here
      if (clay) {
        if (selected) {
          mat.color.setHex(themeColor('--oc-3d-model-selected'))
        } else {
          mat.color.setHex(themeColor('--oc-3d-model-rest'))
        }
      }
      mat.emissive.setHex(lit ? themeColor('--oc-accent') : 0)
      mat.emissiveIntensity = lit
    }
    entry.mesh.castShadow = here
  }
}

function syncObjects() {
  if (!scene || gizmoDragging || planeDragging.value) return
  const activeIds = new Set(props.objects.map((o) => o.id))

  // Remove deleted objects
  for (const [id, entry] of objectMeshes) {
    if (!activeIds.has(id)) {
      detachGizmosFrom(entry.mesh)
      entry.mesh.removeFromParent()
      disposeObjectMaterials(entry)
      objectMeshes.delete(id)
    }
  }

  // Create or update current objects
  for (const obj of props.objects) {
    const data = props.meshes.get(obj.path)
    if (!data) continue
    let entry = objectMeshes.get(obj.id)
    if (!entry || entry.path !== obj.path) {
      if (entry) {
        detachGizmosFrom(entry.mesh)
        entry.mesh.removeFromParent()
        disposeObjectMaterials(entry)
      }
      const geo = getOrCreateGeometry(obj.path, data)
      const mats = makeObjectMaterials(obj.path, data)
      const mesh = new Mesh(geo, mats)
      mesh.castShadow = true
      mesh.receiveShadow = false
      mesh.userData.objectId = obj.id
      // Match Rust `rot_xyz` (Rz * Ry * Rx).
      mesh.rotation.order = 'ZYX'
      entry = { mesh, path: obj.path }
      objectMeshes.set(obj.id, entry)
      unready = true
    }
    const { mesh } = entry
    const group = groupFor(obj.positionId)
    if (mesh.parent !== group) group.add(mesh)
    mesh.visible = obj.visible && shown(obj.id)
    mesh.position.set(obj.positionMm[0], obj.positionMm[1], obj.positionMm[2])
    mesh.rotation.set(
      MathUtils.degToRad(obj.rotationDeg[0]),
      MathUtils.degToRad(obj.rotationDeg[1]),
      MathUtils.degToRad(obj.rotationDeg[2]),
      'ZYX',
    )
    mesh.scale.set(...obj.scaleMm)
  }

  for (const [id, g] of positionGroups) {
    if (!props.positions.some((p) => p.id === id)) {
      g.removeFromParent()
      positionGroups.delete(id)
    }
  }
  const activePaths = new Set(props.objects.map((o) => o.path))
  for (const [path, geo] of geometryCache) {
    if (!activePaths.has(path)) {
      geo.dispose()
      geometryCache.delete(path)
    }
  }
  turnGroups()
  updateObjectMaterials()
  syncLamp()
  syncGizmoAttachment()
  updateDropIndicator(props.objects.find((o) => o.id === props.selectedId && o.positionId === props.positionId))
  markShadowDirty()
}

/** The lamp and the soft oblique cone of light it casts onto the disc. */
function buildLamp() {
  if (!scene) return
  lamp = createLampModel()
  lampMesh = lamp.mesh
  lampMesh.userData.objectId = LAMP_ID
  lightFade = props.showLight ? 1 : 0
  lamp.fade(lightFade)
  scene.add(lamp.mesh, lamp.cone)
  syncLamp()
}

function syncLamp() {
  if (!lamp || !lampMesh) return
  if (!(gizmoDragging && activeGizmo?.object === lampMesh)) lampMesh.position.set(...props.lampMm)
  lamp.aim(lampMesh.position, props.outerRadiusMm)
}

/** Fade the light cone in or out over LIGHT_FADE_MS, hiding it once fully transparent. */
function stepLightFade(dtMs: number) {
  if (!lamp) return
  const target = props.showLight ? 1 : 0
  if (lightFade !== target) {
    if (reducedMotion) {
      lightFade = target
    } else {
      const step = dtMs / LIGHT_FADE_MS
      lightFade = lightFade < target ? Math.min(target, lightFade + step) : Math.max(target, lightFade - step)
    }
  }
  lamp.fade(lightFade)
}

/** The eye's camera, faded in or out over LIGHT_FADE_MS as the lamp's cone is. */
function stepEyeFade(dtMs: number) {
  if (!eyeCamera) return
  const target = props.showEye ? 1 : 0
  if (eyeFade === target) return
  const step = reducedMotion ? 1 : dtMs / LIGHT_FADE_MS
  eyeFade = eyeFade < target ? Math.min(target, eyeFade + step) : Math.max(target, eyeFade - step)
  eyeCamera.fade(eyeFade)
}

function gizmoList(): TransformControls[] {
  return gizmos ? [gizmos.translate, gizmos.rotate, gizmos.scale] : []
}

function anyGizmoAxis(): boolean {
  return gizmoList().some((g) => Boolean(g.axis))
}

function detachGizmosFrom(mesh?: Mesh) {
  for (const g of gizmoList()) {
    if (!mesh || g.object === mesh) {
      if (g.object) g.detach()
      g.enabled = false
    }
  }
}

/** Keep only the highest-priority hovered handle highlighted in 'all' mode, matching pointerdown order. */
function onGizmoHoverPriority() {
  if (!gizmos || gizmoDragging || props.mode !== 'all') return
  if (gizmos.translate.axis) {
    gizmos.rotate.axis = null
    gizmos.scale.axis = null
  } else if (gizmos.rotate.axis) {
    gizmos.scale.axis = null
  }
}

function onGizmoDraggingChanged(control: TransformControls, dragging: boolean) {
  if (dragging) {
    if (activeGizmo && activeGizmo !== control) return
    activeGizmo = control
    gizmoDragging = true
    for (const g of gizmoList()) {
      if (g !== control) g.enabled = false
    }
    if (orbit) orbit.enabled = false
    if (control.object === groupPivot) {
      startGroupTransform()
      emit('transform-start', 'group')
    } else if (props.selectedId) emit('transform-start', props.selectedId)
    return
  }
  if (activeGizmo !== control) return
  activeGizmo = null
  gizmoDragging = false
  groupStart = null
  if (orbit) orbit.enabled = true
  if (props.selectedId) {
    emit('transform-end', props.selectedId)
  }
  // Defer re-enabling the other controls until after the current pointerup dispatch finishes.
  queueMicrotask(() => {
    if (gizmoDragging) return
    syncObjects()
    for (const g of gizmoList()) g.enabled = Boolean(g.object)
  })
}

function onGizmoObjectChange(control: TransformControls) {
  if (activeGizmo !== control || !gizmoDragging) return
  if (control.object && control.object === groupPivot) {
    moveGroup()
    return
  }
  const mesh = control.object
  const id = props.selectedId
  if (!mesh || !id) return

  if (id === LAMP_ID) {
    let lx = mesh.position.x
    let ly = mesh.position.y
    const r = Math.hypot(lx, ly)
    if (r > LAMP_REACH_MM) {
      const k = LAMP_REACH_MM / r
      lx *= k
      ly *= k
    }
    const at: Vec3 = [
      round1(lx),
      round1(ly),
      MathUtils.clamp(Math.round(mesh.position.z), LAMP_MIN_UP_MM, LAMP_MAX_UP_MM),
    ]
    mesh.position.set(...at)
    syncLamp()
    emit('transform-change', { id, positionMm: at, rotationDeg: [0, 0, 0], scaleMm: [1, 1, 1] })
    return
  }

  const obj = props.objects.find((o) => o.id === id)
  if (!obj) return

  // Update only the channel owned by the dragging control so the other channels never drift.
  let pos: Vec3 = [...obj.positionMm] as Vec3
  let rot: Vec3 = [...obj.rotationDeg] as Vec3
  let nextScale: Vec3 = [...obj.scaleMm] as Vec3
  const controlMode = control.getMode()

  if (controlMode === 'translate') {
    const limit = physicalOuterMm(props.outerRadiusMm)
    pos = [
      MathUtils.clamp(round1(mesh.position.x), -limit, limit),
      MathUtils.clamp(round1(mesh.position.y), -limit, limit),
      MathUtils.clamp(round1(mesh.position.z), -40, 40),
    ]
    mesh.position.set(pos[0], pos[1], pos[2])
  } else if (controlMode === 'rotate') {
    rot = [
      round1(MathUtils.radToDeg(mesh.rotation.x)),
      round1(MathUtils.radToDeg(mesh.rotation.y)),
      round1(MathUtils.radToDeg(mesh.rotation.z)),
    ]
  } else if (controlMode === 'scale') {
    // Each axis scales on its own; the centre box (XYZ) scales all three together.
    const ax = control.axis ?? 'XYZ'
    const axisNames: readonly ('X' | 'Y' | 'Z')[] = ['X', 'Y', 'Z']
    const raw: Vec3 = [mesh.scale.x, mesh.scale.y, mesh.scale.z]
    nextScale = raw.map((v, i) => {
      if (!ax.includes(axisNames[i])) return obj.scaleMm[i]
      const s = MathUtils.clamp(round1(v), 2, 120)
      return props.snap ? Math.max(2, Math.round(s / SNAP_SCALE_MM) * SNAP_SCALE_MM) : s
    }) as Vec3
    mesh.scale.set(...nextScale)
  }

  markShadowDirty()
  updateDropIndicator({ ...obj, positionMm: pos, rotationDeg: rot, scaleMm: nextScale })
  emit('transform-change', { id, positionMm: pos, rotationDeg: rot, scaleMm: nextScale })
}

function attachSingleGizmo(control: TransformControls, mesh: Object3D, size: number) {
  control.setSize(size)
  control.showX = control.showY = control.showZ = true
  control.showXY = control.showYZ = control.showXZ = true
  control.showE = control.showXYZE = true
  if (control.object !== mesh) control.attach(mesh)
  if (!gizmoDragging) control.enabled = true
}

/** The selected crop, when it is in force. */
const shownCrop = (): HoloCrop | null => (props.selectedCropId && currentPosition()?.crops.find((x) => x.id === props.selectedCropId && x.visible)) || null
function selectedShapeCrop(): HoloShapeCrop | null {
  const c = shownCrop()
  return c && c.kind !== 'sector' ? c : null
}

function pictureTargetFor(img: Picture): PictureFrameTarget | null {
  if (img.positionId !== props.positionId) return null
  const mesh = pictures?.meshOf(img.id)
  if (!mesh || !mesh.visible) return null
  const across = 2 * props.outerRadiusMm
  const [ew, eh] = layerBox(img)
  return {
    id: img.id,
    positionId: img.positionId,
    cx: img.x * across,
    cy: -img.y * across,
    z: mesh.position.z,
    widthMm: ew * across,
    heightMm: eh * across,
    rotationDeg: img.rotationDeg,
  }
}

function cropTargetFor(crop: HoloShapeCrop): PictureFrameTarget {
  const across = 2 * props.outerRadiusMm
  const [ew, eh] = layerExtent(
    crop.kind === 'mask' ? crop : { width: 1, height: 1, size: crop.size, stretchX: crop.stretchX, stretchY: crop.stretchY },
  )
  return {
    id: crop.id,
    positionId: props.positionId,
    cx: crop.x * across,
    cy: -crop.y * across,
    z: 0.08,
    widthMm: ew * across,
    heightMm: eh * across,
    rotationDeg: crop.rotationDeg,
    dashed: true,
  }
}

function frameTargetFromImage(img: Picture): FrameDragTarget | null {
  const mesh = pictures?.meshOf(img.id)
  if (!mesh) return null
  return {
    targetKind: 'image',
    id: img.id,
    positionId: img.positionId,
    z: mesh.position.z,
    imgWidth: img.width,
    imgHeight: img.height,
    ring: img.ring,
    ringInner: img.ringInner,
    x: img.x,
    y: img.y,
    size: img.size,
    stretchX: img.stretchX,
    stretchY: img.stretchY,
    rotationDeg: img.rotationDeg,
  }
}

function frameTargetFromCrop(crop: HoloShapeCrop): FrameDragTarget {
  return {
    targetKind: 'crop',
    id: crop.id,
    positionId: props.positionId,
    z: 0.08,
    imgWidth: crop.kind === 'mask' ? crop.width : 1,
    imgHeight: crop.kind === 'mask' ? crop.height : 1,
    x: crop.x,
    y: crop.y,
    size: crop.size,
    stretchX: crop.stretchX,
    stretchY: crop.stretchY,
    rotationDeg: crop.rotationDeg,
  }
}

// ---- Several picked together: one set of handles at their middle moves them all ----
/** An invisible stand-in the handles hold, in the shown position's own frame. */
let groupPivot: Object3D | null = null
/** Where everything was when the handles were taken, so each step is worked out from there. */
let groupStart: {
  pivotInverse: Matrix4
  models: { id: string; position: Vector3; quaternion: Quaternion; scale: Vec3 }[]
  pictures: { img: Picture; centre: Vector3 }[]
} | null = null

const groupModels = () => props.objects.filter((o) => props.groupIds.includes(o.id) && o.visible && o.positionId === props.positionId)
const groupPictures = () => props.images.filter((i) => props.groupIds.includes(i.id) && i.positionId === props.positionId)
const groupActive = () => props.groupIds.length > 1 && groupModels().length + groupPictures().length > 1
const pictureAcross = () => 2 * props.outerRadiusMm

/** Stand the pivot at the middle of the picked things' box, unturned and unscaled; false when nothing is picked together. */
function placeGroupPivot(): boolean {
  if (!groupActive()) {
    groupPivot?.removeFromParent()
    return false
  }
  if (gizmoDragging) return true
  const across = pictureAcross()
  const centres = [
    ...groupModels().map((o) => new Vector3(...o.positionMm)),
    ...groupPictures().map((i) => new Vector3(i.x * across, -i.y * across, 0)),
  ]
  const lo = centres.reduce((a, c) => a.min(c), centres[0].clone())
  const hi = centres.reduce((a, c) => a.max(c), centres[0].clone())
  groupPivot ??= new Object3D()
  const parent = groupFor(props.positionId)
  if (groupPivot.parent !== parent) parent.add(groupPivot)
  groupPivot.position.copy(lo.add(hi).multiplyScalar(0.5))
  groupPivot.quaternion.identity()
  groupPivot.scale.set(1, 1, 1)
  groupPivot.updateMatrix()
  return true
}

function startGroupTransform() {
  if (!groupPivot) return
  groupPivot.updateMatrix()
  const across = pictureAcross()
  groupStart = {
    pivotInverse: groupPivot.matrix.clone().invert(),
    models: groupModels().map((o) => ({
      id: o.id,
      position: new Vector3(...o.positionMm),
      quaternion: new Quaternion().setFromEuler(new Euler(...(o.rotationDeg.map((d) => MathUtils.degToRad(d)) as Vec3), 'ZYX')),
      scale: [...o.scaleMm] as Vec3,
    })),
    pictures: groupPictures().map((img) => ({ img: { ...img }, centre: new Vector3(img.x * across, -img.y * across, 0) })),
  }
}

/**
 * Carry everything from where it was by the pivot's change since the handles were taken. Models
 * move, turn and scale with it. Pictures stay flat on the disc: their edges go through the same
 * change and are seen from straight above, so a tilt shortens them across it, and a turn about the
 * disc's axis turns them.
 */
function moveGroup() {
  const start = groupStart
  if (!groupPivot || !start) return
  groupPivot.updateMatrix()
  const change = groupPivot.matrix.clone().multiply(start.pivotInverse)
  const turn = groupPivot.quaternion.clone()
  const grow = groupPivot.scale
  const limit = physicalOuterMm(props.outerRadiusMm)
  for (const m of start.models) {
    const p = m.position.clone().applyMatrix4(change)
    const e = new Euler().setFromQuaternion(turn.clone().multiply(m.quaternion), 'ZYX')
    emit('transform-change', {
      id: m.id,
      positionMm: [
        MathUtils.clamp(round1(p.x), -limit, limit),
        MathUtils.clamp(round1(p.y), -limit, limit),
        MathUtils.clamp(round1(p.z), -40, 40),
      ],
      rotationDeg: [round1(MathUtils.radToDeg(e.x)), round1(MathUtils.radToDeg(e.y)), round1(MathUtils.radToDeg(e.z))],
      scaleMm: [0, 1, 2].map((i) => MathUtils.clamp(round1(m.scale[i] * [grow.x, grow.y, grow.z][i]), 1, 200)) as Vec3,
    })
  }
  const linear = new Matrix3().setFromMatrix4(change)
  const across = pictureAcross()
  for (const { img, centre } of start.pictures) {
    const c = centre.clone().applyMatrix4(change)
    // The picture's own edges on the disc (y up), carried along and seen from above.
    const a = MathUtils.degToRad(-img.rotationDeg)
    const u = new Vector3(Math.cos(a), Math.sin(a), 0).applyMatrix3(linear)
    const v = new Vector3(-Math.sin(a), Math.cos(a), 0).applyMatrix3(linear)
    const along = Math.atan2(u.y, u.x)
    const sx = Math.hypot(u.x, u.y)
    // Across: what is square to the new width; any skew it would need is let go.
    const sy = Math.abs(-Math.sin(along) * v.x + Math.cos(along) * v.y)
    if (sx < 1e-4 || sy < 1e-4) continue
    // Even growth goes to the size, the rest to the stretch, so the picture keeps its shape where it can.
    const even = Math.sqrt(sx * sy)
    const next = {
      x: c.x / across,
      y: -c.y / across,
      size: MathUtils.clamp(img.size * even, 0.01, 4),
      stretchX: img.stretchX * (sx / even),
      stretchY: img.stretchY * (sy / even),
      rotationDeg: round1(((((-MathUtils.radToDeg(along) + 180) % 360) + 360) % 360) - 180),
    }
    pictures?.place(img.id, next)
    emit('image-transform', { id: img.id, ...next })
  }
  markShadowDirty()
}

function syncPictureFrame() {
  pickedMark?.show(shownCrop(), props.positionId, pictureInner(), props.outerRadiusMm)
  if (pictureDrag) return
  const img = groupActive() ? undefined : props.images.find((i) => i.id === props.selectedImageId && i.positionId === props.positionId)
  const crop = img ? null : selectedShapeCrop()
  const target = img ? pictureTargetFor(img) : crop ? cropTargetFor(crop) : null
  pictureFrame?.sync(target)
  if (target && camera) pictureFrame?.updateForCamera(camera)
  if (!target) frameCursor.value = null
}

function syncGizmoAttachment() {
  if (!gizmos) return
  syncPictureFrame()
  if (placeGroupPivot()) {
    attachGizmosTo(groupPivot!)
    syncGizmoModeAndSnap()
    return
  }
  // Selected flat pictures and editable crop shapes use the 2D disc-plane frame instead of 3D TransformControls.
  const selectedImg = props.images.find((i) => i.id === props.selectedImageId && i.positionId === props.positionId)
  if ((selectedImg && pictures?.meshOf(selectedImg.id)) || selectedShapeCrop()) {
    detachGizmosFrom()
    return
  }

  // The lamp has only a position, regardless of the active gizmo mode.
  if (props.selectedId === LAMP_ID && lampMesh) {
    attachSingleGizmo(gizmos.translate, lampMesh, GIZMO_SINGLE_SIZE)
    for (const other of [gizmos.rotate, gizmos.scale]) {
      if (other.object) other.detach()
      other.enabled = false
    }
    return
  }

  const selObj = props.objects.find((o) => o.id === props.selectedId && o.visible && o.positionId === props.positionId)
  const entry = selObj ? objectMeshes.get(selObj.id) : undefined
  if (!entry) {
    detachGizmosFrom()
    return
  }
  attachGizmosTo(entry.mesh)
}

/** The handles, as the mode has them, on `target`: a model's mesh, or the pivot of a group. */
function attachGizmosTo(target: Object3D) {
  if (!gizmos) return
  if (props.mode === 'all') {
    const { translate, rotate, scale } = gizmos
    translate.setSize(GIZMO_ALL_SIZES.translate)
    translate.showX = translate.showY = translate.showZ = true
    translate.showXY = translate.showYZ = translate.showXZ = true

    rotate.setSize(GIZMO_ALL_SIZES.rotate)
    rotate.showX = rotate.showY = rotate.showZ = true
    rotate.showE = false
    rotate.showXYZE = false

    scale.setSize(GIZMO_ALL_SIZES.scale)
    scale.showX = scale.showY = scale.showZ = true
    scale.showXY = scale.showYZ = scale.showXZ = false

    for (const g of [translate, rotate, scale]) {
      if (g.object !== target) g.attach(target)
      if (!gizmoDragging) g.enabled = true
    }
    return
  }

  const modes: readonly SingleGizmoMode[] = ['translate', 'rotate', 'scale']
  for (const m of modes) {
    const control = gizmos[m]
    if (m === props.mode) {
      attachSingleGizmo(control, target, GIZMO_SINGLE_SIZE)
    } else {
      if (control.object) control.detach()
      control.enabled = false
    }
  }
}

function syncGizmoModeAndSnap() {
  for (const g of gizmoList()) {
    g.setTranslationSnap(props.snap ? SNAP_TRANSLATE_MM : null)
    g.setRotationSnap(props.snap ? SNAP_ROTATE_RAD : null)
    // A group's pivot starts at scale 1, so it snaps by tenths, not millimetres.
    g.setScaleSnap(props.snap ? (g.object === groupPivot ? 0.1 : SNAP_SCALE_MM) : null)
  }
}

function resetCamera() {
  if (!camera || !orbit) return
  const tiltRad = MathUtils.degToRad(DEFAULT_TILT_DEG)
  camera.position.set(0, -CAMERA_VIEW_DIST_MM * Math.sin(tiltRad), CAMERA_VIEW_DIST_MM * Math.cos(tiltRad))
  orbit.target.set(0, 0, 0)
  orbit.update()
}

/** A camera pose: where it looks and where it stands. */
interface Pose { target: Vector3; position: Vector3 }
/** A pose in flight, eased from `from` to `to` about the target, z up. */
let flight: { from: Pose; to: Pose; start: number; ms: number; done: () => void } | null = null
/** Where the camera was before it went face-on, to go back to. */
let beforeFaceOn: Pose | null = null

const pose = (): Pose => ({ target: orbit!.target.clone(), position: camera!.position.clone() })

/**
 * Straight down on the disc, framed as the preview frames it, turned by `turnDeg` as the preview
 * turns it relative to this view: what stands at the top here stands at `turnDeg` round from it.
 */
function faceOnPose(turnDeg: number): Pose {
  const w = Math.max(1, host.value?.clientWidth ?? 1)
  const h = Math.max(1, host.value?.clientHeight ?? 1)
  // As HoloPreview frames it: the whole disc and a little room, across the narrower side.
  const need = (props.outerRadiusMm * 1.24) / Math.min(1, w / h)
  const dist = ((camera?.zoom ?? 1) * need) / Math.tan(MathUtils.degToRad(CAMERA_FOV_DEG / 2))
  const d = MathUtils.degToRad(turnDeg)
  // Screen-up on the disc, and the camera leaning a hair the other way so that is what OrbitControls keeps up.
  const up = new Vector3(Math.sin(d), Math.cos(d), 0)
  const lean = 0.002
  return { target: new Vector3(), position: up.multiplyScalar(-dist * Math.sin(lean)).setZ(dist * Math.cos(lean)) }
}

/** Ease the camera to `to` over `ms`; a flight already going is dropped where it is. */
function flyTo(to: Pose, ms: number): Promise<void> {
  if (!camera || !orbit) return Promise.resolve()
  flight?.done()
  if (ms <= 0 || reducedMotion) {
    flight = null
    orbit.target.copy(to.target)
    camera.position.copy(to.position)
    orbit.update()
    return Promise.resolve()
  }
  return new Promise((done) => {
    flight = { from: pose(), to, start: performance.now(), ms, done }
  })
}

/** One step of the flight: the target slides, the camera swings round it on a sphere. */
function stepFlight(now: number) {
  if (!flight || !camera || !orbit) return
  const k = Math.min(1, (now - flight.start) / flight.ms)
  const e = k < 0.5 ? 4 * k * k * k : 1 - (-2 * k + 2) ** 3 / 2
  const sph = (p: Pose) => {
    const o = p.position.clone().sub(p.target)
    const r = o.length()
    return { r, polar: Math.acos(MathUtils.clamp(o.z / r, -1, 1)), azimuth: Math.atan2(o.y, o.x) }
  }
  const a = sph(flight.from)
  const b = sph(flight.to)
  const turn = ((b.azimuth - a.azimuth + 3 * Math.PI) % (2 * Math.PI)) - Math.PI
  const r = a.r * (b.r / a.r) ** e
  const polar = a.polar + (b.polar - a.polar) * e
  const azimuth = a.azimuth + turn * e
  orbit.target.lerpVectors(flight.from.target, flight.to.target, e)
  camera.position.set(Math.sin(polar) * Math.cos(azimuth), Math.sin(polar) * Math.sin(azimuth), Math.cos(polar)).multiplyScalar(r).add(orbit.target)
  if (k >= 1) {
    const done = flight.done
    flight = null
    done()
  }
}

/** Go straight down on the disc as the preview shows it, turned by `turnDeg`; remembers where it was. */
function faceOn(turnDeg: number, ms: number): Promise<void> {
  if (!camera || !orbit) return Promise.resolve()
  beforeFaceOn ??= pose()
  return flyTo(faceOnPose(turnDeg), ms)
}

/** Back to where the camera was before `faceOn`. */
function faceOff(ms: number): Promise<void> {
  const back = beforeFaceOn
  beforeFaceOn = null
  return back ? flyTo(back, ms) : Promise.resolve()
}

function focusSelected() {
  if (!camera || !orbit || !props.selectedId) return
  if (props.selectedId === LAMP_ID) {
    // Far enough back to see the lamp and the disc together.
    const reach = Math.hypot(...props.lampMm)
    orbit.target.set(props.lampMm[0] / 2, props.lampMm[1] / 2, props.lampMm[2] / 2)
    camera.position.copy(orbit.target).add(new Vector3(0, -Math.max(300, reach * 2.4), reach * 0.5))
    orbit.update()
    return
  }
  const obj = props.objects.find((o) => o.id === props.selectedId)
  if (!obj) return
  const target = new Vector3(obj.positionMm[0], obj.positionMm[1], obj.positionMm[2])
  const dir = camera.position.clone().sub(orbit.target)
  if (dir.lengthSq() < 1) dir.set(0, -50, 120)
  const desiredDist = Math.max(85, Math.max(...obj.scaleMm) * 4.5)
  dir.normalize().multiplyScalar(desiredDist)
  orbit.target.copy(target)
  camera.position.copy(target).add(dir)
  orbit.update()
}

function updatePointerNdc(e: PointerEvent) {
  const el = canvas.value
  if (!el) return
  const rect = el.getBoundingClientRect()
  pointerNdc.x = ((e.clientX - rect.left) / rect.width) * 2 - 1
  pointerNdc.y = -((e.clientY - rect.top) / rect.height) * 2 + 1
}

/** With Shift or Ctrl/Cmd things are picked together, not dragged. */
const adding = (e: PointerEvent) => e.shiftKey || e.metaKey || e.ctrlKey

/** The picture of position `q` under the pointer, where its crops let it be seen; the selected one is taken hold of `whole`. */
function pictureAt(q: HoloPosition, whole: boolean): string | null {
  if (!pictures) return null
  const group = groupFor(q.id)
  group.updateMatrixWorld(true)
  for (const hit of raycaster.intersectObjects(pictures.pickable(q.id, props.images), false)) {
    const id = hit.object.userData.imageId as string
    if (whole && id === props.selectedImageId) return id
    group.worldToLocal(pickLocal.copy(hit.point))
    const r = Math.hypot(pickLocal.x, pickLocal.y)
    if (r >= pictureInner() && r <= props.outerRadiusMm && inPositionCrop(pickLocal.x, pickLocal.y, props.outerRadiusMm, q, cropMasks?.masks)) return id
  }
  return null
}

/** How near a crop's line the pointer must be to take it, CSS pixels. */
const CROP_REACH_PX = 5
/** The shown position's crop whose line is under the pointer. Only the line: what lies inside is the pictures'. */
function cropLineAt(e: PointerEvent, q: HoloPosition): string | null {
  const el = canvas.value
  if (!camera || !el) return null
  const rect = el.getBoundingClientRect()
  const [mx, my] = [e.clientX - rect.left, e.clientY - rect.top]
  const group = groupFor(q.id)
  let [best, bestD]: [string | null, number] = [null, CROP_REACH_PX]
  for (const crop of q.crops) {
    if (!crop.visible) continue
    for (const line of cropLines(crop, pictureInner(), props.outerRadiusMm)) {
      const at = line.map(([x, y]) => {
        pickLocal.set(x, y, 0.08).applyMatrix4(group.matrixWorld).project(camera!)
        return [((pickLocal.x + 1) / 2) * rect.width, ((1 - pickLocal.y) / 2) * rect.height]
      })
      for (let i = 1; i < at.length; i++) {
        const [[ax, ay], [bx, by]] = [at[i - 1], at[i]]
        const [dx, dy] = [bx - ax, by - ay]
        const k = MathUtils.clamp(((mx - ax) * dx + (my - ay) * dy) / Math.max(dx * dx + dy * dy, 1e-9), 0, 1)
        const d = Math.hypot(mx - ax - k * dx, my - ay - k * dy)
        // Where two run together, the later has the last word.
        if (d <= bestD) [best, bestD] = [crop.id, d]
      }
    }
  }
  return best
}

/**
 * What the pointer is on. The shown position comes first: its models and the lamp, the lines of its
 * crops, its pictures. Then the others', the later first, as they claim the disc. The selected
 * picture is taken hold of `whole`, over what shows where it is cut away.
 */
function thingAt(e: PointerEvent, whole = !adding(e)): DiscThing | null {
  const q = currentPosition()
  if (!camera || !q) return null
  updatePointerNdc(e)
  raycaster.setFromCamera(pointerNdc, camera)
  const meshes = [...objectMeshes.values()].map((o) => o.mesh).filter((m) => m.visible)
  const hits = raycaster.intersectObjects(lampMesh ? [lampMesh, ...meshes] : meshes, false).map((h) => h.object.userData.objectId as string)
  const home = new Map(props.objects.map((o) => [o.id, o.positionId]))
  const modelOf = (positionId: string) => hits.find((id) => home.get(id) === positionId)
  const item = (id: string): DiscThing => ({ kind: 'item', id })
  const near = hits.find((id) => id === LAMP_ID || home.get(id) === q.id)
  if (near) return near === LAMP_ID ? { kind: 'lamp' } : item(near)
  const crop = cropLineAt(e, q)
  if (crop) return { kind: 'crop', id: crop }
  for (const other of [q, ...props.positions.filter((x) => x !== q).reverse()]) {
    const id = modelOf(other.id) ?? pictureAt(other, whole)
    if (id) return item(id)
  }
  return null
}
const isSelected = (t: DiscThing) => (t.kind === 'lamp' ? props.selectedId === LAMP_ID : [props.selectedId, props.selectedImageId, props.selectedCropId].includes(t.id))
/** Above everything on the disc: the lamp, or a model of the shown position. */
const onTop = (t: DiscThing | null) => !!t && (t.kind === 'lamp' || props.objects.some((o) => t.kind === 'item' && o.id === t.id && o.positionId === props.positionId))

// ---- What the pointer is on, shown before it is picked ----
const hovered = shallowRef<DiscThing | null>(null)
function setHovered(t: DiscThing | null) {
  const key = (x: DiscThing | null) => x && (x.kind === 'lamp' ? 'lamp' : x.id)
  if (key(t) === key(hovered.value)) return
  hovered.value = t
  pictures?.outline(t?.kind === 'item' ? t.id : null)
  hoverMark?.show((t?.kind === 'crop' && currentPosition()?.crops.find((c) => c.id === t.id)) || null, props.positionId, pictureInner(), props.outerRadiusMm)
  updateObjectMaterials()
}

const CROP_HIT_PLANE = new Plane(new Vector3(0, 0, 1), -0.08)

function hitSelectedCrop(e: PointerEvent): HoloShapeCrop | null {
  const crop = selectedShapeCrop()
  if (!crop || !camera) return null
  if (!intersectPicturePlane(e, props.positionId, CROP_HIT_PLANE, pickLocal)) return null
  const across = Math.max(2 * props.outerRadiusMm, 1e-6)
  return inSingleCrop(pickLocal.x / across, -pickLocal.y / across, crop, cropMasks?.masks) ? crop : null
}

function wrapRotationDeg(deg: number): number {
  let d = (((deg + 180) % 360) + 360) % 360 - 180
  if (d <= -180) d += 360
  return d
}

function isCornerHandle(kind: PictureHandleKind): kind is CornerHandleKind {
  return kind === 'tl' || kind === 'tr' || kind === 'br' || kind === 'bl'
}

function isEdgeHandle(kind: PictureHandleKind): kind is EdgeHandleKind {
  return kind === 'l' || kind === 'r' || kind === 't' || kind === 'b'
}

function intersectPicturePlane(e: PointerEvent, positionId: string, plane: Plane, out: Vector3): boolean {
  if (!camera) return false
  updatePointerNdc(e)
  raycaster.setFromCamera(pointerNdc, camera)
  if (!raycaster.ray.intersectPlane(plane, dragHit)) return false
  const group = groupFor(positionId)
  group.updateMatrixWorld(true)
  group.worldToLocal(out.copy(dragHit))
  return true
}

function beginFrameDrag(e: PointerEvent, item: FrameDragTarget, mode: PictureDragMode, handle: PictureHandleKind | null) {
  if (!camera) return
  const plane = new Plane(new Vector3(0, 0, 1), -item.z)
  if (!intersectPicturePlane(e, item.positionId, plane, dragLocal)) return

  const across = 2 * props.outerRadiusMm
  const cx = item.x * across
  const cy = -item.y * across
  const theta = -MathUtils.degToRad(item.rotationDeg)
  const cosT = Math.cos(theta)
  const sinT = Math.sin(theta)
  const dx = dragLocal.x - cx
  const dy = dragLocal.y - cy
  const startStretchX = Number.isFinite(item.stretchX) && item.stretchX > 0 ? item.stretchX : 1
  const startStretchY = Number.isFinite(item.stretchY) && item.stretchY > 0 ? item.stretchY : 1

  let startEdgeDist = 0.5
  if (mode === 'stretchX') {
    const sign = handle === 'r' ? 1 : -1
    startEdgeDist = Math.max(sign * (dx * cosT + dy * sinT), 0.5)
  } else if (mode === 'stretchY') {
    const sign = handle === 't' ? 1 : -1
    startEdgeDist = Math.max(sign * (-dx * sinT + dy * cosT), 0.5)
  }

  pictureDrag = {
    targetKind: item.targetKind,
    id: item.id,
    positionId: item.positionId,
    mode,
    handle,
    plane,
    imgWidth: item.imgWidth,
    imgHeight: item.imgHeight,
    ring: item.ring,
    ringInner: item.ringInner,
    across,
    startLocalX: dragLocal.x,
    startLocalY: dragLocal.y,
    startCenterX: cx,
    startCenterY: cy,
    startX: item.x,
    startY: item.y,
    startSize: item.size,
    startStretchX,
    startStretchY,
    startRotDeg: item.rotationDeg,
    startDist: Math.max(Math.hypot(dx, dy), 0.5),
    startEdgeDist,
    startAngle: Math.atan2(dy, dx),
    axisXx: cosT,
    axisXy: sinT,
    axisYx: -sinT,
    axisYy: cosT,
    started: false,
  }

  if (orbit) orbit.enabled = false
  ;(e.currentTarget as HTMLElement | null)?.setPointerCapture(e.pointerId)
  if (mode === 'move') frameCursor.value = 'move'
  else if (mode === 'rotate') frameCursor.value = 'grabbing'
  else if (handle && isCornerHandle(handle)) frameCursor.value = pictureFrame?.cornerCursor(handle, camera) ?? 'nwse'
  else if (handle && isEdgeHandle(handle)) frameCursor.value = pictureFrame?.edgeCursor(handle, camera) ?? 'ew'
}

/** Update a picture or crop-shape drag strictly from pointerdown-captured values and the current ray hit. */
function updatePictureDrag(e: PointerEvent) {
  const drag = pictureDrag
  if (!drag || !camera) return
  const distPx = Math.hypot(e.clientX - pointerDownPos.x, e.clientY - pointerDownPos.y)
  const threshold = drag.mode === 'move' ? 3 : 2
  if (!drag.started && distPx < threshold) return
  if (!drag.started) {
    drag.started = true
    emit('transform-start', drag.id)
  }
  if (!intersectPicturePlane(e, drag.positionId, drag.plane, dragLocal)) return

  let nx = drag.startCenterX
  let ny = drag.startCenterY
  let x = drag.startX
  let y = drag.startY
  let size = drag.startSize
  let stretchX = drag.startStretchX
  let stretchY = drag.startStretchY
  let rotationDeg = drag.startRotDeg

  if (drag.mode === 'move') {
    nx = drag.startCenterX + (dragLocal.x - drag.startLocalX)
    ny = drag.startCenterY + (dragLocal.y - drag.startLocalY)
    if (props.snap) {
      nx = Math.round(nx / SNAP_TRANSLATE_MM) * SNAP_TRANSLATE_MM
      ny = Math.round(ny / SNAP_TRANSLATE_MM) * SNAP_TRANSLATE_MM
    }
    const limit = physicalOuterMm(props.outerRadiusMm)
    nx = MathUtils.clamp(round1(nx), -limit, limit)
    ny = MathUtils.clamp(round1(ny), -limit, limit)
    x = Math.round((nx / drag.across) * 1000) / 1000
    y = Math.round((-ny / drag.across) * 1000) / 1000
  } else if (drag.mode === 'scale') {
    const curDist = Math.hypot(dragLocal.x - drag.startCenterX, dragLocal.y - drag.startCenterY)
    size = MathUtils.clamp(Math.round((drag.startSize * (curDist / drag.startDist)) * 1000) / 1000, 0.02, 3)
  } else if (drag.mode === 'stretchX') {
    const sign = drag.handle === 'r' ? 1 : -1
    const proj = sign * ((dragLocal.x - drag.startCenterX) * drag.axisXx + (dragLocal.y - drag.startCenterY) * drag.axisXy)
    stretchX = MathUtils.clamp(Math.round((drag.startStretchX * (Math.max(0, proj) / drag.startEdgeDist)) * 1000) / 1000, 0.1, 4)
  } else if (drag.mode === 'stretchY') {
    const sign = drag.handle === 't' ? 1 : -1
    const proj = sign * ((dragLocal.x - drag.startCenterX) * drag.axisYx + (dragLocal.y - drag.startCenterY) * drag.axisYy)
    stretchY = MathUtils.clamp(Math.round((drag.startStretchY * (Math.max(0, proj) / drag.startEdgeDist)) * 1000) / 1000, 0.1, 4)
  } else if (drag.mode === 'rotate') {
    const curAngle = Math.atan2(dragLocal.y - drag.startCenterY, dragLocal.x - drag.startCenterX)
    const rawDeg = drag.startRotDeg - MathUtils.radToDeg(curAngle - drag.startAngle)
    rotationDeg = props.snap
      ? wrapRotationDeg(Math.round(rawDeg / SNAP_ROTATE_DEG) * SNAP_ROTATE_DEG)
      : round1(wrapRotationDeg(rawDeg))
  }

  const [ew, eh] = layerBox({ width: drag.imgWidth, height: drag.imgHeight, size, stretchX, stretchY, ring: drag.ring, ringInner: drag.ringInner })
  const widthMm = ew * drag.across
  const heightMm = eh * drag.across
  if (drag.targetKind === 'image') {
    const mesh = pictures?.meshOf(drag.id)
    if (mesh) {
      pictures?.place(drag.id, { x, y, size, stretchX, stretchY, rotationDeg })
      pictureFrame?.sync({
        id: drag.id,
        positionId: drag.positionId,
        cx: nx,
        cy: ny,
        z: mesh.position.z,
        widthMm,
        heightMm,
        rotationDeg,
      })
    }
    emit('image-transform', { id: drag.id, x, y, size, stretchX, stretchY, rotationDeg })
  } else {
    pictureFrame?.sync({
      id: drag.id,
      positionId: drag.positionId,
      cx: nx,
      cy: ny,
      z: 0.08,
      widthMm,
      heightMm,
      rotationDeg,
      dashed: true,
    })
    emit('crop-transform', { id: drag.id, x, y, size, stretchX, stretchY, rotationDeg })
  }
}

function updateFrameHover(e: PointerEvent) {
  if (!camera || !pictureFrame) return
  if (hoveredMarker.value || anyGizmoAxis()) {
    pictureFrame.setHovered(null)
    frameCursor.value = null
    setHovered(null)
    return
  }
  updatePointerNdc(e)
  raycaster.setFromCamera(pointerNdc, camera)
  const handle = pictureFrame.pickHandle(raycaster)
  pictureFrame.setHovered(handle)
  if (handle) setHovered(null)
  if (handle === 'rotate') {
    frameCursor.value = 'grab'
    return
  }
  if (handle && isCornerHandle(handle)) {
    frameCursor.value = pictureFrame.cornerCursor(handle, camera)
    return
  }
  if (handle && isEdgeHandle(handle)) {
    frameCursor.value = pictureFrame.edgeCursor(handle, camera)
    return
  }
  const thing = thingAt(e)
  const holds = inSelectedCrop(thing, e) || (thing?.kind === 'item' && thing.id === props.selectedImageId)
  frameCursor.value = holds ? 'move' : null
  setHovered(holds || !thing || isSelected(thing) ? null : thing)
}
/** A press here takes hold of the selected crop shape: inside it, on nothing that stands above it. */
const inSelectedCrop = (thing: DiscThing | null, e: PointerEvent) => !onTop(thing) && (thing?.kind !== 'crop' || isSelected(thing)) && !!hitSelectedCrop(e)

function onPointerDown(e: PointerEvent) {
  pressed = undefined
  if (e.button !== 0 || gizmoDragging) return
  // If pointer is hovering a TransformControls handle, let the gizmo own this drag.
  if (anyGizmoAxis()) return
  pointerDownPos = { x: e.clientX, y: e.clientY }

  const mark = markerAt(e)
  if (mark) {
    emit('position', mark)
    return
  }

  // Check 2D frame handles (selected picture or selected crop shape) before scene meshes.
  const activeCrop = selectedShapeCrop()
  if (camera && pictureFrame && (props.selectedImageId || activeCrop)) {
    updatePointerNdc(e)
    raycaster.setFromCamera(pointerNdc, camera)
    const handle = pictureFrame.pickHandle(raycaster)
    if (handle) {
      const img = props.images.find((i) => i.id === props.selectedImageId && i.positionId === props.positionId)
      const mode: PictureDragMode =
        handle === 'rotate' ? 'rotate'
        // Letters keep their shape: their edges size them as the corners do.
        : img?.text ? 'scale'
        : handle === 'l' || handle === 'r' ? 'stretchX'
        : handle === 't' || handle === 'b' ? 'stretchY'
        : 'scale'
      const target = img ? frameTargetFromImage(img) : activeCrop ? frameTargetFromCrop(activeCrop) : null
      if (target) {
        beginFrameDrag(e, target, mode, handle)
        return
      }
    }
  }

  const thing = thingAt(e)
  pressed = thing
  setHovered(null)
  if (activeCrop && !adding(e) && inSelectedCrop(thing, e)) {
    beginFrameDrag(e, frameTargetFromCrop(activeCrop), 'move', null)
    return
  }
  if (!thing) return
  if (adding(e) || !isSelected(thing)) emit('pick', thing, e)
  if (adding(e) || thing.kind !== 'item') return
  const img = props.images.find((i) => i.id === thing.id)
  if (img) {
    // Another position's is picked and turned to first; it can be dragged from there.
    const target = img.positionId === props.positionId ? frameTargetFromImage(img) : null
    if (target) {
      pictureFrame?.sync(pictureTargetFor(img))
      beginFrameDrag(e, target, 'move', null)
    }
    return
  }
  const hitId = thing.id

  // In translate or all mode, dragging directly on the model slides it across the disc plane (XY) at its current z.
  if ((props.mode === 'translate' || props.mode === 'all') && camera) {
    const obj = props.objects.find((o) => o.id === hitId)
    if (!obj || obj.positionId !== props.positionId) return
    dragTargetId = hitId
    dragTargetZ = obj.positionMm[2]
    dragPlane.set(new Vector3(0, 0, 1), -dragTargetZ)
    updatePointerNdc(e)
    raycaster.setFromCamera(pointerNdc, camera)
    if (raycaster.ray.intersectPlane(dragPlane, dragHit)) {
      dragOffset.set(obj.positionMm[0] - dragHit.x, obj.positionMm[1] - dragHit.y, 0)
      dragStarted = false
      planeDragging.value = true
      if (orbit) orbit.enabled = false
      ;(e.currentTarget as HTMLElement | null)?.setPointerCapture(e.pointerId)
    }
  }
}

function onPointerMove(e: PointerEvent) {
  if (pictureDrag) {
    updatePictureDrag(e)
    return
  }
  if (!planeDragging.value && !gizmoDragging) {
    const mark = markerAt(e)
    if (mark !== hoveredMarker.value) {
      hoveredMarker.value = mark
      paintMarkers()
    }
    updateFrameHover(e)
  }
  if (!planeDragging.value || !dragTargetId || !camera) return
  const dist = Math.hypot(e.clientX - pointerDownPos.x, e.clientY - pointerDownPos.y)
  if (!dragStarted && dist < 3) return
  if (!dragStarted) {
    dragStarted = true
    emit('transform-start', dragTargetId)
  }
  updatePointerNdc(e)
  raycaster.setFromCamera(pointerNdc, camera)
  if (!raycaster.ray.intersectPlane(dragPlane, dragHit)) return

  let nx = dragHit.x + dragOffset.x
  let ny = dragHit.y + dragOffset.y
  if (props.snap) {
    nx = Math.round(nx / SNAP_TRANSLATE_MM) * SNAP_TRANSLATE_MM
    ny = Math.round(ny / SNAP_TRANSLATE_MM) * SNAP_TRANSLATE_MM
  }
  const limit = physicalOuterMm(props.outerRadiusMm)
  nx = MathUtils.clamp(round1(nx), -limit, limit)
  ny = MathUtils.clamp(round1(ny), -limit, limit)

  const obj = props.objects.find((o) => o.id === dragTargetId)
  const entry = objectMeshes.get(dragTargetId)
  if (!obj || !entry) return

  entry.mesh.position.set(nx, ny, dragTargetZ)
  markShadowDirty()
  updateDropIndicator({ ...obj, positionMm: [nx, ny, dragTargetZ] })
  emit('transform-change', {
    id: dragTargetId,
    positionMm: [nx, ny, round1(dragTargetZ)],
    rotationDeg: [...obj.rotationDeg] as Vec3,
    scaleMm: [...obj.scaleMm] as Vec3,
  })
}

function onPointerUp(e: PointerEvent) {
  if (pictureDrag) {
    const finishedId = pictureDrag.id
    const wasStarted = pictureDrag.started
    const inCrop = pictureDrag.targetKind === 'crop' && pictureDrag.mode === 'move'
    pictureDrag = null
    if (orbit) orbit.enabled = true
    if (wasStarted) emit('transform-end', finishedId)
    // A click inside the selected crop is for what lies there, one on its line for the crop.
    else if (inCrop && pressed?.kind !== 'crop') emit('pick', pressed ?? null, e)
    else if (!inCrop && pressed) {
      // A click where the selected picture is cut away is for what shows there; a drag was for the picture.
      const seen = thingAt(e, false)
      if (seen && !isSelected(seen)) emit('pick', seen, e)
      else settlePick(e)
    }
    syncPictures()
    updateFrameHover(e)
    return
  }
  if (planeDragging.value) {
    const finishedId = dragTargetId
    const wasDragged = dragStarted
    planeDragging.value = false
    dragTargetId = null
    dragStarted = false
    if (orbit) orbit.enabled = true
    if (wasDragged && finishedId) emit('transform-end', finishedId)
    else settlePick(e)
    syncObjects()
    return
  }
  if (e.button !== 0 || gizmoDragging) return
  const moved = Math.hypot(e.clientX - pointerDownPos.x, e.clientY - pointerDownPos.y)
  if (moved > 4) return
  if (pressed === null) emit('pick', null, e)
  else if (!adding(e)) settlePick(e)
}
/** A plain click on the first of several picked leaves it picked alone. */
function settlePick(e: PointerEvent) {
  if (pressed && props.groupIds.length > 1) emit('pick', pressed, e)
}

/** The canvas is not yet the size of its place. */
let resizeDue = false
/** A canvas given a new size is blank until drawn, so it is drawn at once; until it can be, it stays as it was. */
function handleResize() {
  if (!host.value?.offsetParent || !renderer || !camera) return
  resizeDue = making
  if (making) return
  const w = Math.max(1, host.value.clientWidth)
  const h = Math.max(1, host.value.clientHeight)
  camera.aspect = w / h
  camera.zoom = Math.min(1, camera.aspect / DISC_FITS_ASPECT)
  camera.updateProjectionMatrix()
  renderer.setSize(w, h, false)
  draw()
}

// ---- Shaders, made before they are needed ----
// A shader first used in the middle of a drawing holds the whole page up until it is made, half a
// second for the scene's. Made ahead they are made beside the page, which keeps going.
/** Something in the scene may need a shader that has not been made. */
let unready = true
let making = false
/** Never drawn: one of each kind of thing a design brings, for their shaders to be there before it is opened. */
let standIns: Group | null = null
let simulatedStandIn: { disc: SimulatedDisc; stage: Scene } | null = null
/** Called after the next drawing with everything in it. */
let onDrawn: (() => void)[] = []

function buildStandIns() {
  standIns = new Group()
  standIns.visible = false
  const map = new Texture()
  map.colorSpace = SRGBColorSpace
  const shape = new PlaneGeometry(1, 1)
  // Models with a texture and without, in the shown position and in the others.
  for (const m of [null, map]) for (const transparent of [false, true]) standIns.add(new Mesh(shape, new MeshLambertMaterial({ map: m, transparent, side: DoubleSide })))
  // The disc is built anew at each step of its radii: these keep its shaders, which go with their last material.
  standIns.add(new Mesh(shape, new MeshBasicMaterial({ transparent: true, side: DoubleSide, depthWrite: false })))
  discGroup?.children.forEach((o) => {
    if (!(o instanceof Mesh || o instanceof Line)) return
    const kept = o.clone()
    kept.material = o.material.clone()
    standIns!.add(kept)
  })
  if (pictures) standIns.add(pictures.standIn)
  if (hoverMark) standIns.add(hoverMark.mesh.clone())
  scene?.add(standIns)
  const disc = createSimulatedDisc()
  disc.setRing(1, 2)
  simulatedStandIn = { disc, stage: new Scene().add(disc.group) }
}

/** Makes the shaders the scene needs on the page and, drawn otherwise, in a picture of it (`offscreen`). */
async function makeShaders() {
  if (!renderer || !scene || !camera || !axes) return
  const [r, cam] = [renderer, camera]
  making = true
  unready = false
  try {
    await Promise.all([r.compileAsync(scene, cam), r.compileAsync(axes.scene, cam)])
    if (!simulatedStandIn || !renderer) return
    const target = new WebGLRenderTarget(1, 1)
    r.setRenderTarget(target)
    const made = [r.compileAsync(scene, cam), r.compileAsync(simulatedStandIn.stage, cam)]
    r.setRenderTarget(null)
    target.dispose()
    await Promise.all(made)
    // Three asks a program for its uniforms as it is first drawn with, and the answer waits for
    // everything drawn before it. Asked now, nothing is in the way.
    for (const program of r.info.programs ?? []) program.getUniforms()
  } finally {
    making = false
  }
}

/** Once every picture and model texture asked for is in, and drawn if the view is in sight. */
async function settled(): Promise<void> {
  await loaded()
  if (!renderer || !host.value?.offsetParent || document.hidden) return
  await new Promise<void>((done) => onDrawn.push(done))
}

function animate() {
  animFrame = requestAnimationFrame(animate)
  // Hidden behind the preview or another page: leave the graphics card to them.
  if (!host.value?.offsetParent) {
    lastFrameMs = 0
    return
  }
  const now = performance.now()
  const dt = lastFrameMs ? Math.min(100, now - lastFrameMs) : 0
  lastFrameMs = now
  const left = turnLeft()
  if (left !== 0) {
    const jump = Math.abs(left) < 0.05 || reducedMotion
    shownPhi = jump ? currentPhi() : shownPhi + left * 0.16
    turnGroups()
  }
  stepLightFade(dt)
  stepEyeFade(dt)
  stepZoneFade(dt)
  stepFlight(now)
  orbit?.update()
  if (unready && !making) void makeShaders()
  // What was drawn last stays until it can be drawn anew without holding the page up.
  if (making) return
  if (resizeDue) handleResize()
  else draw()
}

function draw() {
  if (!renderer || !scene || !camera) return
  pictureFrame?.updateForCamera(camera)
  if (shadowDirty) {
    renderer.shadowMap.needsUpdate = true
    shadowDirty = false
  }
  renderer.render(scene, camera)
  axes?.render(renderer, camera)
  for (const done of onDrawn.splice(0)) done()
}

onMounted(() => {
  const el = canvas.value
  const container = host.value
  if (!el || !container) return


  try {
    renderer = new WebGLRenderer({ canvas: el, antialias: true, alpha: true, powerPreference: 'high-performance' })
  } catch (err) {
    webglError.value = String(err)
    return
  }
  // 2x on a Retina display makes every fill-heavy preview pixel four times as costly; 1.5 stays sharp.
  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 1.5))
  renderer.shadowMap.enabled = true
  renderer.shadowMap.autoUpdate = false
  renderer.shadowMap.type = PCFShadowMap

  scene = new Scene()
  axes = createAxesGizmo()
  cropMasks = createPositionCropMasks(() => {
    updateZones()
    syncPictures()
  })
  cropMasks.sync(props.positions, props.thumbnails)
  pictures = createFlatPictures(groupFor, () => {})
  pictureFrame = createPictureFrame(groupFor)
  pickedMark = createCropMark(groupFor, '--oc-fg-accent', 0.65)
  hoverMark = createCropMark(groupFor, '--oc-accent', 0.5)
  camera = new PerspectiveCamera(CAMERA_FOV_DEG, 1, 1, 8000)
  // Scene space: +x right, +y up (12 o'clock), +z toward viewer.
  camera.up.set(0, 0, 1)

  // Soft three-point studio lighting + soft disc shadow from above.
  const hemi = new HemisphereLight(themeColor('--oc-3d-light'), themeColor('--oc-3d-light-ground'), 0.9)
  hemi.position.set(0, 0, 200)
  scene.add(hemi)

  const amb = new AmbientLight(themeColor('--oc-3d-light'), 0.35)
  scene.add(amb)

  const keyLight = new DirectionalLight(themeColor('--oc-3d-light'), 1.15)
  keyLight.position.set(80, 40, 240)
  keyLight.castShadow = true
  keyLight.shadow.mapSize.set(1024, 1024)
  keyLight.shadow.camera.near = 20
  keyLight.shadow.camera.far = 500
  const d = 80
  keyLight.shadow.camera.left = -d
  keyLight.shadow.camera.right = d
  keyLight.shadow.camera.top = d
  keyLight.shadow.camera.bottom = -d
  keyLight.shadow.bias = -0.0005
  keyLight.shadow.radius = 4
  scene.add(keyLight)

  const rimLight = new DirectionalLight(themeColor('--oc-3d-light-rim'), 0.45)
  rimLight.position.set(-120, 90, 80)
  scene.add(rimLight)

  orbit = new OrbitControls(camera, el)
  orbit.enableDamping = true
  orbit.dampingFactor = 0.08
  orbit.minDistance = 65
  orbit.maxDistance = 3600
  orbit.maxPolarAngle = Math.PI * 0.85
  // Middle drag turns the view and right drag pans it; the left button is for picking and handles.
  orbit.mouseButtons = { LEFT: null, MIDDLE: MOUSE.ROTATE, RIGHT: MOUSE.PAN }

  const makeGizmo = (mode: SingleGizmoMode) => {
    const control = new TransformControls(camera!, el)
    control.setMode(mode)
    control.setSize(GIZMO_SINGLE_SIZE)
    control.setSpace('world')
    control.enabled = false
    control.addEventListener('dragging-changed', (ev) => onGizmoDraggingChanged(control, Boolean(ev.value)))
    control.addEventListener('objectChange', () => onGizmoObjectChange(control))
    scene!.add(control.getHelper())
    return control
  }
  // Register translate, rotate, then scale so inner arrows/planes win over outer scale handles.
  gizmos = {
    translate: makeGizmo('translate'),
    rotate: makeGizmo('rotate'),
    scale: makeGizmo('scale'),
  }
  el.addEventListener('pointermove', onGizmoHoverPriority)

  shownPhi = currentPhi()
  buildDisc()
  buildMarkers()
  buildLamp()
  eyeCamera = createEyeCamera()
  eyeFade = props.showEye ? 1 : 0
  eyeCamera.fade(eyeFade)
  eyeCamera.place(props.distanceMm, props.eyeOffsetMm)
  scene!.add(eyeCamera.group)
  ensureDropIndicator()
  applyThemeColors()
  syncGizmoModeAndSnap()
  syncObjects()
  syncPictures()
  resetCamera()

  resizeObs = new ResizeObserver(handleResize)
  resizeObs.observe(container)
  handleResize()
  buildStandIns()
  // Now, while a design is still being picked.
  void makeShaders()
  animate()
})

watch(() => [props.innerRadiusMm, props.outerRadiusMm, props.dataOuterMm], () => {
  buildDisc()
  buildMarkers()
  syncLamp()
})
watch(() => [props.positions, props.positionId, props.thumbnails], () => {
  buildMarkers()
  updateZones()
  syncPictures()
}, { deep: true })
watch(() => [props.lampMm, props.distanceMm, props.eyeOffsetMm, props.zones, props.zonesSpin, props.colourReach, props.selectedCropId], () => {
  updateZones()
  syncLamp()
  eyeCamera?.place(props.distanceMm, props.eyeOffsetMm)
}, { deep: true })
/** Shown, the eye's camera is brought into view when it is out of it: back and to the side, disc and camera together. */
watch(() => props.showEye, (on) => {
  if (!on || !camera || !orbit) return
  camera.updateMatrixWorld()
  const view = new Frustum().setFromProjectionMatrix(new Matrix4().multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse))
  const d = props.distanceMm
  if (view.containsPoint(new Vector3(0, 0, d)) && view.containsPoint(new Vector3())) return
  const target = new Vector3(0, 0, d * 0.45)
  void flyTo({ target, position: target.clone().add(new Vector3(0, -d * 2.1, d * 0.35)) }, 500)
})
watch(() => [props.mode, props.snap], () => {
  syncGizmoModeAndSnap()
  syncGizmoAttachment()
})
watch(() => [props.objects, props.meshes, props.selectedId, props.selectedImageId, props.selectedCropId, props.isolate, props.positions, props.positionId, props.groupIds], () => syncObjects(), { deep: true })

/** The selected model's or picture's id, when only it is to be shown. */
const isolated = () => (props.isolate ? (props.selectedId && props.selectedId !== LAMP_ID ? props.selectedId : props.selectedImageId) : null)
/** Whether the model or picture `id` is drawn: everything, unless only the selection is. */
function shown(id: string) {
  const only = isolated()
  return !only || only === id
}

function syncPictures() {
  if (pictureDrag?.targetKind === 'image') return
  cropMasks?.sync(props.positions, props.thumbnails)
  pictures?.sync({
    images: props.images, positions: props.positions, positionId: props.positionId, thumbnails: props.thumbnails,
    cropFor: (id) => cropMasks!.get(id),
    pickedId: props.selectedImageId, only: isolated(), innerRadiusMm: pictureInner(), outerRadiusMm: props.outerRadiusMm,
  })
  // The rim's position arrows go with everything else that is not the selection.
  if (markers) markers.visible = !isolated()
  syncGizmoAttachment()
}

watch(() => [props.images, props.thumbnails, props.selectedId, props.selectedImageId, props.selectedCropId, props.isolate, props.positions, props.positionId, props.innerRadiusMm, props.dataOuterMm, props.outerRadiusMm], syncPictures, { deep: true })

onBeforeUnmount(() => {
  for (const done of onDrawn.splice(0)) done()
  standIns?.traverse((o) => {
    if (o instanceof Mesh || o instanceof Line) (o.material as Material).dispose()
  })
  simulatedStandIn?.disc.dispose()
  canvas.value?.removeEventListener('pointermove', onGizmoHoverPriority)
  eyeCamera?.dispose()
  eyeCamera = null
  pickedMark?.dispose()
  hoverMark?.dispose()
  pictureFrame?.dispose()
  pictureFrame = null
  pictures?.dispose()
  cropMasks?.dispose()
  cropMasks = null
  cancelAnimationFrame(animFrame)
  axes?.dispose()
  resizeObs?.disconnect()
  for (const g of gizmoList()) {
    g.detach()
    g.dispose()
  }
  gizmos = null
  activeGizmo = null
  orbit?.dispose()
  for (const entry of objectMeshes.values()) {
    disposeObjectMaterials(entry)
  }
  objectMeshes.clear()
  for (const tex of loadedTextures) tex.dispose()
  loadedTextures.length = 0
  texturePromises.clear()
  for (const geo of geometryCache.values()) {
    geo.dispose()
  }
  geometryCache.clear()
  ringLineMats.forEach((m) => m.dispose())
  discBaseMat?.dispose()
  shadowMat?.dispose()
  if (dropLine) {
    dropLine.geometry.dispose()
    ;(dropLine.material as LineBasicMaterial).dispose()
  }
  if (dropDot) {
    dropDot.geometry.dispose()
    ;(dropDot.material as MeshBasicMaterial).dispose()
  }
  lamp?.dispose()
  lamp = null
  lampMesh = null
  renderer?.dispose()
  // dispose() keeps the WebGL context; WebKit allows only a few, and every hot reload or remount
  // would leak one until the page stalls.
  renderer?.forceContextLoss()
  renderer = null
  scene = null
  camera = null
  orbit = null
})

/** `px` square of what the target holds, as a canvas the right way up and not premultiplied. */
function readTarget(target: WebGLRenderTarget, px: number): HTMLCanvasElement {
  const raw = new Uint8Array(px * px * 4)
  renderer!.readRenderTargetPixels(target, 0, 0, px, px, raw)
  const out = document.createElement('canvas')
  out.width = out.height = px
  const img = new ImageData(px, px)
  for (let y = 0; y < px; y++) {
    for (let x = 0; x < px; x++) {
      const from = ((px - 1 - y) * px + x) * 4
      const to = (y * px + x) * 4
      const a = raw[from + 3]
      // Blended over nothing, a colour comes out already multiplied by how much of it there is.
      const k = a ? 255 / a : 0
      for (let c = 0; c < 3; c++) img.data[to + c] = Math.min(255, Math.round(raw[from + c] * k))
      img.data[to + 3] = a
    }
  }
  out.getContext('2d')!.putImageData(img, 0, 0)
  return out
}

/** Draws off the screen, `px` square on nothing, with the screen's own drawing put back after. */
function offscreen<T>(px: number, work: (shoot: (stage: Scene) => HTMLCanvasElement) => T): T {
  const r = renderer!
  // Narrow, so that the disc is seen nearly flat, and framed to its rim.
  const fov = 12
  const cam = new PerspectiveCamera(fov, 1, 1, 8000)
  const half = portraitHalfMm(physicalOuterMm(props.outerRadiusMm))
  cam.position.set(0, 0, half / Math.tan(MathUtils.degToRad(fov / 2)))
  cam.lookAt(0, 0, 0)
  // Each picture its own target: read back after a second render into the same multisampled
  // target, three hands over the first picture again.
  const shoot = (stage: Scene) => {
    const target = new WebGLRenderTarget(px, px, { samples: 4, colorSpace: r.outputColorSpace as ColorSpace })
    try {
      r.setRenderTarget(target)
      r.clear()
      r.render(stage, cam)
      return readTarget(target, px)
    } finally {
      target.dispose()
    }
  }
  const clear = r.getClearColor(new Color())
  const clearAlpha = r.getClearAlpha()
  const was = r.getRenderTarget()
  try {
    r.setClearColor(0x000000, 0)
    return work(shoot)
  } finally {
    r.setRenderTarget(was)
    r.setClearColor(clear, clearAlpha)
  }
}

/** The disc as designed, with what helps to edit it left out. */
function shootDesign(shoot: (stage: Scene) => HTMLCanvasElement): HTMLCanvasElement {
  const helpers = [usabilityMesh, markers, lampMesh, lamp?.cone, eyeCamera?.group, dropLine, dropDot, pictureFrame?.root, pickedMark?.mesh, hoverMark?.mesh, ...gizmoList().map((g) => g.getHelper())]
  setHovered(null)
  const shown = helpers.map((o) => o?.visible ?? false)
  const unclip = pictures?.clipAll()
  // Upright now, not once the turn to this position has been watched.
  if (turnLeft() !== 0) {
    shownPhi = currentPhi()
    turnGroups()
  }
  try {
    for (const o of helpers) if (o) o.visible = false
    return shoot(scene!)
  } finally {
    helpers.forEach((o, i) => o && (o.visible = shown[i]))
    unclip?.()
  }
}

/** The disc as solved and seen, once for each tilt, degrees: a picture at a time, so a long run holds only one. */
function* seenAt(px: number, look: SimulatedLook, tiltsDeg: number[]): Generator<HTMLCanvasElement> {
  const sim = createSimulatedDisc()
  try {
    sim.setWeights(look.weights)
    sim.setTables(look.tables)
    sim.setRing(look.innerRadiusMm, look.outerRadiusMm)
    const stage = new Scene()
    stage.add(sim.group)
    for (const tilt of tiltsDeg) {
      // The page may have been left between two pictures.
      if (!renderer) return
      sim.group.rotation.set(0, MathUtils.degToRad(tilt), MathUtils.degToRad(look.turnDeg), 'YXZ')
      const [ox, oy] = look.eyeOffsetMm ?? [0, 0]
      sim.aim([ox, oy, look.distanceMm], look.lampMm)
      yield offscreen(px, (shoot) => shoot(stage))
    }
  } finally {
    sim.dispose()
  }
}

/**
 * The disc face on, `px` square on nothing, upright as the current position is: as designed, with
 * what helps to edit it left out, and with `look`, as solved and seen. Null before the view is up.
 */
function portraits(px: number, look: SimulatedLook | null): { design: HTMLCanvasElement; simulated: HTMLCanvasElement | null } | null {
  if (!renderer || !scene) return null
  const design = offscreen(px, shootDesign)
  return { design, simulated: look ? [...seenAt(px, look, [0])][0] : null }
}

/** The largest picture the graphics card draws, px a side. */
const maxPx = () => (renderer ? Math.min(renderer.capabilities.maxTextureSize, renderer.getContext().getParameter(renderer.getContext().MAX_RENDERBUFFER_SIZE)) : 0)

/** Once every picture and model texture asked for so far can be drawn. */
async function loaded(): Promise<void> {
  await Promise.all([pictures?.loaded(), ...texturePromises.values()])
}

defineExpose({ resetCamera, focusSelected, faceOn, faceOff, portraits, seenAt, loaded, settled, maxPx })
</script>

<style scoped>
.vp3d {
  position: relative;
  width: 100%;
  height: 100%;
  overflow: hidden;
  cursor: grab;
}
.vp3d.grabbing {
  cursor: grabbing;
}
.vp3d.pointing {
  cursor: pointer;
}
.vp3d.moving {
  cursor: move;
}
.vp3d.resize-nwse {
  cursor: nwse-resize;
}
.vp3d.resize-nesw {
  cursor: nesw-resize;
}
.vp3d.resize-ew {
  cursor: ew-resize;
}
.vp3d.resize-ns {
  cursor: ns-resize;
}
.vp3d-canvas {
  display: block;
  width: 100%;
  height: 100%;
}
.vp3d-fallback {
  position: absolute;
  inset: auto var(--oc-space-md) var(--oc-space-md);
}
</style>
