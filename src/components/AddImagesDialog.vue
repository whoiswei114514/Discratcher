<template>
  <UiDialog :title="t('images.title', { n: count })" @close="$emit('close')">
    <div class="ways" @keydown.escape="$emit('close')">
      <button ref="first" type="button" class="way" @click="$emit('pick', 'apart')">
        <!-- Three pictures of different things. -->
        <svg viewBox="0 0 200 88" aria-hidden="true">
          <g transform="translate(8 16)"><rect class="card" width="56" height="56" rx="5" /><circle class="soft" cx="40" cy="17" r="6" /><path class="full" d="M6 48 22 25l10 13 6-7 12 17Z" /></g>
          <g transform="translate(72 16)"><rect class="card" width="56" height="56" rx="5" /><path class="full" d="m28 11 5.3 10.7 11.8 1.7-8.5 8.3 2 11.8L28 38l-10.6 5.5 2-11.8-8.5-8.3 11.8-1.7Z" /></g>
          <g transform="translate(136 16)"><rect class="card" width="56" height="56" rx="5" /><circle class="full" cx="28" cy="21" r="9" /><path class="soft" d="M10 48a18 14 0 0 1 36 0Z" /></g>
        </svg>
        <span class="name">{{ t('images.apart') }}</span>
        <span class="small muted">{{ t('images.apartHint') }}</span>
      </button>
      <button type="button" class="way" :disabled="tooMany" @click="$emit('pick', 'sequence')">
        <!-- A stack of see-through frames, the first at the back: in each the ball has rolled further. -->
        <svg viewBox="0 0 200 88" aria-hidden="true">
          <g v-for="(ball, k) in BALLS" :key="k">
            <rect class="sheet" :x="24 + 9 * k" :y="4 + 6 * k" width="125" height="62" rx="5" />
            <circle class="full" :cx="ball.x" cy="46" r="10" :opacity="ball.opacity" />
          </g>
          <path class="ground" d="M58 56.5h84" />
        </svg>
        <span class="name">{{ t('images.sequence') }}</span>
        <span class="small muted">{{ tooMany ? t('holo.framesTooMany', { n: MAX_ANIMATION_FRAMES }) : t('images.sequenceHint') }}</span>
      </button>
    </div>
    <template #actions>
      <UiButton variant="ghost" @click="$emit('close')">{{ t('common.cancel') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script lang="ts">
/** What several pictures added at once are: pictures of their own, or the frames of one animation. */
export type ImagesAs = 'apart' | 'sequence'
</script>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { MAX_ANIMATION_FRAMES } from '../holo/animation'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'

const props = defineProps<{ count: number }>()
defineEmits<{ close: []; pick: [as: ImagesAs] }>()
const tooMany = computed(() => props.count > MAX_ANIMATION_FRAMES)

const BALLS = [{ x: 67, opacity: 0.25 }, { x: 89, opacity: 0.45 }, { x: 111, opacity: 0.7 }, { x: 133, opacity: 1 }]
const first = ref<HTMLButtonElement | null>(null)
onMounted(() => first.value?.focus())
</script>

<style scoped>
.ways { display: grid; grid-template-columns: 1fr 1fr; gap: var(--oc-space-sm); }
.way { display: flex; flex-direction: column; gap: var(--oc-space-2xs); padding: var(--oc-space-md); border: 1px solid var(--oc-border-default); border-radius: var(--oc-radius-surface); background: transparent; text-align: left; transition: border-color var(--oc-duration-quick) var(--oc-ease), background-color var(--oc-duration-quick) var(--oc-ease); }
.way:hover:not(:disabled) { border-color: var(--oc-accent); background: var(--oc-bg-hover); }
.way:focus-visible { outline: none; box-shadow: var(--oc-focus-ring); }
.way:disabled { cursor: default; }
.way:disabled svg, .way:disabled .name { opacity: var(--oc-opacity-disabled); }
.name { color: var(--oc-fg-strong); font-weight: 600; }
svg { width: 100%; margin-bottom: var(--oc-space-xs); }
.card { fill: var(--oc-bg-surface); stroke: var(--oc-border-strong); }
.sheet { fill: var(--oc-accent); fill-opacity: 0.08; stroke: var(--oc-border-strong); }
.full { fill: var(--oc-accent); }
.soft { fill: var(--oc-accent); opacity: 0.4; }
.ground { stroke: var(--oc-border-strong); }
</style>
