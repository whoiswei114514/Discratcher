// Ported from OpenCard (Apache-2.0), features/notifications/titlebarNotices.ts.
import { mdiAlertCircleOutline, mdiAlertOutline, mdiCheck } from '@mdi/js'
import { readonly, ref } from 'vue'
import { recordDiag, recordFailure } from './diag'
import { reportable } from './reportable'

export type NoticeTone = 'success' | 'warning' | 'danger'
export interface Notice {
  id: number
  tone: NoticeTone
  icon: string
  message: string
  /** An error worth an issue, so its line offers to report it. */
  report: boolean
}

const HISTORY_LIMIT = 50
const list = ref<Notice[]>([])
let nextId = 1

function add(tone: NoticeTone, icon: string, message: string) {
  // The same thing said again straight away is not news: a retry failing the same way.
  if (list.value[list.value.length - 1]?.message === message) return
  list.value = [...list.value.slice(-(HISTORY_LIMIT - 1)), { id: nextId++, tone, icon, message, report: tone === 'danger' && reportable(message) }]
}

export const notifySuccess = (message: string) => add('success', mdiCheck, message)
export const notifyWarning = (message: string) => {
  add('warning', mdiAlertOutline, message)
  recordDiag('notice', 'warning', { message })
}
export const notifyError = (message: string) => {
  add('danger', mdiAlertCircleOutline, message)
  recordFailure('notice', message)
}
export const notices = readonly(list)
