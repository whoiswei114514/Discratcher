<template>
  <div class="start page-flow">
    <div class="flow">
      <h1>{{ t('holo.title') }}</h1>
      <section class="group">
        <div class="small muted">{{ t('holo.newDesign') }}</div>
        <div class="row">
          <UiButton variant="solid" :icon="mdiPlus" @click="$emit('create')">{{ t('holo.newDesign') }}</UiButton>
          <UiButton variant="soft" :icon="mdiFolderOpenOutline" @click="$emit('browse')">{{ t('holo.openFolder') }}</UiButton>
        </div>
      </section>
      <section class="group">
        <div class="small muted">{{ t('holo.recent') }}</div>
        <div v-if="recentDesigns.length" class="stage-list">
          <div
            v-for="(r, i) in recentDesigns"
            :key="r.dir"
            class="stage-row"
            :role="r.found ? 'button' : undefined"
            :tabindex="r.found ? 0 : undefined"
            @click="r.found && $emit('open', r.dir)"
            @keydown.enter.self="r.found && $emit('open', r.dir)"
          >
            <span class="lead" :class="{ missing: !r.found, pictured: r.found && r.thumb }">
              <!-- As designed, and turning over to its solved look, row after row down the list. -->
              <span v-if="r.found && r.thumb" class="card" :class="{ turns: r.thumbSeen }" :style="{ '--row': i }">
                <img class="face" :src="r.thumb" alt="" />
                <img v-if="r.thumbSeen" class="face back" :src="r.thumbSeen" alt="" />
              </span>
              <UiIcon v-else :path="r.found ? mdiFolderOutline : mdiFolderAlertOutline" />
            </span>
            <div class="lines">
              <div class="ellipsis">{{ fileName(r.dir) }}</div>
              <div class="meta">
                <span v-if="!r.found" class="said missing">{{ t('holo.notFound') }}</span>
                <span class="selectable" :data-tooltip="r.dir" data-tooltip-overflow>{{ r.dir }}</span>
              </div>
            </div>
            <UiMenuButton :icon="mdiDotsHorizontal" :label="t('models.more')" :actions="menuOf(r)" />
            <UiButton v-if="!r.found" icon-only variant="solid" :icon="mdiFolderSearchOutline" :aria-label="t('holo.relocate')" @click.stop="relocate(r)" />
          </div>
        </div>
        <p v-else class="small muted">{{ t('holo.noRecent') }}</p>
      </section>
    </div>
  </div>
</template>

<script setup lang="ts">
// The designer with nothing open: a new design, a folder to open, or one opened or saved before.
import { mdiClose, mdiDotsHorizontal, mdiFolderAlertOutline, mdiFolderOpenOutline, mdiFolderOutline, mdiFolderSearchOutline, mdiPlus } from '@mdi/js'
import { pickDesign, revealPath, type RecentDesign } from '../api'
import { forgetRecent, recentDesigns, relocateRecent } from '../holo/recents'
import { t } from '../i18n'
import { fileName } from '../layers'
import { notifyError } from '../notices'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'
import UiMenuButton, { type MenuItem } from './UiMenuButton.vue'

/** `browse` picks a folder to open; `open` is a design in a folder already known. */
const emit = defineEmits<{ create: []; browse: []; open: [dir: string] }>()

const mac = navigator.userAgent.includes('Mac')
const attempt = (act: () => Promise<unknown>) => void act().catch((e) => notifyError(String(e)))

/** A recent design's lesser actions, behind its "more" button. */
function menuOf(r: RecentDesign): MenuItem[] {
  const items: MenuItem[] = []
  if (r.found) items.push({ key: 'reveal', title: t(mac ? 'holo.revealMac' : 'holo.reveal'), icon: mdiFolderSearchOutline, run: () => attempt(() => revealPath(r.dir)) })
  items.push({ key: 'forget', title: t('holo.forgetRecent'), icon: mdiClose, run: () => attempt(() => forgetRecent(r.dir)) })
  return items
}
/** Point a moved design at its new folder, then open it there. */
function relocate(r: RecentDesign) {
  attempt(async () => {
    const dir = await pickDesign()
    if (!dir) return
    await relocateRecent(r.dir, dir)
    emit('open', dir)
  })
}
</script>

<style scoped>
.start { flex: 1; min-width: 0; }
.group { display: flex; flex-direction: column; gap: var(--oc-space-xs); }
.lead.missing, .said.missing { color: var(--oc-fg-warning); }
/* A design's own picture, two discs on nothing, in place of the folder. */
.lead.pictured { background: none; perspective: 160px; }
/* A card with the design on the front and its solved look on the back: it holds, turns over about
   its "/" diagonal, holds, and turns again, each row a little after the one above, so the turn runs
   down the list. The axis runs from bottom left to top right; y points down. */
.card { position: relative; width: 100%; height: 100%; transform-style: preserve-3d; }
.card.turns { animation: turn-over 9s var(--oc-ease) infinite; animation-delay: calc(var(--row) * 180ms); }
.card .face { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: contain; backface-visibility: hidden; }
.card .face.back { transform: rotate3d(1, -1, 0, 180deg); }
@keyframes turn-over {
  0%, 42% { transform: rotate3d(1, -1, 0, 0deg); }
  50%, 92% { transform: rotate3d(1, -1, 0, 180deg); }
  100% { transform: rotate3d(1, -1, 0, 360deg); }
}
@media (prefers-reduced-motion: reduce) { .card.turns { animation: none; } }
</style>
