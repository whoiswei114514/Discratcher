<template>
  <div class="pose-panel">
    <div class="head">
      <span class="grow">{{ t('tuner.title') }}</span>
      <span class="muted small">{{ pageName }}</span>
      <UiButton icon-only variant="ghost" :icon="mdiClose" :aria-label="t('tuner.close')" @click="close" />
    </div>
    <div class="fields">
      <template v-if="poseTuner.tune">
        <template v-for="g in GROUPS" :key="g.label">
          <div class="group small muted">{{ t(g.label) }}</div>
          <UiSlider
            v-for="f in g.fields"
            :key="f.key"
            v-model="poseTuner.tune[f.key]"
            :label="t(`tuner.${f.key}`)"
            :min="f.min"
            :max="f.max"
            :step="f.step ?? 0.005"
            :format="(v) => v.toFixed(f.digits ?? 3)"
          />
        </template>
        <div class="dye">
          <span class="small">{{ t('tuner.dyeColor') }}</span>
          <UiColorPicker v-model="poseTuner.tune.dyeColor" :label="t('tuner.dyeColor')" class="swatch" :style="{ '--swatch': poseTuner.tune.dyeColor }" />
        </div>
      </template>
      <div class="group small muted">{{ t(scheme === 'light' ? 'tuner.backLight' : 'tuner.backDark') }}</div>
      <div class="dye">
        <span class="small">{{ t('tuner.backTint') }}</span>
        <UiColorPicker v-model="back.tint" :label="t('tuner.backTint')" class="swatch" :style="{ '--swatch': back.tint }" />
      </div>
      <UiSlider v-model="back.gain" :label="t('tuner.backGain')" :min="0.3" :max="1.6" :step="0.01" :format="(v) => v.toFixed(2)" />
      <UiSlider v-model="back.pool" :label="t('tuner.backPool')" :min="0" :max="3" :step="0.05" :format="(v) => v.toFixed(2)" />
      <div class="row">
        <span class="grow" />
        <UiButton variant="ghost" @click="poseTuner.backdrop[scheme] = { ...DEFAULT_BACKDROP[scheme] }">{{ t('tuner.backDefault') }}</UiButton>
      </div>
    </div>
    <template v-if="poseTuner.tune">
      <code class="mono small selectable">{{ poseSource(poseTuner.tune) }}</code>
      <div class="row">
        <UiButton variant="solid" @click="save">{{ saved ? t('tuner.saved') : t('tuner.save') }}</UiButton>
        <UiCopyButton :text="poseSource(poseTuner.tune)" @copied="onCopied">{{ copied ? t('tuner.copied') : t('tuner.copy') }}</UiCopyButton>
        <span class="grow" />
        <UiButton variant="ghost" @click="reset">{{ t('tuner.reset') }}</UiButton>
        <UiButton variant="ghost" :disabled="!poseTuner.saved[s.view]" @click="forgetPose(s.view)">{{ t('tuner.default') }}</UiButton>
      </div>
    </template>
  </div>
</template>

<script setup lang="ts">
// The disc pose tuner: sliders for the decorative disc on the current page, saved per page.
import { mdiClose } from '@mdi/js'
import { computed, ref } from 'vue'
import { forgetPose, DEFAULT_BACKDROP, poseSource, poseTuner, savePose, type PoseTune } from '../discPose'
import { scheme } from '../theme'
import { t } from '../i18n'
import { useStudio } from '../stores/studio'
import UiButton from './UiButton.vue'
import UiColorPicker from './UiColorPicker.vue'
import UiCopyButton from './UiCopyButton.vue'
import UiSlider from './UiSlider.vue'

const s = useStudio()
/** The background being tuned: the current theme's, kept as it is changed. */
const back = computed(() => poseTuner.backdrop[scheme.value])
type NumberKey = Exclude<keyof PoseTune, 'dyeColor'>
interface Field { key: NumberKey; min: number; max: number; step?: number; digits?: number }
const GROUPS: { label: string; fields: Field[] }[] = [
  {
    label: 'tuner.groupPlace',
    fields: [
      { key: 'xShare', min: -1.5, max: 1.5 },
      { key: 'y', min: -2, max: 2 },
      { key: 'scale', min: 0.2, max: 3 },
      { key: 'tiltX', min: -1.57, max: 1.57 },
      { key: 'tiltY', min: -1.57, max: 1.57 },
    ],
  },
  {
    label: 'tuner.groupPointer',
    fields: [
      { key: 'lean', min: 0, max: 0.6 },
      { key: 'follow', min: 0.3, max: 15, step: 0.1, digits: 1 },
      { key: 'sway', min: 0, max: 3, step: 0.05, digits: 2 },
    ],
  },
  {
    label: 'tuner.groupFace',
    fields: [
      { key: 'dim', min: 0, max: 1.5 },
      { key: 'fx', min: 0, max: 2 },
      { key: 'spin', min: -2, max: 2 },
      { key: 'pitch', min: 0.3, max: 1.8, step: 0.01, digits: 2 },
      { key: 'dyeMix', min: 0, max: 1, step: 0.01, digits: 2 },
    ],
  },
]

const PAGE_NAMES: Record<string, string> = { home: 'nav.home', models: 'nav.models', calibrate: 'nav.calibrate', holo: 'nav.holo', settings: 'nav.settings', process: 'tuner.process' }
const pageName = computed(() => (PAGE_NAMES[s.view] ? t(PAGE_NAMES[s.view]) : s.view))

/** A word on the button for a moment, then back. */
function flash(flag: { value: boolean }) {
  flag.value = true
  setTimeout(() => (flag.value = false), 1200)
}
const copied = ref(false)
const saved = ref(false)
const onCopied = () => flash(copied)
function save() {
  savePose(s.view)
  flash(saved)
}
const reset = () => poseTuner.base && (poseTuner.tune = { ...poseTuner.base })
function close() {
  poseTuner.open = false
  poseTuner.tune = null
}
</script>

<style scoped>
.pose-panel { position: fixed; left: calc(var(--oc-rail-width) + var(--oc-space-md)); bottom: var(--oc-space-md); z-index: var(--oc-z-overlay); width: 320px; max-height: calc(100vh - 80px); padding: var(--oc-space-md); display: flex; flex-direction: column; gap: var(--oc-space-sm); background: var(--oc-bg-surface); border: 1px solid var(--oc-border-default); border-radius: var(--oc-radius-surface); box-shadow: var(--oc-shadow-md); }
.head, .row, .dye { display: flex; align-items: center; gap: var(--oc-space-sm); }
.fields { min-height: 0; overflow-y: auto; display: flex; flex-direction: column; gap: var(--oc-space-sm); padding-right: var(--oc-space-xs); }
.group { margin-top: var(--oc-space-xs); }
.dye { justify-content: space-between; }
.swatch { width: var(--oc-size-md); height: var(--oc-size-md); border-radius: var(--oc-radius-control); background: var(--swatch); border: 1px solid var(--oc-border-default); }
.grow { flex: 1; }
code { word-break: break-all; color: var(--oc-fg-muted); }
</style>
