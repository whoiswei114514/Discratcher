// The lamp and the eye's distance: the design's own, shared by the groups without one, and a
// group's. They are the scene's, so they are saved, opened and undone with it; what the controls
// show is only read off them.
import { computed, ref, type Ref } from 'vue'
import { cylindricalToLampMm, DEFAULT_DISTANCE_MM, LAMP_PRESETS, LAMP_REACH_MM, LAMP_RIGHT_MM, lampMmToCylindrical, type LampPresetId, type Vec3 } from './constants'
import { lampPresetOf } from './lampMatch'
import { lightOf, type HoloLight, type HoloPosition, type HoloScene } from './scene'
import { deleteUserLamp, saveUserLamp, userLamps } from './userLamps'

/** The controls of one light, read with `read` and kept on each of `holders`. */
function lightControls(read: () => HoloLight, holders: () => object[], pushHistory: () => void) {
  const light = computed(read)
  function setLight(to: Partial<HoloLight>) {
    const next = { ...light.value, ...to }
    for (const x of holders()) Object.assign(x, { lampMm: [...next.lampMm], distanceMm: next.distanceMm })
  }

  /** The radius and azimuth last set, kept while they still give the lamp: rounding, or a lamp straight ahead, would lose the azimuth. */
  const lampSet = ref({ radiusMm: LAMP_RIGHT_MM, azimuthDeg: 90 })
  const lampAt = computed(() => {
    const { lampMm } = light.value
    const { radiusMm, azimuthDeg } = lampSet.value
    return String(cylindricalToLampMm(radiusMm, azimuthDeg, lampMm[2])) === String(lampMm) ? lampSet.value : lampMmToCylindrical(lampMm, azimuthDeg)
  })
  function setLamp(to: { radiusMm?: number; azimuthDeg?: number; upMm?: number }) {
    const { radiusMm, azimuthDeg } = { ...lampAt.value, ...to }
    lampSet.value = { radiusMm: Math.min(LAMP_REACH_MM, Math.max(0, Math.round(radiusMm))), azimuthDeg: ((Math.round(azimuthDeg) % 360) + 360) % 360 }
    setLight({ lampMm: cylindricalToLampMm(lampSet.value.radiusMm, lampSet.value.azimuthDeg, to.upMm ?? light.value.lampMm[2]) })
  }

  /** The lamp's name, after what it is. */
  const preset = computed(() => lampPresetOf(light.value))
  function setPreset(id: string) {
    const mine = userLamps.value.find((l) => l.id === id)
    if (!mine && !(id in LAMP_PRESETS)) return
    const to: HoloLight = mine ?? { lampMm: LAMP_PRESETS[id as LampPresetId], distanceMm: DEFAULT_DISTANCE_MM }
    if (String(to.lampMm) === String(light.value.lampMm) && to.distanceMm === light.value.distanceMm) return
    pushHistory()
    setLight({ lampMm: [...to.lampMm] as Vec3, distanceMm: to.distanceMm })
  }

  return {
    light, setLight, lampAt, setLamp, preset, setPreset,
    setDistance: (mm: number) => setLight({ distanceMm: Math.round(mm) }),
    save: (name: string) => void saveUserLamp(name, light.value.lampMm, light.value.distanceMm),
    forget: () => deleteUserLamp(preset.value),
  }
}
export type LightControls = ReturnType<typeof lightControls>

export function useSceneLight(opts: {
  scene: Ref<HoloScene>
  /** The group shown. */
  position: () => HoloPosition
  /** The shown group and any picked with it: they take a light of their own together. */
  picked: () => HoloPosition[]
  pushHistory: () => void
}) {
  const { scene, pushHistory } = opts
  const global = lightControls(
    () => {
      const { lampMm, distanceMm, ...without } = opts.position()
      return lightOf(scene.value, without)
    },
    () => [scene.value],
    pushHistory,
  )
  /** The shown group has a light of its own. */
  const own = computed(() => !!opts.position().lampMm)
  /** The light the shown group is under, whichever that is. */
  const group = lightControls(() => lightOf(scene.value, opts.position()), () => (own.value ? opts.picked() : [scene.value]), pushHistory)

  /** Gives the picked groups a light of their own, starting from the one they are under, or back the global one. */
  function setOwn(on: boolean) {
    if (on === own.value) return
    pushHistory()
    const now = group.light.value
    for (const q of opts.picked()) {
      if (on) Object.assign(q, { lampMm: [...now.lampMm], distanceMm: now.distanceMm })
      else {
        delete q.lampMm
        delete q.distanceMm
      }
    }
  }
  return { global, group, own, setOwn }
}
