<template>
  <Transition name="join">
    <div v-if="mcpDemo || (mcpNow?.enabled && (recent || held))" class="slot" @pointerenter="held = true" @pointerleave="held = false" @focusin="held = true" @focusout="held = false">
      <button type="button" class="dots" :class="[look, { failed: mcpDemo ? mcpDemo.failed : failed }]" :aria-label="t('mcp.log')" aria-describedby="mcp-log">
        <i v-for="i in 9" :key="i" :style="{ '--at': look ? BEATS[look][i - 1] : 0 }" />
      </button>
      <div v-if="mcpLog.length" id="mcp-log" class="reach">
        <div class="card">
          <span class="small muted">{{ t('mcp.log') }}</span>
          <ol>
            <li v-for="r in mcpLog" :key="r.id">
              <span class="mono muted">{{ clock(r.at) }}</span>
              <span class="what">
                {{ t(`mcp.tool.${r.name}`) }}<span v-if="r.times > 1" class="muted"> ×{{ r.times }}</span>
                <span v-if="r.error" class="small muted why">{{ r.error }}</span>
              </span>
              <span class="mono" :class="r.error ? 'bad' : 'muted'">{{ r.ms == null ? t('mcp.running') : r.error ? t('mcp.failed') : took(r.ms) }}</span>
            </li>
          </ol>
        </div>
      </div>
    </div>
  </Transition>
</template>

<script setup lang="ts">
// Nine dots that join the rail while an agent uses the app and move as it works, each kind of
// work its own way; on hover, what it has done since the app was opened.
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { t } from '../i18n'
import { mcpDemo, mcpLog, mcpNow, type McpKind } from '../mcp'

/** When each dot has its turn in a round, as a share of it, row by row. */
const BEATS: Record<McpKind, number[]> = {
  // Read across, corner to corner.
  view: [0, 0.15, 0.3, 0.15, 0.3, 0.45, 0.3, 0.45, 0.6],
  // Spreading from the middle.
  edit: [0.5, 0.3, 0.5, 0.3, 0, 0.3, 0.5, 0.3, 0.5],
  // Line after line.
  render: [0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8],
  // Filling up from the bottom.
  files: [0.5, 0.5, 0.5, 0.25, 0.25, 0.25, 0, 0, 0],
  // One half, then the other.
  prepare: [0, 0.5, 0, 0.5, 0, 0.5, 0, 0.5, 0],
  // Round and round, as the disc turns; the middle stays lit.
  disc: [0, 0.125, 0.25, 0.875, 0, 0.375, 0.75, 0.625, 0.5],
}
/** Most calls are over before they could be seen: a round is always finished, ms. */
const SHOWN_MS = 1400
/** An agent thinks between calls, and looks at a running job every half minute at most: it is still at it for this long, ms. */
const STAYS_MS = 30_000

const lit = ref<McpKind | null>(null)
const look = computed(() => (mcpDemo.value ? mcpDemo.value.kind : lit.value))
const failed = ref(false)
const recent = ref(false)
/** Being read: it stays until let go. */
const held = ref(false)
const newest = computed(() => mcpLog.value.find((r) => r.ms == null) ?? mcpLog.value[0])
let since = 0
let timer = 0
let leaving = 0
watch(() => [newest.value?.id, newest.value?.times, newest.value?.ms] as const, () => {
  const r = newest.value
  if (!r) return
  clearTimeout(timer)
  clearTimeout(leaving)
  recent.value = true
  if (lit.value !== r.kind) {
    lit.value = r.kind
    since = Date.now()
  }
  failed.value = !!r.error
  if (r.ms == null) return
  leaving = window.setTimeout(() => (recent.value = false), STAYS_MS)
  timer = window.setTimeout(() => ((lit.value = null), (failed.value = false)), Math.max(SHOWN_MS / 2, SHOWN_MS - (Date.now() - since)))
})
onBeforeUnmount(() => {
  clearTimeout(timer)
  clearTimeout(leaving)
})

const took = (ms: number) => (ms < 100 ? '<0.1 s' : `${(ms / 1000).toFixed(1)} s`)
const clock = (at: number) => new Date(at).toLocaleTimeString([], { hour12: false })
</script>

<style scoped>
.slot { position: relative; flex: none; width: var(--oc-size-lg); height: var(--oc-size-lg); margin-bottom: var(--oc-space-xs); }
/* It joins and leaves the rail as its pages do. */
.join-enter-active, .join-leave-active { overflow: hidden; transition: height var(--oc-duration-layout) var(--oc-ease), margin-bottom var(--oc-duration-layout) var(--oc-ease), opacity var(--oc-duration-layout) var(--oc-ease); }
.join-enter-from, .join-leave-to { height: 0; margin-bottom: 0; opacity: 0; }
.dots { width: 100%; height: var(--oc-size-lg); display: grid; grid-template-columns: repeat(3, 4px); place-content: center; gap: 4px; padding: 0; border: 0; border-radius: var(--oc-radius-control); background: transparent; color: var(--oc-fg-subtle); }
.slot:hover .dots { background: var(--oc-bg-hover); }
.dots i { width: 4px; height: 4px; border-radius: 50%; background: currentColor; transition: background-color var(--oc-duration) var(--oc-ease); }
.dots:is(.view, .edit, .render, .files, .prepare, .disc) { color: var(--oc-fg-accent); --round: 1.4s; }
.dots.disc { --round: 0.8s; }
.dots.failed { color: var(--oc-fg-danger); }
.dots:is(.view, .edit, .render, .files, .prepare, .disc) i { animation: beat var(--round) var(--oc-ease) infinite both; animation-delay: calc(var(--at) * var(--round) - var(--round)); }
.dots.disc i:nth-child(5) { animation: none; }
@keyframes beat {
  0%, 70%, 100% { opacity: 0.25; transform: scale(0.85); }
  25% { opacity: 1; transform: scale(1.25); }
}
/* It reaches the dots, so the pointer can go over to it. */
.reach { position: absolute; left: 100%; bottom: 0; z-index: 999; padding-left: var(--oc-space-md); visibility: hidden; opacity: 0; transition: opacity var(--oc-duration) var(--oc-ease), visibility var(--oc-duration); }
.slot:hover .reach, .dots:focus-visible + .reach { visibility: visible; opacity: 1; }
.card { width: 320px; max-height: min(360px, 60vh); display: flex; flex-direction: column; gap: var(--oc-space-xs); padding: var(--oc-space-md); border-radius: var(--oc-radius-surface); background: var(--oc-bg-glass); box-shadow: var(--oc-glass-edge), var(--oc-shadow-lg); backdrop-filter: blur(var(--oc-glass-blur)); }
ol { min-height: 0; margin: 0; padding: 0; overflow-y: auto; list-style: none; display: flex; flex-direction: column; gap: var(--oc-space-xs); }
li { display: flex; align-items: baseline; gap: var(--oc-space-sm); }
li .mono { flex: none; font-size: 11px; }
.what { flex: 1; min-width: 0; }
.bad { color: var(--oc-fg-danger); }
.why { display: block; overflow-wrap: anywhere; }
@media (prefers-reduced-motion: reduce) { .dots i { animation: none !important; } .reach, .join-enter-active, .join-leave-active { transition: none; } }
</style>
