<template>
  <section class="section">
    <!-- Whether it adds its shape to what the crops before it keep, or cuts it out. -->
    <UiSegmented :model-value="crop.mode" :options="modeOptions" @update:model-value="choose({ mode: $event as CropMode })" />
    <template v-if="crop.kind === 'sector'">
      <UiSegmented :model-value="crop.side" :options="sideOptions" @update:model-value="setSide($event as CropSide)" />
      <UiSlider
        :model-value="crop.deg"
        :label="t('holo.crop')"
        :min="5"
        :max="maxSectorDeg(crop.side)"
        :step="1"
        :format="(v) => sectorWords(v, sector.side)"
        @pointerdown="$emit('edit')"
        @update:model-value="(v) => set({ deg: Math.round(v) })"
      />
      <UiSlider
        :model-value="crop.offsetDeg"
        :label="t('holo.cropOffset')"
        :min="-MAX_CROP_OFFSET_DEG"
        :max="MAX_CROP_OFFSET_DEG"
        :step="1"
        :format="(v) => `${Math.round(v)}°`"
        @pointerdown="$emit('edit')"
        @update:model-value="(v) => set({ offsetDeg: Math.round(v) })"
      />
    </template>
    <template v-else>
      <UiSlider
        v-if="crop.kind === 'polygon'"
        :model-value="crop.sides"
        :label="t('holo.cropSides')"
        :min="3"
        :max="12"
        :step="1"
        :format="(v) => String(Math.round(v))"
        @pointerdown="$emit('edit')"
        @update:model-value="(v) => set({ sides: Math.round(v) })"
      />
      <template v-else-if="crop.kind === 'mask'">
        <UiButton variant="soft" :icon="mdiImageOutline" @click="$emit('replace')">{{ t('carve.choose') }}</UiButton>
        <UiSegmented :model-value="crop.channel" :options="channelOptions" @update:model-value="choose({ channel: $event as MaskChannel })" />
      </template>
      <UiSlider
        v-for="f in placeFields"
        :key="f.key"
        :model-value="shown(f)"
        :label="t(f.label)"
        :min="f.min"
        :max="f.max"
        :step="f.step"
        :format="f.format"
        @pointerdown="$emit('edit')"
        @update:model-value="(v) => setField(f, v)"
      />
      <UiAdvanced :key="crop.kind" :label="t('holo.cropStretch')">
        <UiSlider
          v-for="f in stretchFields"
          :key="f.key"
          :model-value="shown(f)"
          :label="t(f.label)"
          :min="f.min"
          :max="f.max"
          :step="f.step"
          :format="f.format"
          @pointerdown="$emit('edit')"
          @update:model-value="(v) => setField(f, v)"
        />
      </UiAdvanced>
    </template>
  </section>
</template>

<script setup lang="ts">
// The settings of one crop shape. It changes the crop itself, telling the page before and after.
import { mdiImageOutline } from '@mdi/js'
import { computed } from 'vue'
import { sectorWords } from '../holo/cropWords'
import { CROP_MODES, CROP_SIDES, makeCircleCrop, makePolygonCrop, makeSectorCrop, MAX_CROP_OFFSET_DEG, round1, type CropMode, type CropSide, type HoloCrop, type HoloSectorCrop, type HoloShapeCrop, type MaskChannel } from '../holo/scene'
import { t } from '../i18n'
import UiAdvanced from './UiAdvanced.vue'
import UiButton from './UiButton.vue'
import UiSegmented from './UiSegmented.vue'
import UiSlider from './UiSlider.vue'

const props = defineProps<{ crop: HoloCrop }>()
const emit = defineEmits<{
  /** About to change at once: one step of history. */
  step: []
  /** A slider is taken hold of. */
  edit: []
  changed: []
  /** Pick another picture for the mask. */
  replace: []
}>()

/** For the callbacks of the sector's own controls, which the template's narrowing does not reach. */
const sector = computed(() => props.crop as HoloSectorCrop)

const modeOptions = computed(() => CROP_MODES.map((v) => ({ value: v, label: t(`holo.cropMode.${v}`) })))
const sideOptions = computed(() => CROP_SIDES.map((v) => ({ value: v, label: t(`holo.cropSide.${v}`) })))
const channelOptions = computed(() => [
  { value: 'alpha', label: t('holo.maskAlpha') },
  { value: 'luma', label: t('holo.maskLuma') },
])

type ShapeKey = 'x' | 'y' | 'size' | 'stretchX' | 'stretchY' | 'rotationDeg'
interface Field { key: ShapeKey; label: string; min: number; max: number; step: number; format: (v: number) => string }
const percent = (v: number) => `${Math.round(v)}%`
const offset = (v: number) => `${v > 0 ? '+' : ''}${v.toFixed(1)}%`
const ROTATION: Field = { key: 'rotationDeg', label: 'carve.rotate', min: -180, max: 180, step: 0.5, format: (v) => `${v.toFixed(1)}°` }
/** Turning a circle shows only once it is stretched, so it is set there. */
const round = computed(() => props.crop.kind === 'circle')
const placeFields = computed<Field[]>(() => [
  { key: 'x', label: 'carve.x', min: -50, max: 50, step: 0.5, format: offset },
  { key: 'y', label: 'carve.y', min: -50, max: 50, step: 0.5, format: offset },
  { key: 'size', label: 'carve.size', min: 5, max: props.crop.kind === 'mask' ? 300 : 150, step: 1, format: percent },
  ...(round.value ? [] : [ROTATION]),
])
const stretchFields = computed<Field[]>(() => [
  { key: 'stretchX', label: 'carve.stretchX', min: 10, max: 400, step: 1, format: percent },
  { key: 'stretchY', label: 'carve.stretchY', min: 10, max: 400, step: 1, format: percent },
  ...(round.value ? [ROTATION] : []),
])

/** Every field but the turn is a share, shown in percent. */
const shown = (f: Field) => (props.crop as HoloShapeCrop)[f.key] * (f.key === 'rotationDeg' ? 1 : 100)
const setField = (f: Field, v: number) => set({ [f.key]: f.key === 'rotationDeg' ? round1(v) : Math.round(v * 10) / 1000 })

type Change = Partial<Omit<HoloSectorCrop, 'kind'>> & Partial<Record<ShapeKey | 'sides', number>> & { channel?: MaskChannel }
function set(change: Change) {
  Object.assign(props.crop, change)
  emit('changed')
}
/** A change made at once, when it is one. */
function choose(change: Change) {
  if (Object.entries(change).every(([k, v]) => Reflect.get(props.crop, k) === v)) return
  emit('step')
  set(change)
}

const maxSectorDeg = (side: CropSide) => (side === 'both' ? 90 : 180)
const setSide = (side: CropSide) => {
  if (side !== sector.value.side) choose({ side, deg: Math.min(sector.value.deg, maxSectorDeg(side)) })
}

/** Back to the shape it was added with; what it does, and a mask's picture, stay. */
function reset() {
  emit('step')
  const c = props.crop
  if (c.kind === 'sector') {
    const { deg, side, offsetDeg } = makeSectorCrop()
    set({ deg, side, offsetDeg })
    return
  }
  if (c.kind === 'polygon') set({ sides: makePolygonCrop().sides })
  const { x, y, size } = c.kind === 'polygon' ? makePolygonCrop() : c.kind === 'circle' ? makeCircleCrop() : { x: 0, y: 0, size: 1 }
  set({ x, y, size, stretchX: 1, stretchY: 1, rotationDeg: 0 })
}
defineExpose({ reset })
</script>
