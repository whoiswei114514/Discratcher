<template>
  <UiDialog :title="t('video.title')" @close="$emit('close')">
    <div ref="screen" class="screen">
      <span v-if="error" class="small field-error">{{ error }}</span>
      <span v-else-if="!video" class="small muted">{{ t('video.opening') }}</span>
    </div>
    <p class="small muted">{{ t('video.hint') }}</p>
    <template v-if="video && clip">
      <UiSlider :model-value="clip.startS" :label="t('video.start')" :min="0" :max="round(video.durationS)" :step="STEP_S" :format="seconds" @update:model-value="setStart" />
      <UiSlider :model-value="clip.endS" :label="t('video.end')" :min="0" :max="round(video.durationS)" :step="STEP_S" :format="seconds" @update:model-value="setEnd" />
      <UiAdvanced>
        <UiSlider :model-value="frames" :label="t('video.frames')" :min="2" :max="MAX_ANIMATION_FRAMES" :step="1" :format="(n) => String(n)" @update:model-value="picked = $event" />
      </UiAdvanced>
    </template>
    <template #actions>
      <UiButton variant="ghost" @click="$emit('close')">{{ t('common.cancel') }}</UiButton>
      <UiButton variant="solid" :disabled="!video" @click="add">{{ t('video.add') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
// Which part of a video becomes a tilt animation. The whole of it to begin with: adding it as it
// is takes one click.
import { computed, onBeforeUnmount, onMounted, ref, shallowRef } from 'vue'
import { MAX_ANIMATION_FRAMES } from '../holo/animation'
import { framesIn, MIN_CLIP_S, openVideo, park, seek, type OpenVideo, type VideoClip } from '../holo/video'
import { t } from '../i18n'
import UiAdvanced from './UiAdvanced.vue'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'
import UiSlider from './UiSlider.vue'

const props = defineProps<{ path: string }>()
const emit = defineEmits<{ close: []; /** The video goes with it, still open: whoever takes it closes it. */ add: [video: OpenVideo, clip: VideoClip] }>()

const STEP_S = 0.05
const round = (s: number) => Math.max(STEP_S, Math.floor(s / STEP_S) * STEP_S)
const seconds = (s: number) => t('video.seconds', { n: s.toFixed(2) })

const screen = ref<HTMLElement | null>(null)
const video = shallowRef<OpenVideo | null>(null)
const clip = ref<Omit<VideoClip, 'frames'> | null>(null)
/** As many frames as the user asks for; until then, as suit the part's length. */
const picked = ref<number | null>(null)
const frames = computed(() => picked.value ?? (clip.value ? framesIn(clip.value.endS - clip.value.startS) : 0))
const error = ref('')
let gone = false

onMounted(async () => {
  try {
    const v = await openVideo(props.path)
    if (gone) return v.close()
    video.value = v
    clip.value = { startS: 0, endS: round(v.durationS) }
    v.el.style.cssText = ''
    screen.value?.append(v.el)
  } catch (e) {
    error.value = String(e)
  }
})
onBeforeUnmount(() => {
  gone = true
  video.value?.close()
})

let seeking = false
let wanted = 0
/** The moment being set is the one shown; a drag asks for more than can be sought, so the last is. */
async function show(at: number) {
  wanted = at
  if (seeking) return
  seeking = true
  try {
    for (let shown = -1; video.value && shown !== wanted; ) {
      shown = wanted
      await seek(video.value.el, Math.max(0, Math.min(shown, video.value.durationS - 0.01)))
    }
  } catch {
    // Only the picture beside the sliders; taking the frames says what is wrong.
  } finally {
    seeking = false
  }
}
function setStart(v: number) {
  const c = clip.value!
  c.startS = Math.min(v, round(video.value!.durationS) - MIN_CLIP_S)
  c.endS = Math.max(c.endS, c.startS + MIN_CLIP_S)
  void show(c.startS)
}
function setEnd(v: number) {
  const c = clip.value!
  c.endS = Math.max(v, MIN_CLIP_S)
  c.startS = Math.min(c.startS, c.endS - MIN_CLIP_S)
  void show(c.endS)
}
function add() {
  const v = video.value
  if (!v || !clip.value) return
  // No longer this dialog's to close.
  video.value = null
  park(v.el)
  emit('add', v, { ...clip.value, frames: frames.value })
}
</script>

<style scoped>
.screen { height: 220px; display: grid; place-items: center; overflow: hidden; background: var(--oc-bg-stage); border: 1px solid var(--oc-border-muted); border-radius: var(--oc-radius-control); }
.screen :deep(video) { max-width: 100%; max-height: 218px; }
</style>
