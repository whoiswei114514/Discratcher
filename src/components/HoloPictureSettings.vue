<template>
  <div v-if="images.length > 1" class="small muted">{{ t('holo.pickedPictures', { n: images.length }) }}</div>
  <section v-if="moving" class="section">
    <div class="title">{{ frame === null ? t('holo.animation') : t('holo.frameN', { n: frame + 1 }) }}</div>
    <div v-if="spin && !s.hasPluginCapability('holoSolver')" class="notice warn">
      <UiIcon :path="mdiAlertOutline" />
      <div class="grow">{{ t('holo.animationSpin') }}</div>
    </div>
    <template v-if="frame === null">
      <p class="small muted">{{ t('holo.framesHint') }}</p>
      <HoloTiltSlider v-if="!spin" :tilt-deg="image.tiltDeg" @pointerdown="$emit('edit')" @change="image.tiltDeg = $event" />
      <div v-if="relief" class="part">
        <UiSlider :model-value="relief.angleDeg" :label="t('depth.angle')" v-bind="RELIEF_ANGLE" :format="(v) => `${Math.round(v)}°`" @update:model-value="$emit('relief', { angleDeg: $event })" />
        <p v-if="relief.angleDeg > WIDE_RELIEF_DEG" class="small muted">{{ t('depth.wide') }}</p>
        <UiAdvanced>
          <UiSlider :model-value="relief.focus" :label="t('depth.focus')" :min="0" :max="1" :step="0.05" :ends="[t('depth.focusFar'), t('depth.focusNear')]" @update:model-value="$emit('relief', { focus: $event })" />
          <UiSlider :model-value="relief.frames" :label="t('video.frames')" :min="5" :max="MAX_ANIMATION_FRAMES" :step="1" :format="(n) => String(n)" @update:model-value="$emit('relief', { frames: $event })" />
        </UiAdvanced>
      </div>
      <PluginUiPanels
        v-if="s.uiPanels.length"
        :panels="s.uiPanels"
        slot="animation"
        :target="(image as unknown as Record<string, unknown>)"
        @step="$emit('step')"
        @edit="$emit('edit')"
        @patch="$emit('patch', $event)"
      />
    </template>
    <PluginUiPanels
      v-if="frame !== null && s.uiPanels.length"
      :panels="s.uiPanels"
      slot="animationFrame"
      :target="(image as unknown as Record<string, unknown>)"
      @step="$emit('step')"
      @edit="$emit('edit')"
      @patch="$emit('patch', $event)"
    />
  </section>
  <UiButton v-else-if="!spin && images.length < 2" :icon="mdiLayersTripleOutline" :busy="reliefBusy" :data-tooltip="t('depth.hint')" @click="$emit('depth')">{{ t('depth.make') }}</UiButton>
  <UiSegmented v-if="!moving || s.hasPluginCapability('holoSolver')" :model-value="image.colour ? 'colour' : 'mono'" :options="colours" @update:model-value="$emit('colour', $event === 'colour')" />
  <UiSlider v-if="image.colour" :model-value="image.exposure ?? DEFAULT_PICTURE_EXPOSURE" :label="t('holo.pictureExposure')" :min="0.3" :max="1.5" :step="0.05" :ends="[t('holo.pictureExposureLow'), t('holo.pictureExposureHigh')]" @pointerdown="$emit('edit')" @update:model-value="$emit('exposure', $event)" />
  <PluginUiPanels
    v-if="!moving && s.uiPanels.length"
    :panels="s.uiPanels"
    slot="picture"
    :target="(image as unknown as Record<string, unknown>)"
    @step="$emit('step')"
    @edit="$emit('edit')"
    @patch="$emit('patch', $event)"
  />
  <div v-if="tooDark" class="notice warn">
    <UiIcon :path="mdiAlertOutline" />
    <div class="grow">
      {{ t('carve.darkWarn') }}
      <a role="button" tabindex="0" @click="$emit('invert')" @keydown.enter="$emit('invert')">{{ t('carve.invertWhite') }}</a>
    </div>
  </div>
  <div class="part" @pointerdown.capture="$emit('edit')">
    <LayerPlace :layer="layer" @reset="$emit('reset')" />
    <UiAdvanced :label="t('holo.toneEffects')">
      <LayerLook :layer="layer" />
    </UiAdvanced>
    <slot />
  </div>
</template>

<script setup lang="ts">
// The settings of the selected picture, the first of `images`, and of those picked with it: how it
// looks, where it lies, and how it moves. Place and tone are changed on `layer` itself. The slot
// is for what goes with it but is the whole design's.
import { mdiAlertOutline, mdiLayersTripleOutline } from '@mdi/js'
import { computed } from 'vue'
import { isAnimation, MAX_ANIMATION_FRAMES } from '../holo/animation'
import { DEFAULT_PICTURE_EXPOSURE } from '../holo/constants'
import { RELIEF_ANGLE, WIDE_RELIEF_DEG, type ReliefLook } from '../holo/relief'
import type { HoloImage } from '../holo/scene'
import { t } from '../i18n'
import { useStudio } from '../stores/studio'
import type { Layer } from '../types'
import HoloTiltSlider from './HoloTiltSlider.vue'
import LayerLook from './LayerLook.vue'
import LayerPlace from './LayerPlace.vue'
import PluginUiPanels from './PluginUiPanels.vue'
import UiAdvanced from './UiAdvanced.vue'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'
import UiSegmented from './UiSegmented.vue'
import UiSlider from './UiSlider.vue'

const props = defineProps<{
  images: HoloImage[]
  /** What place and tone change: the picked frame, the whole animation, or the picture. */
  layer: Layer
  /** The frame picked, by its place; null for all of them, or a still picture. */
  frame: number | null
  /** Its group is seen from every angle. */
  spin: boolean
  /** Read as a dark picture, better inverted. */
  dark: boolean
  /** How its depth was made, when it was made here. */
  relief: ReliefLook | null
  reliefBusy: boolean
}>()
defineEmits<{
  /** A discrete change is about to happen. */
  step: []
  /** A control is taken hold of. */
  edit: []
  patch: [patch: Record<string, unknown>]
  colour: [on: boolean]
  exposure: [v: number]
  invert: []
  reset: []
  /** Give it depth. */
  depth: []
  relief: [change: Partial<ReliefLook>]
}>()

const s = useStudio()
const image = computed(() => props.images[0])
const moving = computed(() => isAnimation(image.value))
const tooDark = computed(() => props.dark && !image.value.colour && !props.layer.invert)
const colours = computed(() => [
  { value: 'colour', label: t('holo.pictureColour') },
  { value: 'mono', label: t('holo.pictureMono') },
])
</script>

<style scoped>
.part { display: flex; flex-direction: column; gap: var(--oc-space-md); }
</style>
