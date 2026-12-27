// The solved disc as it would be seen, drawn on the graphics card: every pixel adds up what its
// cell's sequences look like from where the eye and the lamp are, the same sum as design::render.
// The preview page draws it, and so do the design's thumbnails.
import { DataArrayTexture, DataTexture, DataUtils, GLSL3, Group, HalfFloatType, LinearFilter, Mesh, NearestFilter, RawShaderMaterial, RGBAFormat, RingGeometry, Vector3 } from 'three'
import type { Vec3 } from './constants'

const VERTEX = `
precision highp float;
in vec3 position;
uniform mat4 modelViewMatrix, projectionMatrix;
out vec2 at;
void main() { at = position.xy; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }
`
const FRAGMENT = `
precision highp float;
precision highp sampler2DArray;
in vec2 at;
out vec4 color;
uniform sampler2DArray weights, looks;
uniform sampler2D groove;
uniform vec3 eye, lamp;
uniform float outer, gMax, spread, leak, plain, carveBase, carveLevels;
uniform vec2 bins;
void main() {
  vec3 p = vec3(at, 0.0);
  vec3 g = normalize(lamp - p) + normalize(eye - p);
  vec2 r = normalize(at);
  float gt = abs(-g.x * r.y + g.y * r.x), gr = abs(dot(g.xy, r));
  vec2 cell = vec2(at.x / (2.0 * outer) + 0.5, 0.5 - at.y / (2.0 * outer));
  // Bin centres, as Responses::at has them.
  vec2 look = (min(vec2(gr, gt) / gMax, 1.0) * (bins - 1.0) + 0.5) / bins;
  vec3 c = vec3(0.0);
  for (int l = 0; l < LAYERS; l++) {
    vec4 w = textureLod(weights, vec3(cell, float(l)), 0.0);
    for (int i = 0; i < 4; i++) if (w[i] > 0.0) c += w[i] * textureLod(looks, vec3(look, float(l * 4 + i)), 0.0).rgb;
  }
  // What a DVD drive writes of its own accord, which nobody chooses; a CD's looks have it in them.
  c = mix(c, textureLod(looks, vec3(look, plain), 0.0).rgb, leak);
  // A flat position's picture: dithered bytes at this spot's share of light
  // bytes, as simulated through the same optics (design::carve_looks).
  vec4 picture = textureLod(weights, vec3(cell, float(LAYERS)), 0.0);
  if (picture.g > 0.5 && carveLevels > 1.0) {
    float at = picture.r * (carveLevels - 1.0);
    float i0 = min(floor(at), carveLevels - 2.0);
    c = mix(textureLod(looks, vec3(look, carveBase + i0), 0.0).rgb, textureLod(looks, vec3(look, carveBase + i0 + 1.0), 0.0).rgb, at - i0);
  }
  c += textureLod(groove, vec2(min(gr / gMax, 1.0), 0.5), 0.0).rgb * exp(-gt * gt / (2.0 * spread * spread));
  c = clamp(c, 0.0, 1.0);
  color = vec4(mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c)), 1.0);
}
`

function halves(src: Float32Array, texels: number): Uint16Array {
  const out = new Uint16Array(texels * 4)
  for (let i = 0; i < texels; i++) {
    for (let c = 0; c < 3; c++) out[i * 4 + c] = DataUtils.toHalfFloat(Math.min(src[i * 3 + c], 65000))
    out[i * 4 + 3] = 0x3c00
  }
  return out
}

/** What the simulated disc needs to be drawn: as `HoloPreview` takes it. */
export interface SimulatedLook {
  weights: ArrayBuffer
  tables: ArrayBuffer
  innerRadiusMm: number
  outerRadiusMm: number
  /** The angle at the top, degrees, as the preview turns it. */
  turnDeg: number
  lampMm: Vec3
  distanceMm: number
  eyeOffsetMm?: [number, number]
}

export interface SimulatedDisc {
  /** The disc, in millimetres, facing +z; turn and tilt it, then `aim` before drawing. */
  group: Group
  /** `holo_scene_weights`' answer. */
  setWeights: (weights: ArrayBuffer) => void
  /** `holo_response_tables`' answer. */
  setTables: (tables: ArrayBuffer) => void
  /** The data band, mm. */
  setRing: (innerMm: number, outerMm: number) => void
  /** Where the eye and the lamp are in the world, mm, for the disc as it now stands. */
  aim: (eye: Vec3, lamp: Vec3) => void
  /** Both weights and tables are in. */
  ready: () => boolean
  dispose: () => void
}

export function createSimulatedDisc(): SimulatedDisc {
  const group = new Group()
  const material = new RawShaderMaterial({
    glslVersion: GLSL3,
    vertexShader: VERTEX,
    fragmentShader: FRAGMENT,
    // As the usual codebook has it, so that one made ahead of time is made for the weights to come.
    defines: { LAYERS: 9 },
    uniforms: {
      weights: { value: null }, looks: { value: null }, groove: { value: null },
      eye: { value: new Vector3() }, lamp: { value: new Vector3() },
      outer: { value: 1 }, gMax: { value: 2 }, spread: { value: 0.01 }, leak: { value: 0 }, plain: { value: 0 }, carveBase: { value: 0 }, carveLevels: { value: 0 }, bins: { value: [1, 1] },
    },
  })
  let hasWeights = false
  let hasTables = false

  function drop(name: string) {
    ;(material.uniforms[name]?.value as DataArrayTexture | null)?.dispose?.()
  }

  function setWeights(weights: ArrayBuffer) {
    const [grid, options] = new Uint32Array(weights, 0, 2)
    const layers = Math.ceil(options / 4)
    // One more layer after the options: the flat positions' greys (`turntable::weight_layers`).
    const tex = new DataArrayTexture(new Uint8Array(weights, 8), grid, grid, layers + 1)
    tex.format = RGBAFormat
    tex.minFilter = tex.magFilter = NearestFilter
    tex.unpackAlignment = 1
    tex.needsUpdate = true
    drop('weights')
    material.uniforms.weights.value = tex
    if (material.defines.LAYERS !== layers) {
      material.defines.LAYERS = layers
      material.needsUpdate = true
    }
    hasWeights = true
  }

  function setTables(tables: ArrayBuffer) {
    // `turntable::response_tables`: the options, then dithered bytes at each level.
    const [options, gtBins, grBins, grooves, carveLevels] = new Uint32Array(tables, 0, 5)
    const [gMax, spread, leak] = new Float32Array(tables, 20, 3)
    const layers = options + carveLevels
    const texels = layers * gtBins * grBins
    const looks = new DataArrayTexture(halves(new Float32Array(tables, 32, texels * 3), texels), grBins, gtBins, layers)
    const groove = new DataTexture(halves(new Float32Array(tables, 32 + texels * 12, grooves * 3), grooves), grooves, 1)
    for (const t of [looks, groove]) {
      t.format = RGBAFormat
      t.type = HalfFloatType
      t.minFilter = t.magFilter = LinearFilter
      t.needsUpdate = true
    }
    drop('looks')
    drop('groove')
    Object.assign(material.uniforms.looks, { value: looks })
    Object.assign(material.uniforms.groove, { value: groove })
    material.uniforms.gMax.value = gMax
    material.uniforms.spread.value = spread
    material.uniforms.leak.value = leak
    material.uniforms.plain.value = options - 1
    material.uniforms.carveBase.value = options
    material.uniforms.carveLevels.value = carveLevels
    material.uniforms.bins.value = [grBins, gtBins]
    hasTables = true
  }

  function setRing(innerMm: number, outerMm: number) {
    for (const m of [...group.children]) {
      ;(m as Mesh).geometry.dispose()
      m.removeFromParent()
    }
    group.add(new Mesh(new RingGeometry(innerMm, outerMm, 192), material))
    material.uniforms.outer.value = outerMm
  }

  function aim(eye: Vec3, lamp: Vec3) {
    group.updateMatrixWorld()
    group.worldToLocal((material.uniforms.eye.value as Vector3).set(...eye))
    group.worldToLocal((material.uniforms.lamp.value as Vector3).set(...lamp))
  }

  function dispose() {
    for (const n of ['weights', 'looks', 'groove']) drop(n)
    group.children.forEach((m) => (m as Mesh).geometry.dispose())
    material.dispose()
  }

  return { group, setWeights, setTables, setRing, aim, ready: () => hasWeights && hasTables, dispose }
}
