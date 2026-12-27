// The page's side of the door for an AI assistant (`src-tauri/src/mcp.rs`): each call is handed
// to the designer's tools and answered. The designer is loaded for the first call that needs it.
import { ref, shallowRef } from 'vue'
import { call, on } from './api'

/** What the user lets an assistant do; all but rendering need viewing. */
export interface McpAllow { view: boolean; edit: boolean; render: boolean; files: boolean; prepare: boolean; disc: boolean }

export interface McpState {
  enabled: boolean
  running: boolean
  port: number
  defaultPort: number
  url: string
  allow: McpAllow
  trouble: string | null
}

/** The server as last heard of, for the settings and the rail. */
export const mcpNow = ref<McpState | null>(null)

export const mcpState = () => call<McpState>('mcp_state')
export const mcpEnable = (on: boolean) => call<McpState>('mcp_enable', { on })
export const mcpPort = (port: number) => call<McpState>('mcp_port', { port })
export const mcpAllow = (allow: McpAllow) => call<McpState>('mcp_allow', { allow })

/** What an assistant is given back: words and pictures. */
export type Content = { type: 'text'; text: string } | { type: 'image'; data: string; mimeType: string }
export type AiTools = Record<string, (args: Record<string, unknown>) => Promise<Content[]>>

/** The designer's tools, once it is on the page. */
export const designerTools = shallowRef<AiTools | null>(null)
/** Asked for by a call while the designer has not been visited: the app then loads it. */
export const designerWanted = ref(false)

const LOAD_WAIT_MS = 15000
async function tools(): Promise<AiTools> {
  designerWanted.value = true
  for (const until = Date.now() + LOAD_WAIT_MS; !designerTools.value; ) {
    if (Date.now() > until) throw 'The designer did not open'
    await new Promise((r) => setTimeout(r, 50))
  }
  return designerTools.value
}

/** The kinds of work, by the switch that allows each. */
export type McpKind = keyof McpAllow
const KINDS: Record<string, McpKind> = {
  get_design: 'view', get_setup: 'view', list_calibrations: 'view', get_job: 'view',
  render: 'render', export_render: 'render',
  list_designs: 'files', open_design: 'files', save_design: 'files', export_iso: 'files',
  use_calibration: 'prepare', prepare_burn: 'prepare',
  burn_disc: 'disc', erase_disc: 'disc', eject_disc: 'disc', measure_disc: 'disc', stop_job: 'disc',
}
/** One thing an assistant did. `ms` is null while it is still at it. */
export interface McpRecord { id: number; name: string; kind: McpKind; at: number; ms: number | null; error: string; times: number }
/** Dev builds: a look of the rail's dots to show, whatever really goes on. */
export const mcpDemo = shallowRef<{ kind: McpKind | null; failed?: boolean } | null>(null)
/** What was done since the app was opened, newest first. */
export const mcpLog = ref<McpRecord[]>([])
const LOG_LENGTH = 100
/** Notes that `name` begins; gives what to call when it is over. */
function noted(name: string) {
  const at = Date.now()
  const last = mcpLog.value[0]
  // Asking the same again and again, as for a job's progress, is one line.
  const same = last?.name === name && last.ms != null && !last.error
  if (same) Object.assign(last, { at, ms: null, times: last.times + 1 })
  else mcpLog.value = [{ id: (last?.id ?? 0) + 1, name, kind: KINDS[name] ?? 'edit', at, ms: null, error: '', times: 1 }, ...mcpLog.value].slice(0, LOG_LENGTH)
  const now = mcpLog.value[0]
  return (error = '') => void Object.assign(now, { ms: Date.now() - at, error })
}

interface Call { id: number; name: string; args: Record<string, unknown> | null }

async function answer(c: Call) {
  const over = noted(c.name)
  try {
    const run = (await tools())[c.name]
    if (!run) throw `Unknown tool: ${c.name}`
    const content = await run(c.args ?? {})
    over()
    await call('mcp_reply', { id: c.id, result: { content } })
  } catch (e) {
    const error = e instanceof Error ? e.message : String(e)
    over(error)
    await call('mcp_reply', { id: c.id, error })
  }
}

/** These change nothing another call is at work on, and cannot wait behind a render: stopping least of all. */
const AT_ONCE = ['get_job', 'stop_job']
/** One call at a time, in the order they came: each sees what the one before it did. */
let last: Promise<void> = Promise.resolve()
export function listenForAssistant() {
  void mcpState().then((m) => (mcpNow.value = m)).catch(() => {})
  void on<Call>('mcp://call', (c) => {
    if (AT_ONCE.includes(c.name)) void answer(c).catch(() => {})
    else last = last.then(() => answer(c)).catch(() => {})
  })
}
