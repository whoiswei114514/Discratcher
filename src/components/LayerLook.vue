<template>
  <section class="section">
    <div class="title">{{ t('carve.tone') }}</div>
    <UiSwitch v-model="layer.invert">{{ t('carve.invert') }}</UiSwitch>
    <UiSlider v-model="layer.brightness" :label="t('carve.brightness')" :min="-100" :max="100" :step="1" />
    <UiSlider v-model="layer.contrast" :label="t('carve.contrast')" :min="-100" :max="100" :step="1" />
    <UiSwitch v-model="layer.pixelated">{{ t('carve.pixelated') }}</UiSwitch>
  </section>
  <section class="section">
    <div class="title">{{ t('carve.effects') }}</div>
    <UiSwitch :model-value="layer.ring" @update:model-value="setRing">{{ t('carve.ring') }}</UiSwitch>
    <template v-if="layer.ring">
      <UiSlider :model-value="innerShown" :label="t('carve.ringInner')" :min="0.05" :max="0.9" :step="0.01" :format="percent" @update:model-value="setRingInner" />
      <UiAdvanced v-if="band" :label="t('carve.ringMore')">
        <UiSegmented :model-value="layer.ringFill ? 'fill' : 'keep'" :options="mappings" @update:model-value="layer.ringFill = $event === 'fill' || undefined" />
        <UiSlider :model-value="layer.ringCopies ?? 0" :label="t('carve.ringCopies')" :min="0" :max="24" :step="1" :format="copiesWords" @update:model-value="(v: number) => (layer.ringCopies = v || undefined)" />
        <UiSlider :model-value="layer.ringSpanDeg || 360" :label="t('carve.ringSpan')" :min="30" :max="360" :step="5" :format="(v: number) => `${Math.round(v)}°`" @update:model-value="(v: number) => (layer.ringSpanDeg = v >= 360 ? undefined : v)" />
        <UiSwitch :model-value="!!layer.ringMirror" @update:model-value="layer.ringMirror = $event || undefined">{{ t('carve.ringMirror') }}</UiSwitch>
        <UiSwitch :model-value="!!layer.ringInward" @update:model-value="layer.ringInward = $event || undefined">{{ t('carve.ringInward') }}</UiSwitch>
        <UiSwitch :model-value="!!layer.ringCcw" @update:model-value="layer.ringCcw = $event || undefined">{{ t('carve.ringCcw') }}</UiSwitch>
      </UiAdvanced>
    </template>
    <UiSwitch v-model="layer.repeat">{{ t('carve.repeat') }}</UiSwitch>
    <template v-if="layer.repeat">
      <UiSlider v-model="layer.repeatDensity" :label="t('carve.repeatDensity')" :min="20" :max="100" :step="1" :format="(v) => `${Math.round(v)}%`" />
      <UiSlider v-model="layer.repeatAngle" :label="t('carve.repeatAngle')" :min="-90" :max="90" :step="0.5" :format="(v) => `${v.toFixed(1)}°`" />
      <UiSlider v-model="layer.repeatStagger" :label="t('carve.repeatStagger')" :min="0" :max="50" :step="1" :format="(v) => `${Math.round(v)}%`" />
    </template>
  </section>
</template>

<script setup lang="ts">
// How a picture's greys are carved, and its ring and repeats.
import { computed } from 'vue'
import { t } from '../i18n'
import { layerExtent } from '../layers'
import { DEFAULT_RING_INNER, ringCopies, ringCoverSize, ringReach } from '../ringMap'
import type { Layer } from '../types'
import UiAdvanced from './UiAdvanced.vue'
import UiSegmented from './UiSegmented.vue'
import UiSlider from './UiSlider.vue'
import UiSwitch from './UiSwitch.vue'

const props = defineProps<{ layer: Layer }>()

/** A band rather than a ring made before bands. */
const band = computed(() => (props.layer.ringInner ?? 0) > 0)
const mappings = computed(() => [
  { value: 'keep', label: t('carve.ringKeep') },
  { value: 'fill', label: t('carve.ringFill') },
])
const percent = (v: number) => `${Math.round(v * 100)}%`
const aspect = computed(() => {
  const [w, h] = layerExtent(props.layer)
  return (w || 1) / (h || 1)
})
const copiesWords = (v: number) => (v > 0 ? String(Math.round(v)) : t('carve.ringCopiesAuto', { n: ringCopies({ ...props.layer, ringCopies: 0 }, aspect.value) }))

/** A ring made before bands, read as a band: its inner edge over its outer. */
const innerShown = computed(() => {
  const l = props.layer
  if (band.value) return l.ringInner!
  const [w, h] = layerExtent(l)
  const middle = w / (2 * Math.PI)
  return Math.min(0.9, Math.max(0.05, (middle - h / 2) / (middle + h / 2)))
})

/** Bent into a ring, a picture keeps its place and turn and is sized to reach the rim; back flat, to its old size. */
function setRing(on: boolean) {
  const l = props.layer
  if (l.ring === on) return
  if (on && !band.value) l.ringInner = DEFAULT_RING_INNER
  const ring = ringCoverSize({ ...l, ring: true })
  const flat = Math.max(l.width, l.height) / Math.max(1, Math.min(l.width, l.height))
  Object.assign(l, { ring: on, size: on ? l.size * (ring / flat) : l.size * (flat / ring) })
}

/** A ring made before bands becomes a band of the same outer edge. */
function setRingInner(v: number) {
  const l = props.layer
  if (!band.value) {
    const [w, h] = layerExtent(l)
    l.size *= ringReach(w, h) / (0.5 * Math.max(w, h))
  }
  l.ringInner = Math.round(v * 100) / 100
}
</script>
