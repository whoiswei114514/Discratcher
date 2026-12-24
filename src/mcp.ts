// The page's side of the door for an AI assistant (`src-tauri/src/mcp.rs`): each call is handed
// to the designer's tools and answered. The designer is loaded for the first call that needs it.
import { ref, shallowRef } from 'vue'
import { call, on } from './api'

export interface McpState {
  enabled: boolean
  running: boolean
  url: string
  token: string
  trouble: string | null
}

export const mcpState = () => call<McpState>('mcp_state')
/** `renew` makes a new token: what was set up with the old one is shut out. */
export const mcpEnable = (on: boolean, renew = false) => call<McpState>('mcp_enable', { on, renew })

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

interface Call { id: number; name: string; args: Record<string, unknown> | null }

async function answer(c: Call) {
  try {
    const run = (await tools())[c.name]
    if (!run) throw `Unknown tool: ${c.name}`
    await call('mcp_reply', { id: c.id, result: { content: await run(c.args ?? {}) } })
  } catch (e) {
    await call('mcp_reply', { id: c.id, error: e instanceof Error ? e.message : String(e) })
  }
}

/** One call at a time, in the order they came: each sees what the one before it did. */
let last: Promise<void> = Promise.resolve()
export function listenForAssistant() {
  void on<Call>('mcp://call', (c) => {
    last = last.then(() => answer(c)).catch(() => {})
  })
}
