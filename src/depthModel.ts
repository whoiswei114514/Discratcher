// The depth model that gives a picture parallax: installed only by those who want it, since it is
// larger than the app. Downloaded or taken from a file, on the one screen every long job runs on.
import { ref } from 'vue'
import { call, CANCELLED } from './api'
import { t } from './i18n'
import { useProcess } from './stores/process'

/** The published model's size, for the words that offer it. */
export const DEPTH_MODEL_MB = 95
/** At a few MB a second; the page's own estimate takes over once it moves. */
const DOWNLOAD_SECONDS = 40

/** The installed model's size in bytes; null without one, undefined until asked. */
export const depthModel = ref<number | null>()

export async function readDepthModel(): Promise<boolean> {
  depthModel.value = await call<number | null>('depth_model').catch(() => null)
  return !!depthModel.value
}

/** Install it from the file `from`, or by download; `then` runs back on the page it was asked from. */
export function installDepthModel(from: string | null, then?: () => void) {
  const p = useProcess()
  p.open({
    title: () => t('depth.installTitle'),
    note: () => t(from ? 'depth.installFile' : 'depth.installNote', { n: DEPTH_MODEL_MB }),
    writes: false,
    doneMessage: () => t('depth.installed'),
    steps: [{
      label: () => t(from ? 'depth.checking' : 'depth.downloading'),
      estimate: () => (from ? 3 : DOWNLOAD_SECONDS),
      run: async () => {
        await call('depth_model_install', { from })
        if (p.stopping) throw CANCELLED
        await readDepthModel()
      },
    }],
    onDone: () => {
      if (!then) return
      p.close()
      then()
    },
  })
}

export async function removeDepthModel() {
  await call('depth_model_remove')
  await readDepthModel()
}
