<template>
  <section class="process">
    <div v-if="r" class="flow">
      <h1>{{ say(r.title) }}</h1>
      <p v-if="say(r.note)" class="lede">{{ say(r.note) }}</p>

      <HoloViewingGuide v-if="r.viewing" v-bind="r.viewing" />

      <template v-if="p.status === 'confirm'">
        <DrivePicker />
        <div v-if="warning" class="notice warn">
          <UiIcon :path="mdiAlertOutline" />
          <div>{{ warning }}</div>
        </div>
        <div v-if="b.testWrite" class="notice warn">
          <UiIcon :path="mdiAlertOutline" />
          <div>{{ t('burn.testWriteBanner') }}</div>
        </div>
        <p v-if="!b.testWrite" class="small muted">{{ t(s.drive?.rewritable ? 'burn.estimateRw' : 'burn.estimate', { n: minutes }) }}</p>
        <div class="field">
          <div class="field-head">
            <span class="small muted">{{ t('burn.speed') }}</span>
            <span v-if="s.drive?.maxWriteSpeed" class="mono muted small">{{ t('burn.speedMax', { n: s.drive.maxWriteSpeed }) }}</span>
          </div>
          <UiSelect
            v-model="speedString"
            :label="t('burn.speed')"
            :options="speedOptions"
            :disabled="!speedOptions.length || !!s.job"
            :placeholder="t('burn.speedNone')"
          />
        </div>
        <UiAdvanced>
          <UiSwitch v-model="b.performOpc" :disabled="b.testWrite">{{ t('burn.performOpc') }}</UiSwitch>
          <UiSwitch v-model="b.dvdrIncremental" :disabled="p.writeModeLocked || b.testWrite">{{ t(p.writeModeLocked || b.testWrite ? 'burn.dvdrIncrementalLocked' : 'burn.dvdrIncremental') }}</UiSwitch>
          <UiSwitch v-model="b.verify" :disabled="b.testWrite">{{ t('burn.verify') }}</UiSwitch>
          <UiSwitch v-model="b.testWrite">{{ t('burn.testWrite') }}</UiSwitch>
          <template v-if="b.testWrite">
            <div class="field">
              <span class="small muted">{{ t('burn.testEngine') }}</span>
              <UiSelect :model-value="b.testEngine" :label="t('burn.testEngine')" :options="testEngineOptions" @update:model-value="onTestEngineChange" />
            </div>
            <UiSwitch v-model="b.testQuick100k">{{ t('burn.testQuick100k') }}</UiSwitch>
            <UiSwitch v-model="b.fullCdbTrace">{{ t('burn.fullCdbTrace') }}</UiSwitch>
          </template>
          <div class="actions-inline">
            <UiButton variant="ghost" @click="openDebugLog">{{ t('burn.viewDebugLog') }}</UiButton>
          </div>
        </UiAdvanced>
        <div class="actions">
          <UiButton variant="solid" size="lg" :icon="mdiFire" :disabled="!usable" @click="p.start()">{{ t(b.testWrite ? 'burn.startSimulate' : 'burn.start') }}</UiButton>
          <UiButton variant="ghost" size="lg" @click="p.close()">{{ t('common.back') }}</UiButton>
        </div>
      </template>

      <template v-else>
        <ol class="steps">
          <li v-for="(x, i) in r.steps" :key="i" :class="stepState(i)">
            <UiIcon :path="stepIcon(i)" /><span>{{ say(x.label) }}</span>
          </li>
        </ol>
        <div class="figure mono">{{ p.percent != null ? `${p.percent.toFixed(0)}%` : '—' }}</div>
        <div class="row small">
          <span class="grow ellipsis">{{ p.message }}</span>
          <span v-if="eta" class="muted">{{ eta }}</span>
        </div>
        <div class="bar"><i :style="{ width: `${p.percent ?? 0}%` }" /></div>

        <div v-if="p.status === 'failed'" class="notice danger">
          <UiIcon :path="mdiAlertOctagonOutline" />
          <div class="selectable">{{ p.failure }}</div>
        </div>
        <div v-if="p.redo" class="notice warn">
          <UiIcon :path="mdiRestart" />
          <div class="selectable">{{ say(p.redo.note) }}</div>
        </div>
        <div v-if="confirmStop" class="notice warn">
          <UiIcon :path="mdiAlertOutline" />
          <div>{{ t(s.drive?.rewritable ? 'burn.stopWarnRw' : 'burn.stopWarn') }}</div>
        </div>

        <div v-if="rating" class="rate">
          <div class="stars">
            <button v-for="n in 5" :key="n" type="button" class="star" :class="{ on: n <= hover }" :aria-label="t('burn.starLabel', { n })" :data-tooltip="scores[n - 1]" @pointerenter="hover = n" @pointerleave="hover = 0" @click="rate(n)">
              <UiIcon :path="n <= hover ? mdiStar : mdiStarOutline" />
            </button>
          </div>
        </div>

        <div v-if="shareable" class="rate">
          <div class="actions-inline"><UiButton variant="soft" @click="sharing = true">{{ t('burn.share') }}</UiButton></div>
        </div>

        <div class="actions">
          <template v-if="p.redo">
            <UiButton variant="solid" size="lg" :icon="mdiRestart" @click="p.redo.run()">{{ say(p.redo.label) }}</UiButton>
            <UiButton variant="ghost" size="lg" @click="p.close()">{{ t('common.back') }}</UiButton>
          </template>
          <template v-else-if="p.status === 'done' || p.status === 'failed'">
            <UiButton :variant="p.status === 'done' ? 'solid' : 'soft'" size="lg" @click="p.close()">{{ t(p.status === 'done' ? 'common.done' : 'common.back') }}</UiButton>
            <UiButton v-if="p.keptIsoPath" variant="ghost" size="lg" :icon="mdiFolderOpenOutline" @click="revealKeptIso">{{ t('burn.revealKeptIso') }}</UiButton>
            <UiButton v-if="b.testWrite || p.status === 'failed'" variant="ghost" size="lg" @click="openDebugLog">{{ t('burn.viewDebugLog') }}</UiButton>
          </template>
          <UiButton v-else-if="p.stopping" variant="danger" size="lg" disabled>{{ t('burn.stopping') }}</UiButton>
          <template v-else-if="confirmStop">
            <UiButton variant="ghost" size="lg" @click="confirmStop = false">{{ t('burn.continue') }}</UiButton>
            <UiButton variant="danger" size="lg" @click="stop">{{ t('burn.confirmStop') }}</UiButton>
          </template>
          <UiButton v-else-if="p.dangerous" variant="danger" size="lg" @click="confirmStop = true">{{ t('burn.stop') }}</UiButton>
          <UiButton v-else size="lg" @click="stop">{{ t('common.cancel') }}</UiButton>
        </div>
      </template>
    </div>
  <UiDialog v-if="p.pendingAsk" :title="t('burn.riskTitle')" @close="p.answerAsk(false)">
    <p class="selectable">{{ p.pendingAsk.question }}</p>
    <template #actions>
      <UiButton variant="ghost" size="lg" @click="p.answerAsk(false)">{{ t('common.cancel') }}</UiButton>
      <UiButton variant="danger" size="lg" @click="p.answerAsk(true)">{{ p.pendingAsk.accept }}</UiButton>
    </template>
  </UiDialog>
  <UiDialog v-if="debugLogOpen" wide :title="t('burn.debugLogTitle')" @close="debugLogOpen = false">
    <pre class="debug-log mono selectable">{{ debugLogText || t('burn.debugLogEmpty') }}</pre>
    <template #actions>
      <UiButton variant="soft" size="lg" @click="openDebugLog">{{ t('burn.refreshLog') }}</UiButton>
      <UiButton variant="solid" size="lg" @click="debugLogOpen = false">{{ t('common.done') }}</UiButton>
    </template>
  </UiDialog>
  <ContributeDialog v-if="sharing && shareable" :preset="shareable" @close="sharing = false" />
  </section>
</template>

<script setup lang="ts">
import { mdiAlertOctagonOutline, mdiAlertOutline, mdiCheck, mdiCircleOutline, mdiClose, mdiFire, mdiFolderOpenOutline, mdiProgressClock, mdiRestart, mdiStar, mdiStarOutline } from '@mdi/js'
import { computed, ref, watch } from 'vue'
import ContributeDialog from '../components/ContributeDialog.vue'
import DrivePicker from '../components/DrivePicker.vue'
import HoloViewingGuide from '../components/HoloViewingGuide.vue'
import UiAdvanced from '../components/UiAdvanced.vue'
import UiButton from '../components/UiButton.vue'
import UiDialog from '../components/UiDialog.vue'
import UiIcon from '../components/UiIcon.vue'
import UiSelect from '../components/UiSelect.vue'
import UiSwitch from '../components/UiSwitch.vue'
import { call, openInBrowser, revealPath } from '../api'
import { ratingUrl } from '../catalog'
import { canBurn } from '../disc'
import { notifyError } from '../notices'
import { say, t } from '../i18n'
import { useEta } from '../eta'
import { isCd } from '../etaModel'
import { useProcess } from '../stores/process'
import { useStudio } from '../stores/studio'

const s = useStudio()
const p = useProcess()
const b = p.burnSettings
const r = computed(() => p.request)
const confirmStop = ref(false)
const hover = ref(0)
const scores = computed(() => [1, 2, 3, 4, 5].map((n) => t(`burn.score${n}`)))
/** A real burn that used a downloaded calibration: only then is there something to rate. */
const rating = computed(() => (p.status === 'done' && p.burned ? r.value?.rateIssue : undefined))
const shareable = computed(() => (p.status === 'done' && p.burned ? r.value?.shareable : undefined))
const sharing = ref(false)
const debugLogOpen = ref(false)
const debugLogText = ref('')
const testEngineOptions = computed(() => [
  { value: 'native', label: t('burn.testEngineNative') },
  { value: 'growisofs', label: t('burn.testEngineGrowisofs') },
])

function onTestEngineChange(val: string) {
  b.testEngine = val === 'growisofs' ? 'growisofs' : 'native'
}

interface DebugLogEntry {
  path: string
  exists: boolean
  sizeBytes: number
  totalLines: number
  tailLines: string[]
}

async function openDebugLog() {
  try {
    const res = await call<{ dir: string; files: Record<string, DebugLogEntry> }>('read_burn_debug_log', { tailLines: 120, file: 'all' })
    const parts: string[] = []
    for (const [key, entry] of Object.entries(res.files ?? {})) {
      if (!entry.exists || entry.totalLines === 0) continue
      parts.push(`=== [${key}] ${entry.path} (${entry.totalLines} lines, ${entry.sizeBytes} B) ===\n${entry.tailLines.join('\n')}`)
    }
    debugLogText.value = parts.join('\n\n')
    debugLogOpen.value = true
  } catch (e) {
    notifyError(String(e))
  }
}

async function rate(score: number) {
  try {
    await openInBrowser(ratingUrl(rating.value!, score))
  } catch (e) {
    notifyError(String(e))
  }
}
async function revealKeptIso() {
  if (!p.keptIsoPath) return
  try {
    await revealPath(p.keptIsoPath)
  } catch (e) {
    notifyError(String(e))
  }
}
const eta = useEta({ running: () => p.status === 'running', step: () => p.stepIndex, percent: () => p.percent, stepSeconds: p.stepSeconds, laterSeconds: p.laterSeconds, stepCurve: p.stepCurve })
const minutes = computed(() => Math.ceil(p.totalSeconds / 60))

const usable = computed(() => canBurn(s.drive) && speedOptions.value.length > 0)
const warning = computed(() => {
  const d = s.drive
  if (!d) return t('burn.warnNoDrive')
  if (d.probing) return t('drive.probing')
  switch (d.disc) {
    case 'none': return t('burn.warnNoDisc')
    case 'unsupported': return t('drive.unsupported', { type: d.mediaType })
    case 'written': return t('burn.warnNotBlank')
  }
  return speedOptions.value.length ? '' : t('burn.warnNoSpeed')
})

const speedOptions = computed(() => {
  const d = s.drive
  if (!d || !d.mediaPresent || d.probing) return []
  let speeds: number[] = []
  if (d.writeSpeeds && d.writeSpeeds.length > 0) {
    speeds = [...d.writeSpeeds]
  } else if (d.maxWriteSpeed && d.maxWriteSpeed > 0) {
    const candidates = isCd(d) ? [4, 8, 10, 16, 24, 32, 40, 48] : [2, 4, 6, 8, 12, 16]
    speeds = candidates.filter((x) => x <= d.maxWriteSpeed!)
  } else if (d.disc === 'erasable') {
    // Erased discs are only offered the safe end, as the native side does.
    speeds = isCd(d) ? [4] : [2, 4]
  } else if (d.disc === 'blank') {
    speeds = [2, 4, 8, 16]
  }
  speeds = Array.from(new Set(speeds)).sort((a, b) => a - b)
  return speeds.map((speed) => {
    let label = `${speed}x`
    // 4x is where DVD burns were measured; on a CD the slowest speed marks the dye best.
    if (speed === (isCd(d) ? speeds[0] : 4)) label += t('burn.recommended')
    else if (speed === speeds[speeds.length - 1] && speeds.length > 1) label += t('burn.fastest')
    return { value: String(speed), label }
  })
})

const speedString = computed({
  get: () => String(b.speed),
  set: (val: string) => {
    const num = Number(val)
    if (!Number.isNaN(num) && num > 0) {
      b.speed = num
    }
  },
})

watch(
  speedOptions,
  (options) => {
    if (!options.length) return
    const hasCurrent = options.some((o) => o.value === String(b.speed))
    if (!hasCurrent) {
      const has4x = options.some((o) => o.value === '4')
      if (has4x) {
        b.speed = 4
      } else {
        const nums = options.map((o) => Number(o.value))
        nums.sort((x, y) => Math.abs(x - 4) - Math.abs(y - 4))
        b.speed = nums[0]
      }
    }
  },
  { immediate: true },
)

watch(() => p.status, () => (confirmStop.value = false))
watch(() => p.dangerous, (d) => d || (confirmStop.value = false))

function stop() {
  confirmStop.value = false
  p.stop()
}
function stepState(i: number) {
  if (i < p.stepIndex || p.status === 'done') return 'past'
  return i === p.stepIndex ? (p.status === 'failed' ? 'failed' : 'current') : ''
}
function stepIcon(i: number) {
  return { past: mdiCheck, current: mdiProgressClock, failed: mdiClose, '': mdiCircleOutline }[stepState(i)]!
}
</script>

<style scoped>
.process { position: relative; flex: 1; min-width: 0; overflow: hidden; display: flex; align-items: center; padding-left: var(--oc-page-gutter); }
.lede { color: var(--oc-fg-default); white-space: pre-line; }
.steps { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: var(--oc-space-xs); color: var(--oc-fg-subtle); }
.steps li { display: flex; align-items: center; gap: var(--oc-space-xs); }
.steps .past { color: var(--oc-fg-muted); }
.steps .past svg { color: var(--oc-fg-success); }
.steps .current { color: var(--oc-fg-default); }
.steps .current svg { color: var(--oc-fg-accent); }
.steps .failed { color: var(--oc-fg-default); }
.steps .failed svg { color: var(--oc-fg-danger); }
.figure { font-size: 64px; line-height: 1; font-weight: 500; letter-spacing: -0.03em; color: var(--oc-fg-strong); }
.actions { display: flex; gap: var(--oc-space-sm); margin-top: var(--oc-space-sm); }
.rate { display: flex; flex-direction: column; gap: var(--oc-space-xs); padding: var(--oc-space-sm) var(--oc-space-md); border-radius: var(--oc-radius-control); background: var(--oc-bg-glass); box-shadow: var(--oc-glass-edge); backdrop-filter: blur(18px); }
.actions-inline { display: flex; }
.stars { display: flex; gap: 2px; }
.star { width: var(--oc-size-md); height: var(--oc-size-md); display: grid; place-items: center; border: 0; border-radius: var(--oc-radius-control); background: transparent; color: var(--oc-fg-muted); }
.star.on { color: var(--oc-fg-accent); }
.field { display: flex; flex-direction: column; gap: var(--oc-space-2xs); }
.field-head { display: flex; justify-content: space-between; align-items: baseline; }
.debug-log { max-height: 52vh; max-width: 72vw; overflow: auto; margin: 0; padding: var(--oc-space-sm); border-radius: var(--oc-radius-control); background: var(--oc-bg-subtle, rgba(0, 0, 0, 0.25)); font-size: 11px; line-height: 1.45; white-space: pre-wrap; word-break: break-all; }
</style>
