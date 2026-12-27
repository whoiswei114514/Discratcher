<template>
  <div class="loading" :class="{ bare }" role="status" aria-live="polite" aria-busy="true">
    <span class="spin" aria-hidden="true" />
    <span v-if="!bare">{{ label }}</span>
    <div v-if="progress" class="track" role="progressbar" :aria-label="label" aria-valuemin="0" :aria-valuemax="progress.total" :aria-valuenow="progress.done">
      <i :style="{ transform: `scaleX(${progress.done / Math.max(1, progress.total)})` }" />
    </div>
  </div>
</template>

<script setup lang="ts">
// Something is being read: a turning ring, a few words, and with `progress` how much of it is done.
// Everything that moves is a transform, so it keeps moving while the page itself is busy.
/** Steps done of all there are. Pass one reactive object, so a step redraws this and not the page round it. */
export interface Loading { done: number; total: number }
defineProps<{ label: string; progress?: Loading | null; /** Without a card or the words, on one line beside something that says them. */ bare?: boolean }>()
</script>

<style scoped>
/* Seen only once it has taken a moment, so that a quick one does not flash. */
.loading { width: 200px; display: flex; flex-direction: column; align-items: center; gap: var(--oc-space-sm); padding: var(--oc-space-lg); border-radius: var(--oc-radius-surface); background: var(--oc-bg-surface); box-shadow: inset 0 0 0 1px var(--oc-border-muted), var(--oc-shadow-md); animation: appear 160ms var(--oc-ease) 120ms both; }
.loading.bare { width: auto; flex: 1; flex-direction: row; padding: 0; background: none; box-shadow: none; }
.spin { flex: none; width: 24px; height: 24px; border: 2.5px solid var(--oc-bg-input); border-top-color: var(--oc-accent); border-radius: 50%; will-change: transform; animation: spin var(--oc-duration-spin) linear infinite; }
.track { width: 100%; height: 3px; border-radius: var(--oc-radius-pill); background: var(--oc-bg-input); overflow: hidden; }
.bare .spin { width: 16px; height: 16px; border-width: 2px; }
.bare .track { width: auto; flex: 1; margin-right: var(--oc-space-md); }
.track > i { display: block; height: 100%; border-radius: inherit; background: var(--oc-accent); transform-origin: left; will-change: transform; transition: transform var(--oc-duration) var(--oc-ease); }
@keyframes appear { from { opacity: 0; } }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .spin { animation-duration: calc(var(--oc-duration-spin) * 3); } }
</style>
