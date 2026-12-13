<template>
  <section class="section">
    <div class="title row">
      <span class="grow ellipsis">{{ model.name }}</span>
      <a class="action-link" role="button" tabindex="0" @click="$emit('reset')" @keydown.enter="$emit('reset')">{{ t('holo.reset') }}</a>
    </div>
    <div v-if="models.length > 1" class="small muted">{{ t('holo.pickedModels', { n: models.length }) }}</div>
    <UiSegmented :model-value="model.mode" :options="modeOptions" @update:model-value="setMode($event as HoloMode)" />
    <UiSegmented :model-value="model.colour ? 'colour' : 'mono'" :options="colourOptions" @update:model-value="setColour($event === 'colour')" />
    <!-- Kept per position: its models are solved together. -->
    <UiSlider
      :model-value="neutral"
      :label="t('holo.chroma')"
      :min="0"
      :max="3"
      :step="0.05"
      :ends="[t('holo.chromaLow'), t('holo.chromaHigh')]"
      @pointerdown="$emit('edit')"
      @update:model-value="(v) => $emit('neutral', v)"
    />
    <UiSlider
      v-if="model.mode === 'real'"
      :model-value="model.parallax"
      :label="t('holo.parallax')"
      :min="1"
      :max="6"
      :step="0.1"
      :format="(x) => t('holo.times', { n: x.toFixed(1) })"
      :ends="[t('holo.parallaxLow'), t('holo.parallaxHigh')]"
      @pointerdown="$emit('edit')"
      @update:model-value="(v) => forAll((o) => (o.parallax = round1(v)))"
    />
    <HoloTiltSlider v-else :tilt-deg="model.tiltDeg" @pointerdown="$emit('edit')" @change="(v) => forAll((o) => (o.tiltDeg = v))" />
    <UiSwitch v-model="exact">{{ t('holo.exactEdit') }}</UiSwitch>
    <template v-if="!exact">
      <UiSlider
        :model-value="model.positionMm[2]"
        :label="t('holo.depth')"
        :min="-30"
        :max="30"
        :step="0.5"
        :format="(v) => formatDepthWords(v, t)"
        @pointerdown="$emit('edit')"
        @update:model-value="(v) => (model.positionMm[2] = round1(v))"
      />
      <UiSlider
        v-for="(axis, idx) in SIZE_AXES"
        :key="axis"
        :model-value="model.scaleMm[idx]"
        :label="t(axis)"
        :min="2"
        :max="60"
        :step="1"
        :format="(v) => t('holo.distanceUnit', { n: Math.round(v) })"
        @pointerdown="$emit('edit')"
        @update:model-value="(v) => (model.scaleMm[idx] = round1(v))"
      />
    </template>
    <template v-else>
      <div v-for="f in exactFields" :key="f.key" class="field">
        <span class="small muted">{{ f.label }}</span>
        <div class="num-grid">
          <label v-for="(axis, idx) in ['X', 'Y', 'Z']" :key="axis" class="num-field">
            <span class="small muted">{{ axis }}</span>
            <input type="number" class="num-input mono" :value="model[f.key][idx]" :min="f.min" :max="f.max" :step="f.step" @focus="$emit('edit')" @change="setExact(f, idx, $event)" />
          </label>
        </div>
      </div>
    </template>
    <template v-if="model.mode === 'transform'">
      <div class="field">
        <span class="small muted">{{ t('holo.motionPreset') }}</span>
        <UiSelect :model-value="model.motion.preset" :label="t('holo.motionPreset')" :options="presetOptions" @update:model-value="setPreset($event as MotionPresetId)" />
      </div>
      <div v-if="model.motion.vars.length || custom" class="field">
        <div class="title row">
          <span class="grow small muted">{{ t('holo.motionVars') }}</span>
          <a v-if="custom" class="action-link" role="button" tabindex="0" @click="addVar" @keydown.enter="addVar">{{ t('holo.motionAddVar') }}</a>
        </div>
        <div v-for="(mv, i) in model.motion.vars" :key="i" class="var-row">
          <input v-if="custom" type="text" class="num-input mono" spellcheck="false" autocomplete="off" :value="mv.name" :aria-label="t('holo.motionVarName')" @change="renameVar(i, $event)" />
          <span v-else class="var-name mono small">{{ mv.name }}</span>
          <input type="number" class="num-input mono" step="any" :value="mv.value" :aria-label="mv.name" @focus="$emit('edit')" @change="setVar(i, $event)" />
          <UiButton v-if="custom" icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.delete')" :data-tooltip="t('holo.delete')" @click="removeVar(i)" />
        </div>
      </div>
      <div v-if="motionError" class="notice warn">
        <UiIcon :path="mdiAlertOutline" />
        <div class="grow">{{ motionError }}</div>
      </div>
      <!-- A preset's matrix is there to read; a custom one always shows. -->
      <UiAdvanced :label="t('holo.motionMatrix')" :open="custom || matrixOpen" @update:open="matrixOpen = $event">
        <div class="mat-grid">
          <input
            v-for="(expr, idx) in matrixDraft"
            :key="idx"
            type="text"
            class="mat-input mono"
            spellcheck="false"
            autocomplete="off"
            :value="expr"
            :readonly="!custom"
            :aria-label="`${t('holo.motionMatrix')} ${Math.floor(idx / 4) + 1},${(idx % 4) + 1}`"
            :data-tooltip="expr"
            data-tooltip-overflow
            @input="matrixDraft[idx] = ($event.target as HTMLInputElement).value"
            @blur="commitMatrix"
            @change="commitMatrix"
            @keydown.enter.prevent="commitMatrix"
          />
        </div>
      </UiAdvanced>
    </template>
    <UiAdvanced :label="t('holo.drawing')">
      <UiSlider
        v-for="k in STYLE_KEYS"
        :key="k"
        :model-value="model.style[k]"
        :label="t(`holo.${k}`)"
        :min="0"
        :max="1"
        :step="0.05"
        :ends="[t(`holo.${k}Low`), t(`holo.${k}High`)]"
        @pointerdown="$emit('edit')"
        @update:model-value="(v) => forAll((o) => (o.style[k] = Math.round(v * 100) / 100))"
      />
    </UiAdvanced>
  </section>
</template>

<script setup lang="ts">
// The settings of the selected model, the first of `models`, and of those picked with it. How they
// are solved, moved and drawn is set for all alike; where each stands, its size and a custom
// matrix stay its own.
import { mdiAlertOutline, mdiTrashCanOutline } from '@mdi/js'
import { computed, ref, watch } from 'vue'
import { evaluateMatrixSamples, makePresetMotion, MOTION_PRESET_IDS, VAR_NAME, type MotionPresetId, type MotionVar } from '../holo/motion'
import { formatDepthWords, round1, type HoloInkStyle, type HoloMode, type HoloSceneObject } from '../holo/scene'
import { t } from '../i18n'
import HoloTiltSlider from './HoloTiltSlider.vue'
import UiAdvanced from './UiAdvanced.vue'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'
import UiSegmented from './UiSegmented.vue'
import UiSelect, { type UiSelectOption } from './UiSelect.vue'
import UiSlider from './UiSlider.vue'
import UiSwitch from './UiSwitch.vue'

const props = defineProps<{
  models: HoloSceneObject[]
  /** The position's neutral colour. */
  neutral: number
}>()
const emit = defineEmits<{
  /** About to change at once: one step of history. */
  step: []
  /** A control is taken hold of. */
  edit: []
  reset: []
  neutral: [number]
}>()
/** Exact position, turn and size in place of the depth and size sliders. */
const exact = defineModel<boolean>('exact', { required: true })
const matrixOpen = defineModel<boolean>('matrixOpen', { required: true })

const model = computed(() => props.models[0])
const forAll = (change: (o: HoloSceneObject) => void) => props.models.forEach(change)

const STYLE_KEYS: readonly (keyof HoloInkStyle)[] = ['lines', 'shading', 'texture']
/** The model's size along each of its own axes: width, height and thickness. */
const SIZE_AXES = ['holo.sizeX', 'holo.sizeY', 'holo.sizeZ'] as const

const modeOptions = computed<UiSelectOption[]>(() => [
  { value: 'real', label: t('holo.calcModeReal') },
  { value: 'transform', label: t('holo.calcModeTransform') },
])
const colourOptions = computed<UiSelectOption[]>(() => [
  { value: 'mono', label: t('holo.pictureMono') },
  { value: 'colour', label: t('holo.modelColour') },
])
function setMode(mode: HoloMode) {
  if (props.models.every((o) => o.mode === mode)) return
  emit('step')
  forAll((o) => (o.mode = mode))
}
function setColour(colour: boolean) {
  if (props.models.every((o) => o.colour === colour)) return
  emit('step')
  forAll((o) => (o.colour = colour))
}

// ---- Exact numbers ----
interface ExactField { key: 'positionMm' | 'rotationDeg' | 'scaleMm'; label: string; min: number; max: number; step: number }
const exactFields = computed<ExactField[]>(() => [
  { key: 'positionMm', label: t('holo.pos'), min: -60, max: 60, step: 0.5 },
  { key: 'rotationDeg', label: t('holo.rot'), min: -180, max: 180, step: 5 },
  { key: 'scaleMm', label: `${t('holo.size')} (mm)`, min: 2, max: 120, step: 1 },
])
function setExact(f: ExactField, idx: number, e: Event) {
  const v = Number((e.target as HTMLInputElement).value)
  if (Number.isFinite(v)) model.value[f.key][idx] = Math.max(f.min, Math.min(f.max, round1(v)))
}

// ---- Motion ----
const PRESET_NAMES: Record<MotionPresetId, string> = {
  none: 'holo.motionNone',
  spinY: 'holo.motionSpinY',
  tiltX: 'holo.motionTiltX',
  slideX: 'holo.motionSlideX',
  grow: 'holo.motionGrow',
  custom: 'holo.motionCustom',
}
const presetOptions = computed<UiSelectOption[]>(() => MOTION_PRESET_IDS.map((id) => ({ value: id, label: t(PRESET_NAMES[id]) })))
const custom = computed(() => model.value.motion.preset === 'custom')
const motionError = ref('')
/** The matrix as typed, kept once it evaluates. */
const matrixDraft = ref<string[]>([])
watch(
  () => [model.value.id, model.value.motion.preset, ...model.value.motion.matrix].join('\0'),
  () => {
    matrixDraft.value = [...model.value.motion.matrix]
    motionError.value = ''
  },
  { immediate: true },
)

function setPreset(preset: MotionPresetId) {
  if (props.models.every((o) => o.motion.preset === preset)) return
  emit('step')
  motionError.value = ''
  forAll((o) => {
    if (preset === 'custom') o.motion.preset = 'custom'
    else o.motion = makePresetMotion(preset)
  })
}

/** The motion these give; null, with `motionError` saying why, when a cell does not evaluate. */
function sampled(matrix: string[], vars: MotionVar[]): number[][] | null {
  const res = evaluateMatrixSamples(matrix, vars)
  motionError.value = res.ok ? '' : t('holo.motionError', { row: Math.floor(res.cell / 4) + 1, col: (res.cell % 4) + 1, error: res.error })
  return res.ok ? res.samples : null
}

function setVar(i: number, e: Event) {
  const value = Number((e.target as HTMLInputElement).value)
  if (!Number.isFinite(value)) return
  const { matrix, vars: old } = model.value.motion
  const vars = old.map((x, j) => (j === i ? { ...x, value } : x))
  const samples = sampled(matrix, vars)
  if (samples) model.value.motion = { ...model.value.motion, vars, samples }
}
/** A custom motion's names and cells change even when a cell then fails, to be put right next. */
function setCustom(matrix: string[], vars: MotionVar[]) {
  const motion = model.value.motion
  model.value.motion = { ...motion, matrix, vars, samples: sampled(matrix, vars) ?? motion.samples }
}
function renameVar(i: number, e: Event) {
  const el = e.target as HTMLInputElement
  const name = el.value.trim()
  const { matrix, vars } = model.value.motion
  const old = vars[i].name
  if (name === old) return
  if (!VAR_NAME.test(name) || vars.some((x) => x.name === name)) {
    el.value = old
    return
  }
  emit('step')
  const rename = (s: string) => s.replace(new RegExp(`\\{\\{\\s*${old}\\s*\\}\\}`, 'g'), `{{${name}}}`)
  setCustom(matrix.map(rename), vars.map((x, j) => (j === i ? { ...x, name } : x)))
}
function addVar() {
  const { vars } = model.value.motion
  let n = vars.length + 1
  while (vars.some((x) => x.name === `v${n}`)) n++
  emit('step')
  model.value.motion = { ...model.value.motion, vars: [...vars, { name: `v${n}`, value: 0 }] }
}
function removeVar(i: number) {
  emit('step')
  const { matrix, vars } = model.value.motion
  setCustom(matrix, vars.filter((_, j) => j !== i))
}
function commitMatrix() {
  if (!custom.value) return
  const { matrix: old, vars } = model.value.motion
  const matrix = matrixDraft.value.map((s) => s.trim())
  const samples = sampled(matrix, vars)
  if (!samples) return
  matrixDraft.value = matrix
  if (matrix.every((v, i) => v === old[i])) return
  emit('step')
  model.value.motion = { preset: 'custom', matrix, vars, samples }
}
</script>

<style scoped>
.field { display: flex; flex-direction: column; gap: var(--oc-space-2xs); }
.num-grid { display: grid; grid-template-columns: repeat(3, 1fr); gap: var(--oc-space-xs); }
.num-field { display: flex; align-items: center; gap: var(--oc-space-2xs); min-width: 0; }
.num-input { width: 100%; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-xs); border: 0; border-radius: var(--oc-radius-control); background: var(--oc-bg-input); appearance: textfield; -moz-appearance: textfield; }
.num-input::-webkit-inner-spin-button, .num-input::-webkit-outer-spin-button { appearance: none; -webkit-appearance: none; margin: 0; }
.var-row { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto; align-items: center; gap: var(--oc-space-2xs); }
.var-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--oc-fg-muted); }
.mat-grid { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--oc-space-2xs); }
.mat-input { width: 100%; min-width: 0; height: var(--oc-size-sm); padding: 0 var(--oc-space-2xs); border: 0; border-radius: 4px; background: var(--oc-bg-input); color: var(--oc-fg-default); font-size: var(--oc-text-xs); text-align: center; }
.mat-input[readonly] { background: var(--oc-bg-base); color: var(--oc-fg-muted); text-overflow: ellipsis; }
</style>
