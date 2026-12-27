<template>
  <UiDialog :title="t('import.title')" @close="$emit('close')">
    <div class="source">
      <UiButton variant="soft" :icon="mdiFileImportOutline" :busy="reading" @click="readFile">{{ t('import.file') }}</UiButton>
      <span class="small muted">{{ file ? fileName : t('import.fileHint') }}</span>
    </div>
    <UiSelect v-if="found.length > 1" v-model="chosen" :options="choices" :label="t('import.choose')" />
    <label class="field">
      <span class="small muted">{{ t('share.code') }}</span>
      <input v-model.trim="code" :placeholder="t('share.codeHint')" spellcheck="false" autocomplete="off" />
    </label>
    <UiAdvanced v-model:open="typing" :label="t('import.numbers')">
      <div class="numbers">
        <label v-for="f in FIELDS" :key="f.key" class="field">
          <span class="small muted">{{ t(`import.${f.key}`) }}</span>
          <input v-model.trim="numbers[f.key]" inputmode="decimal" spellcheck="false" autocomplete="off" />
        </label>
      </div>
    </UiAdvanced>
    <template #actions>
      <UiButton variant="ghost" @click="$emit('close')">{{ t('common.cancel') }}</UiButton>
      <UiButton variant="solid" :busy="saving" :disabled="!ready" @click="save">{{ t('import.save') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
import { mdiFileImportOutline } from '@mdi/js'
import { computed, reactive, ref, watch } from 'vue'
import { call, pickDataFile } from '../api'
import { t } from '../i18n'
import { notifyError, notifySuccess } from '../notices'
import { useStudio } from '../stores/studio'
import type { DiscGeometryPreset } from '../types'
import UiAdvanced from './UiAdvanced.vue'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'
import UiSelect from './UiSelect.vue'

/** A calibration in a file, as `read_preset_file` returns it. */
interface Imported { name: string; preset: DiscGeometryPreset }

/** The numbers DiscImageStudio shows for a DVD preset, in its order. */
const FIELDS = [
  { key: 'innerRadiusMm' },
  { key: 'outerRadiusMm' },
  { key: 'totalSectors' },
  { key: 'channelBitLengthNm' },
  { key: 'pitchLinear' },
  { key: 'pitchQuadratic' },
  { key: 'pitchCubic' },
] as const
type Key = (typeof FIELDS)[number]['key']

const props = defineProps<{ code: string }>()
const emit = defineEmits<{ close: [] }>()
const s = useStudio()

const file = ref('')
const found = ref<Imported[]>([])
const chosen = ref('0')
const code = ref(props.code)
const typing = ref(false)
const reading = ref(false)
const saving = ref(false)
const numbers = reactive<Record<Key, string>>({ innerRadiusMm: '', outerRadiusMm: '', totalSectors: '', channelBitLengthNm: '133.3', pitchLinear: '0', pitchQuadratic: '0', pitchCubic: '0' })

const fileName = computed(() => file.value.split(/[\\/]/).pop())
const choices = computed(() => found.value.map((f, i) => ({ value: String(i), label: f.name || t('import.unnamed', { n: i + 1 }) })))
/** The calibration the numbers came from, if any: what they are compared with on saving. */
const base = computed(() => found.value[Number(chosen.value)]?.preset)
const ready = computed(() => !saving.value && !!code.value && FIELDS.every((f) => numbers[f.key] !== ''))

watch(base, (p) => {
  if (!p) return
  for (const f of FIELDS) numbers[f.key] = String(p[f.key])
  if (!code.value) code.value = p.stamperCode
})

async function readFile() {
  const path = await pickDataFile()
  if (!path) return
  reading.value = true
  try {
    found.value = await call<Imported[]>('read_preset_file', { path })
    file.value = path
    chosen.value = '0'
  } catch (e) {
    notifyError(String(e))
  } finally {
    reading.value = false
  }
}

async function save() {
  const d = s.drive
  const typed = Object.fromEntries(FIELDS.map((f) => [f.key, Number(numbers[f.key])])) as Record<Key, number>
  if (!FIELDS.every((f) => Number.isFinite(typed[f.key]))) {
    notifyError(t('import.notNumber'))
    return
  }
  const from = base.value
  // A base pitch of 0 asks disc-core to work it out: the numbers no longer match the one in the file.
  const changed = !from || FIELDS.some((f) => typed[f.key] !== from[f.key])
  // Changed numbers are a new calibration: not burned, not shared, and saved beside the one they came from.
  const keep = changed ? undefined : from
  const draft: DiscGeometryPreset = {
    ...(from ?? blank()),
    ...typed,
    measuredSpanMm: keep ? keep.measuredSpanMm : [typed.innerRadiusMm, typed.outerRadiusMm],
    basePitchUm: keep ? keep.basePitchUm : 0,
    rmsResidualDeg: keep ? keep.rmsResidualDeg : 0,
    burnedAt: keep?.burnedAt ?? '',
    id: keep?.id || `import-${Date.now()}`,
    stamperCode: code.value,
    mediaId: from?.mediaId || d?.mediaId || '',
    driveModel: from?.driveModel || (d ? `${d.vendor} ${d.product} ${d.revision}`.trim() : ''),
    createdAt: keep?.createdAt || new Date().toISOString(),
  }
  saving.value = true
  try {
    const preset = await call<DiscGeometryPreset>('complete_preset', { preset: draft })
    await call('save_preset', { preset })
    await s.refreshPresets()
    s.presetId = preset.id
    notifySuccess(t('import.saved'))
    emit('close')
  } catch (e) {
    notifyError(String(e))
  } finally {
    saving.value = false
  }
}

/** Typed by hand: a DVD, with nothing known but the numbers. */
function blank(): DiscGeometryPreset {
  return {
    id: '', driveModel: '', mediaId: '', stamperCode: '', brand: '', color: '', burnedAt: '',
    totalSectors: 0, channelBitLengthNm: 0, innerRadiusMm: 0, outerRadiusMm: 0, pitchLinear: 0, pitchQuadratic: 0, pitchCubic: 0,
    basePitchUm: 0, rmsResidualDeg: 0, measuredSpanMm: [0, 0], createdAt: '',
  }
}
</script>

<style scoped>
.source { display: flex; align-items: center; gap: var(--oc-space-sm); min-width: 0; }
.source .small { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.numbers { display: grid; grid-template-columns: 1fr 1fr; gap: var(--oc-space-sm); }
.field { min-width: 0; }
.field input { width: 100%; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border: 0; border-radius: var(--oc-radius-control); background: var(--oc-bg-raised); }
.field input:focus-visible { box-shadow: var(--oc-focus-ring); }
.field input::placeholder { color: var(--oc-fg-muted); }
</style>
