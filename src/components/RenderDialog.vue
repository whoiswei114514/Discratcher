<template>
  <UiDialog :title="t('render.title')" @close="$emit('close')">
    <div class="shot">
      <img v-if="shown" :src="shown" alt="" />
      <span v-else-if="error" class="small muted">{{ error }}</span>
      <span v-else class="small muted">{{ t('holo.previewSolve') }}</span>
    </div>
    <UiSegmented v-model="look" :options="looks" :aria-label="t('render.look')" />
    <div class="row small">
      <span class="grow muted">{{ t('render.size') }}</span>
      <UiSegmented v-model="size" :options="SIZES" :aria-label="t('render.size')" />
    </div>
    <template v-if="look === 'simulated'">
      <UiSwitch v-model="sequence">{{ t('render.sequence') }}</UiSwitch>
      <template v-if="sequence">
        <p class="small muted">{{ t('render.sequenceHint', { n: tiltDeg }) }}</p>
        <UiSlider v-model="frames" :label="t('render.frames')" :min="8" :max="120" :step="1" :format="(n) => String(n)" />
      </template>
    </template>
    <template #actions>
      <UiButton variant="ghost" @click="$emit('close')">{{ t('common.cancel') }}</UiButton>
      <UiButton variant="solid" :icon="mdiExportVariant" :busy="busy" :disabled="!shown" @click="$emit('save', { look, px: Number(size), frames: look === 'simulated' && sequence ? frames : 0 })">{{ t('render.export') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
import { mdiExportVariant } from '@mdi/js'
import { computed, ref, watch } from 'vue'
import type { RenderLook } from '../holo/renders'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'
import UiSegmented from './UiSegmented.vue'
import UiSlider from './UiSlider.vue'
import UiSwitch from './UiSwitch.vue'

export interface RenderChoice {
  look: RenderLook
  px: number
  /** Frames of a sequence across the tilt; 0 for one picture. */
  frames: number
}

const props = defineProps<{ /** Draws the small picture shown here. */ preview: (look: RenderLook) => Promise<string>; /** How far the sequence tilts either way. */ tiltDeg: number; busy: boolean }>()
defineEmits<{ close: []; save: [RenderChoice] }>()

const SIZES = ['1024', '2048', '4096'].map((value) => ({ value, label: value }))
const looks = computed(() => [
  { value: 'simulated', label: t('render.simulated') },
  { value: 'design', label: t('render.design') },
  { value: 'both', label: t('render.both') },
])
const look = ref<RenderLook>('simulated')
const size = ref('2048')
const sequence = ref(false)
const frames = ref(40)

const shown = ref('')
const error = ref('')
watch(look, async (want) => {
  error.value = ''
  try {
    const url = await props.preview(want)
    if (look.value === want) shown.value = url
  } catch (e) {
    if (look.value !== want) return
    shown.value = ''
    error.value = String(e)
  }
}, { immediate: true })
</script>

<style scoped>
.shot { height: 260px; display: grid; place-items: center; background: var(--oc-bg-stage); border: 1px solid var(--oc-border-muted); border-radius: var(--oc-radius-control); }
.shot img { width: 250px; height: 250px; object-fit: contain; }
</style>
