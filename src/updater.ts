import { getVersion } from '@tauri-apps/api/app'
import { isTauri } from '@tauri-apps/api/core'
import { relaunch } from '@tauri-apps/plugin-process'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { ref, shallowRef } from 'vue'
import { t } from './i18n'
import { notifyError, notifySuccess } from './notices'
import { useProcess, type StepContext } from './stores/process'

const STARTUP_DELAY_MS = 5000
const DOWNLOAD_SECONDS = 60
const INSTALL_SECONDS = 10

export const canCheckUpdate = isTauri()
export const appVersion = ref('')
export const checking = ref(false)
/** A newer release, once one has been found. */
export const update = shallowRef<Update | null>(null)
/** Whether its notes are being shown, to download it or not. */
export const notesOpen = ref(false)

/**
 * A release's notes in `lang`, made fit to read here: the release's own notes in that language
 * (`notesByLocale`, written by the release workflow) or else its one set; the version line on
 * top and the install hint under the closing rule left off, and bullets split out.
 */
export function releaseNotes(next: Update, lang: string): { text: string; bullet: boolean }[] {
  const by = next.rawJson.notesByLocale
  const own = by && typeof by === 'object' ? (by as Record<string, unknown>) : {}
  const base = (c: string) => c.split('-')[0].toLowerCase()
  const match = own[lang] ?? Object.entries(own).find(([c]) => base(c) === base(lang))?.[1]
  const version = next.version
  const lines = (typeof match === 'string' ? match : (next.body ?? '')).split('\n')
  const rule = lines.findIndex((l) => /^\s*-{3,}\s*$/.test(l))
  return (rule < 0 ? lines : lines.slice(0, rule))
    .map((l) => l.trim())
    .filter((l, i) => l && !(i === 0 && l.replace(/^v/, '') === version))
    .map((l) => (/^[-*] /.test(l) ? { text: l.slice(2), bullet: true } : { text: l, bullet: false }))
}

/** The user asking gets an answer either way; the check at startup stays silent. */
export async function checkForUpdate(manual = false) {
  if (!isTauri() || checking.value) return
  checking.value = true
  try {
    update.value = await check()
    if (manual && !update.value) notifySuccess(t('update.latest'))
    // Asked for, a newer release shows its notes at once.
    if (manual && update.value) notesOpen.value = true
  } catch (e) {
    if (manual) notifyError(t('update.failed', { e: String(e) }))
  } finally {
    checking.value = false
  }
}

/**
 * In development there is no release to find, so one is made up to see the button, the notes and
 * the steps; it downloads nothing and installs nothing.
 */
function previewUpdate() {
  const notes = (lines: string[]) => lines.map((l) => `- ${l}`).join('\n')
  update.value = {
    version: '1.7.31',
    body: notes(['A sample note.', 'This release is made up for development.']),
    rawJson: {
      notesByLocale: {
        'zh-CN': notes(['示例更新说明。', '这个版本是开发模式下虚构的，用来预览更新流程。']),
        en: notes(['A sample note.', 'This release is made up for development, to preview updating.']),
      },
    },
    async download(onEvent?: (e: { event: string; data: { contentLength?: number; chunkLength: number } }) => void) {
      const total = 100
      onEvent?.({ event: 'Started', data: { contentLength: total, chunkLength: 0 } })
      for (let got = 0; got < total; got += 10) {
        await new Promise((r) => setTimeout(r, 200))
        onEvent?.({ event: 'Progress', data: { chunkLength: 10 } })
      }
    },
    async install() {},
  } as unknown as Update
}

export async function startUpdater() {
  if (import.meta.env.DEV) previewUpdate()
  if (!isTauri()) return
  appVersion.value = await getVersion()
  if (!import.meta.env.DEV) window.setTimeout(() => void checkForUpdate(), STARTUP_DELAY_MS)
}

async function download(next: Update, ctx: StepContext) {
  let total = 0
  let received = 0
  await next.download((e) => {
    if (e.event === 'Started') total = e.data.contentLength ?? 0
    if (e.event === 'Progress') {
      received += e.data.chunkLength
      if (total) ctx.report((received / total) * 100)
    }
  })
}

/** Installing is its own step, so stopping during the download leaves this version in place. */
export function installUpdate() {
  const next = update.value
  if (!next) return
  useProcess().open({
    title: () => t('update.title', { version: next.version }),
    note: () => t('update.note'),
    writes: false,
    version: next.version,
    steps: [
      { label: () => t('update.download'), estimate: () => DOWNLOAD_SECONDS, run: (ctx) => download(next, ctx) },
      { label: () => t('update.install'), estimate: () => INSTALL_SECONDS, run: () => next.install() },
    ],
    // The made-up release of development is not restarted into.
    onDone: () => void (import.meta.env.DEV ? notifySuccess(t('update.previewDone')) : relaunch()),
  })
}
