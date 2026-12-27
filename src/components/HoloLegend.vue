<template>
  <div class="legend small muted" aria-hidden="true">
    <Transition name="zone-name" mode="out-in">
      <span v-if="graded" :key="zones" class="legend-name">{{ t(zones === 'colour' ? 'holo.legendColour' : 'holo.legendDepth') }}</span>
    </Transition>
    <span class="scale" :class="{ 'one-col': !graded }">
      <template v-if="graded">
        <i class="ramp" />
        <i class="unusable" />
      </template>
      <i class="cropped" />
      <template v-if="graded">
        <span>{{ t('holo.legendGood') }}</span>
        <span>{{ t('holo.legendFair') }}</span>
        <span>{{ t('holo.legendPoor') }}</span>
        <span>{{ t('holo.legendNone') }}</span>
      </template>
      <span>{{ t('holo.crop') }}</span>
    </span>
  </div>
</template>

<script setup lang="ts">
// What the zones drawn on the disc mean.
import { computed } from 'vue'
import type { ZoneKind } from '../holo/usability'
import { t } from '../i18n'

const props = defineProps<{ zones: ZoneKind }>()
const graded = computed(() => props.zones === 'depth' || props.zones === 'colour')
</script>

<style scoped>
.legend { display: flex; align-items: flex-start; gap: var(--oc-space-sm); }
.legend-name { line-height: 8px; }
.zone-name-enter-active, .zone-name-leave-active { transition: opacity 300ms var(--oc-ease), transform 300ms var(--oc-ease); }
.zone-name-enter-from { opacity: 0; transform: translateY(3px); }
.zone-name-leave-to { opacity: 0; transform: translateY(-3px); }
@media (prefers-reduced-motion: reduce) { .zone-name-enter-active, .zone-name-leave-active { transition: none; } }
.scale { display: grid; grid-template-columns: repeat(3, 44px) 52px 64px; row-gap: var(--oc-space-2xs); text-align: center; white-space: nowrap; }
.scale.one-col { grid-template-columns: 64px; }
.ramp, .unusable, .cropped { height: 8px; }
/* As the zones are drawn (usability.ts): good, fair and poor, the accent and then its hue turned by
   half of ZONE_HUE_TURN_DEG and all of it, each fading into the next where they meet. */
.ramp { grid-column: span 3; border-radius: var(--oc-radius-pill) 0 0 var(--oc-radius-pill); background: linear-gradient(in oklch 90deg, oklch(from var(--oc-accent) l c h / 0.85) 0% 25%, oklch(from var(--oc-accent) l c calc(h + 40) / 0.6) 42% 58%, oklch(from var(--oc-accent) l c calc(h + 80) / 0.35) 75% 100%), var(--oc-3d-disc-face); }
.unusable { border-radius: 0 var(--oc-radius-pill) var(--oc-radius-pill) 0; background: repeating-linear-gradient(45deg, var(--oc-zone-hatch) 0 1px, var(--oc-zone-ground) 1px 4px); }
/* The crop's outline on the disc. */
.cropped { box-sizing: border-box; margin: 0 var(--oc-space-sm); border: 1px dashed color-mix(in srgb, var(--oc-accent) 90%, transparent); border-radius: 2px; }
</style>
