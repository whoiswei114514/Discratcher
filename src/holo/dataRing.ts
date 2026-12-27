// Files written in the inner ring, so the disc is a data disc too: the list, the ring's width, and
// what the app says the files need.
import { computed, ref, watch, type Ref } from 'vue'
import { call, pickDataSources, pickFolder } from '../api'
import type { DiscGeometryPreset } from '../types'
import { asVolumeLabel, type HoloDataArea, type HoloScene } from './scene'

/** What `data_area::plan` says about the area (`DataSummary`). */
interface DataSummary { files: number; bytes: number; neededMm: number; outerMm: number; pictureLost: number; capacityBytes: number }

export function useDataRing(opts: {
  scene: Ref<HoloScene>
  /** The disc it is laid out on. */
  preset: () => DiscGeometryPreset
  radii: () => { inner: number; outer: number }
  pushHistory: () => void
}) {
  const { scene, pushHistory } = opts
  const dataSources = computed(() => scene.value.data?.sources ?? [])
  const dataSummary = ref<DataSummary | null>(null)
  const dataError = ref('')
  /** The ring may not be narrower than the files need, nor reach the rim. */
  const dataMinMm = computed(() => Math.ceil((dataSummary.value?.neededMm ?? opts.radii().inner) * 10) / 10)
  const dataMaxMm = computed(() => Math.floor(opts.radii().outer - 2))

  function setData(sources: HoloDataArea['sources'], outerMm: number | undefined) {
    pushHistory()
    scene.value.data = sources.length || outerMm != null ? { sources, ...(outerMm != null ? { outerMm } : {}) } : undefined
  }
  function addDataPaths(paths: string[]) {
    const have = new Set(dataSources.value.map((s) => s.path))
    const fresh = paths.filter((p) => !have.has(p))
    if (fresh.length) setData([...dataSources.value, ...fresh.map((path) => ({ path }))], scene.value.data?.outerMm)
  }
  async function addDataFiles() {
    addDataPaths(await pickDataSources())
  }
  async function addDataFolder() {
    const dir = await pickFolder()
    if (dir) addDataPaths([dir])
  }
  function removeDataSource(path: string) {
    setData(dataSources.value.filter((s) => s.path !== path), scene.value.data?.outerMm)
  }
  /** Automatic: the ring fits the files. Off: it starts where it is now, to be dragged wider. */
  function setDataAuto(auto: boolean) {
    const start = Math.max(dataMinMm.value, Math.round((dataSummary.value?.outerMm ?? opts.radii().inner + 3) * 10) / 10)
    setData([...dataSources.value], auto ? undefined : Math.min(start, dataMaxMm.value))
  }
  function setDataOuter(r: number) {
    if (scene.value.data) scene.value.data.outerMm = r
  }

  /** The disc's name from its field, which is left showing what the disc will carry. */
  function setVolumeLabel(field: HTMLInputElement) {
    const label = asVolumeLabel(field.value)
    field.value = label
    if (label === (scene.value.volumeLabel ?? '')) return
    pushHistory()
    scene.value.volumeLabel = label || undefined
  }

  let asked = 0
  watch(
    [() => JSON.stringify(scene.value.data ?? null), opts.preset],
    async () => {
      const data = scene.value.data
      const ask = ++asked
      if (!data) {
        dataSummary.value = null
        dataError.value = ''
        return
      }
      const preset = opts.preset()
      try {
        const now = await call<DataSummary | null>('holo_data_area', { data, preset })
        if (ask !== asked) return
        dataSummary.value = now
        dataError.value = ''
      } catch (e) {
        if (ask !== asked) return
        dataError.value = String(e)
        // A ring set by hand that the files outgrew: what they need still sets the slider's minimum.
        if (data.outerMm != null) {
          const fit = await call<DataSummary | null>('holo_data_area', { data: { sources: data.sources }, preset }).catch(() => null)
          if (ask === asked) dataSummary.value = fit
        }
      }
    },
    { immediate: true },
  )

  return { dataSources, dataSummary, dataError, dataMinMm, dataMaxMm, addDataFiles, addDataFolder, removeDataSource, setDataAuto, setDataOuter, setVolumeLabel }
}
