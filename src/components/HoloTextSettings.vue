<template>
  <label class="field">
    <span>{{ t('holo.text') }}</span>
    <input class="text-input" :value="text.text" :maxlength="MAX_TEXT_LENGTH" autocomplete="off" spellcheck="false" @change="setWords($event.target as HTMLInputElement)" @keydown.enter.prevent="($event.target as HTMLInputElement).blur()" />
  </label>
  <UiSelect :model-value="text.font" :label="t('holo.textFont')" :options="fonts" @update:model-value="$emit('draw', { font: $event as TextFont }, true)" />
  <UiSegmented :model-value="image.colour ? 'colour' : 'mono'" :options="colourOptions" :aria-label="t('holo.textColour')" @update:model-value="$emit('colour', $event === 'colour')" />
  <template v-if="image.colour">
    <div class="field">
      <span>{{ t('holo.textColour') }}</span>
      <div class="swatches" role="radiogroup" :aria-label="t('holo.textColour')">
        <button
          v-for="c in TEXT_COLOUR_PRESETS"
          :key="c"
          type="button"
          role="radio"
          class="swatch"
          :class="{ on: textColour === c }"
          :style="{ '--swatch': c }"
          :aria-checked="textColour === c"
          :aria-label="c"
          :data-tooltip="c"
          @click="pickColour(c, true)"
        />
        <UiColorPicker
          :model-value="textColour"
          :label="t('holo.textColourCustom')"
          class="swatch custom"
          :class="{ on: customColour }"
          :style="customColour ? { '--swatch': textColour } : undefined"
          @edit="$emit('edit')"
          @update:model-value="pickColour($event, false)"
        />
      </div>
    </div>
    <UiSlider
      :model-value="image.exposure ?? DEFAULT_PICTURE_EXPOSURE"
      :label="t('holo.pictureExposure')"
      :min="0.3"
      :max="1.5"
      :step="0.05"
      :ends="[t('holo.pictureExposureLow'), t('holo.pictureExposureHigh')]"
      @pointerdown="$emit('edit')"
      @update:model-value="$emit('exposure', $event)"
    />
  </template>
  <UiSlider :model-value="place.sizeMm" :label="t('holo.textSize')" :min="1" :max="20" :step="0.1" :format="mm" @pointerdown="$emit('edit')" @update:model-value="lay({ sizeMm: $event })" />
  <UiSwitch :model-value="arc" @update:model-value="bend">{{ t('holo.textArc') }}</UiSwitch>
  <template v-if="arc">
    <UiSlider :model-value="place.radiusMm" :label="t('holo.textRadius')" :min="10" :max="outerMm" :step="0.1" :format="mm" @pointerdown="$emit('edit')" @update:model-value="lay({ radiusMm: $event })" />
    <UiSwitch :model-value="place.inward" @update:model-value="turnIn">{{ t('holo.textInward') }}</UiSwitch>
  </template>
  <section class="section">
    <div class="title row">
      <span class="grow">{{ t('carve.position') }}</span>
      <a class="action-link" role="button" tabindex="0" @click="reset" @keydown.enter="reset">{{ t('carve.reset') }}</a>
    </div>
    <UiSlider :model-value="place.deg" :label="t(arc ? 'holo.textAngle' : 'carve.rotate')" :min="-180" :max="180" :step="0.5" :format="(v) => `${v.toFixed(1)}°`" @pointerdown="$emit('edit')" @update:model-value="lay({ deg: $event })" />
    <UiSlider :model-value="image.x * acrossMm" :label="t('carve.x')" :min="-outerMm" :max="outerMm" :step="0.1" :format="mm" @pointerdown="$emit('edit')" @update:model-value="image.x = $event / acrossMm" />
    <UiSlider :model-value="image.y * acrossMm" :label="t('carve.y')" :min="-outerMm" :max="outerMm" :step="0.1" :format="mm" @pointerdown="$emit('edit')" @update:model-value="image.y = $event / acrossMm" />
  </section>
  <UiAdvanced>
    <UiSlider :model-value="text.outline" :label="t('holo.textOutline')" :min="0" :max="MAX_TEXT_OUTLINE" :step="0.01" :format="(v) => `${Math.round(v * 100)}%`" @pointerdown="$emit('edit')" @update:model-value="$emit('draw', { outline: $event }, false)" />
    <div v-if="image.colour && text.outline > 0" class="field">
      <span>{{ t('holo.textOutlineColour') }}</span>
      <div class="swatches" role="radiogroup" :aria-label="t('holo.textOutlineColour')">
        <button
          v-for="c in OUTLINE_COLOUR_PRESETS"
          :key="c"
          type="button"
          role="radio"
          class="swatch"
          :class="{ on: outlineColour === c }"
          :style="{ '--swatch': c }"
          :aria-checked="outlineColour === c"
          :aria-label="c"
          :data-tooltip="c"
          @click="pickOutlineColour(c, true)"
        />
        <UiColorPicker
          :model-value="outlineColour"
          :label="t('holo.textColourCustom')"
          class="swatch custom"
          :class="{ on: customOutlineColour }"
          :style="customOutlineColour ? { '--swatch': outlineColour } : undefined"
          @edit="$emit('edit')"
          @update:model-value="pickOutlineColour($event, false)"
        />
      </div>
    </div>
    <UiSwitch :model-value="image.invert" @update:model-value="invert">{{ t('carve.invert') }}</UiSwitch>
  </UiAdvanced>
</template>

<script setup lang="ts">
// A text on the disc: its words and letters, and where it lies, in a line or along an arc.
import { computed } from 'vue'
import { asTextColour, bendText, DEFAULT_OUTLINE_COLOUR, DEFAULT_TEXT_COLOUR, layText, MAX_TEXT_LENGTH, MAX_TEXT_OUTLINE, OUTLINE_COLOUR_PRESETS, TEXT_COLOUR_PRESETS, TEXT_FONTS, textPlace, type DiscText, type TextFont, type TextPlace } from '../holo/discText'
import { DEFAULT_PICTURE_EXPOSURE } from '../holo/constants'
import type { HoloImage } from '../holo/scene'
import { t } from '../i18n'
import UiAdvanced from './UiAdvanced.vue'
import UiColorPicker from './UiColorPicker.vue'
import UiSegmented from './UiSegmented.vue'
import UiSelect from './UiSelect.vue'
import UiSlider from './UiSlider.vue'
import UiSwitch from './UiSwitch.vue'

const props = defineProps<{ image: HoloImage; text: DiscText; outerMm: number; /** Where a text starts, from the centre. */ midMm: number }>()
const emit = defineEmits<{
  /** Just before a change of one step. */
  step: []
  /** A slider is taken hold of. */
  edit: []
  /** The picture has to be drawn again; `step` when that is a step of its own. */
  draw: [change: Partial<DiscText>, step: boolean]
  /** Colour or luminance mode. */
  colour: [on: boolean]
  /** Target brightness scale in colour mode. */
  exposure: [value: number]
}>()

const acrossMm = computed(() => 2 * props.outerMm)
const place = computed(() => textPlace(props.image, props.text, acrossMm.value))
const arc = computed(() => place.value.radiusMm > 0)
const fonts = computed(() => TEXT_FONTS.map((f) => ({ value: f, label: t(`holo.textFont.${f}`) })))
const colourOptions = computed(() => [
  { value: 'colour', label: t('holo.pictureColour') },
  { value: 'mono', label: t('holo.pictureMono') },
])
const textColour = computed(() => asTextColour(props.text.color) ?? DEFAULT_TEXT_COLOUR)
const customColour = computed(() => !(TEXT_COLOUR_PRESETS as readonly string[]).includes(textColour.value))
const outlineColour = computed(() => asTextColour(props.text.outlineColor) ?? DEFAULT_OUTLINE_COLOUR)
const customOutlineColour = computed(() => !(OUTLINE_COLOUR_PRESETS as readonly string[]).includes(outlineColour.value))
const mm = (v: number) => `${v.toFixed(1)} mm`

function pickColour(value: string, step: boolean) {
  const color = asTextColour(value)
  if (color && color !== textColour.value) emit('draw', { color }, step)
}

function pickOutlineColour(value: string, step: boolean) {
  const outlineColor = asTextColour(value)
  if (outlineColor && outlineColor !== outlineColour.value) emit('draw', { outlineColor }, step)
}

const lay = (change: Partial<TextPlace>) => layText(props.image, props.text, { ...place.value, ...change }, acrossMm.value)
function setWords(field: HTMLInputElement) {
  const words = field.value.trim()
  field.value = words || props.text.text
  if (words && words !== props.text.text) emit('draw', { text: words }, true)
}
function bend(on: boolean) {
  emit('step')
  bendText(props.image, props.text, on, acrossMm.value, props.midMm)
}
function turnIn(inward: boolean) {
  emit('step')
  lay({ inward })
}
function invert(on: boolean) {
  emit('step')
  props.image.invert = on
}
function reset() {
  emit('step')
  Object.assign(props.image, { x: 0, y: arc.value ? 0 : -props.midMm / acrossMm.value })
  lay({ deg: arc.value && place.value.inward ? 180 : 0 })
}
</script>

<style scoped>
.field { display: flex; flex-direction: column; gap: var(--oc-space-2xs); }
.text-input { width: 100%; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border: 0; border-radius: var(--oc-radius-control); background: var(--oc-bg-input); color: var(--oc-fg-default); }
.swatches { display: flex; align-items: center; gap: var(--oc-space-sm); }
.swatch {
  position: relative; width: 20px; height: 20px; flex: none; padding: 0; border: 0; border-radius: 50%;
  background: var(--swatch); cursor: pointer; transition: box-shadow var(--oc-duration-quick) var(--oc-ease);
}
.swatch:hover { box-shadow: 0 0 0 2px var(--oc-bg-base), 0 0 0 3px var(--oc-border-strong); }
.swatch.on { box-shadow: 0 0 0 2px var(--oc-bg-base), 0 0 0 4px var(--swatch); }
.swatch:focus-visible { outline: none; box-shadow: 0 0 0 2px var(--oc-bg-base), 0 0 0 4px var(--oc-fg-muted); }
/* Any other colour: a hue wheel until one is picked, then that colour. */
.swatch.custom:not(.on) { background: var(--oc-hue-wheel); }
</style>
