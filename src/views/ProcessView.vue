<template>
  <section class="process">
    <div v-if="r" class="flow">
      <h1 class="process-title">{{ say(r.title) }}<VersionMark v-if="r.version" :version="r.version" /></h1>
      <p v-if="say(r.note)" class="lede">{{ say(r.note) }}</p>

      <div v-if="r.viewing && r.viewing.length > 1" class="guides" role="tablist" :aria-label="t('holo.positions')">
        <span class="small muted">{{ t('holo.positions') }}</span>
        <UiButton v-for="(v, i) in r.viewing" :key="i" role="tab" :aria-selected="i === guideAt" :variant="i === guideAt ? 'soft' : 'ghost'" @click="guideAt = i">{{ v.group }}</UiButton>
      </div>
      <HoloViewingGuide v-if="guide" :key="guideAt" v-bind="guide" />

      <template v-if="p.status === 'confirm'">
        <DrivePicker />
        <div v-if="warning" class="notice warn">
          <UiIcon :path="mdiAlertOutline" />
          <div>{{ warning }}</div>
        </div>
        <p class="small muted">{{ t(s.drive?.rewritable ? 'burn.estimateRw' : 'burn.estimate', { n: minutes }) }}</p>
        <UiAdvanced>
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
          <UiSwitch v-model="b.verify">{{ t('burn.verify') }}</UiSwitch>
        </UiAdvanced>
        <div class="actions">
          <UiButton variant="solid" size="lg" :icon="mdiFire" :disabled="!usable" @click="p.start()">{{ t('burn.start') }}</UiButton>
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
          <span v-if="p.eta" class="muted">{{ p.eta }}</span>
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
            <UiIcon class="muted" :path="mdiOpenInNew" :size="12" />
          </div>
        </div>

        <div v-if="shareable" class="rate">
          <div class="actions-inline"><UiButton variant="soft" @click="sharing = true">{{ t('burn.share') }}</UiButton></div>
        </div>

        <div class="actions">
          <template v-if="p.redo">
            <UiButton variant="solid" size="lg" :icon="mdiRestart" @click="p.redo.run()">{{ say(p.redo.label) }}</UiButton>
            <UiButton v-if="p.status === 'failed' && p.canReport" variant="ghost" size="lg" :icon="mdiMessageAlertOutline" external :disabled="reporting" :data-tooltip="t('diag.reportTip')" @click="reportIssue">{{ t('diag.report') }}</UiButton>
            <UiButton variant="ghost" size="lg" @click="p.close()">{{ t('common.back') }}</UiButton>
          </template>
          <template v-else-if="p.status === 'done' || p.status === 'failed'">
            <UiButton :variant="p.status === 'done' ? 'solid' : 'soft'" size="lg" @click="p.close()">{{ t(p.status === 'done' ? 'common.done' : 'common.back') }}</UiButton>
            <UiButton v-if="p.status === 'failed' && p.canReport" variant="ghost" size="lg" :icon="mdiMessageAlertOutline" external :disabled="reporting" :data-tooltip="t('diag.reportTip')" @click="reportIssue">{{ t('diag.report') }}</UiButton>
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
  <UiDialog v-if="p.pendingAsk" :title="t(p.pendingAsk.accept ? 'burn.riskTitle' : 'burn.wrongDiscTitle')" @close="p.answerAsk(false)">
    <p class="selectable">{{ p.pendingAsk.question }}</p>
    <template v-if="p.pendingAsk.switches">
      <div v-if="switchOptions.length" class="field">
        <span class="small muted">{{ t('burn.midSwitch') }}</span>
        <UiSelect v-model="switchTo" :label="t('burn.midSwitch')" :options="switchOptions" />
      </div>
      <p v-else>{{ t('burn.midNone') }}<a class="library" role="button" tabindex="0" @click="toLibrary" @keydown.enter="toLibrary">{{ t('burn.midLibrary') }}</a></p>
    </template>
    <template #actions>
      <UiButton variant="ghost" size="lg" @click="p.answerAsk(false)">{{ t('common.cancel') }}</UiButton>
      <UiButton v-if="p.pendingAsk.accept" variant="danger" size="lg" @click="p.answerAsk(true)">{{ p.pendingAsk.accept }}</UiButton>
      <UiButton v-if="p.pendingAsk.switches && switchOptions.length" variant="solid" size="lg" @click="burnSwitched">{{ t('burn.midUse') }}</UiButton>
    </template>
  </UiDialog>
  <ContributeDialog v-if="sharing && shareable" :preset="shareable" @close="sharing = false" />
  </section>
</template>

<script setup lang="ts">
import { mdiAlertOctagonOutline, mdiAlertOutline, mdiCheck, mdiCircleOutline, mdiClose, mdiFire, mdiMessageAlertOutline, mdiOpenInNew, mdiProgressClock, mdiRestart, mdiStar, mdiStarOutline } from '@mdi/js'
import { computed, defineAsyncComponent, ref, watch } from 'vue'
import ContributeDialog from '../components/ContributeDialog.vue'
import DrivePicker from '../components/DrivePicker.vue'
import UiAdvanced from '../components/UiAdvanced.vue'
import UiButton from '../components/UiButton.vue'
import UiDialog from '../components/UiDialog.vue'
import UiIcon from '../components/UiIcon.vue'
import UiSelect from '../components/UiSelect.vue'
import UiSwitch from '../components/UiSwitch.vue'
import VersionMark from '../components/VersionMark.vue'
import { openInBrowser } from '../api'
import { labelOf, ratingUrl, sizeCm } from '../catalog'
import { burnSpeeds, canBurn, settledSpeed } from '../disc'
import { openDiagnosticsReport } from '../diag'
import { notifyError } from '../notices'
import { say, t } from '../i18n'
import { isCd } from '../etaModel'
import { useProcess } from '../stores/process'
import { useStudio } from '../stores/studio'
import { appVersion } from '../updater'

// Lazy-loaded so Three.js stays out of the startup chunks until a hologram burn shows its viewing guide.
const HoloViewingGuide = defineAsyncComponent(() => import('../components/HoloViewingGuide.vue'))

const s = useStudio()
const p = useProcess()
const b = p.burnSettings
const r = computed(() => p.request)
/** Which view group's guide is shown, where they are lit differently. */
const guideAt = ref(0)
const guide = computed(() => r.value?.viewing?.[guideAt.value] ?? r.value?.viewing?.[0])
const confirmStop = ref(false)
const hover = ref(0)
const scores = computed(() => [1, 2, 3, 4, 5].map((n) => t(`burn.score${n}`)))
/** A real burn that used a downloaded calibration: only then is there something to rate. */
const rating = computed(() => (p.status === 'done' && p.burned ? r.value?.rateIssue : undefined))
const shareable = computed(() => (p.status === 'done' && p.burned ? r.value?.shareable : undefined))
const sharing = ref(false)

async function rate(score: number) {
  try {
    await openInBrowser(ratingUrl(rating.value!, score))
  } catch (e) {
    notifyError(String(e))
  }
}

const reporting = ref(false)
async function reportIssue() {
  if (reporting.value) return
  reporting.value = true
  try {
    await openDiagnosticsReport(appVersion.value, s.drive)
  } catch (e) {
    notifyError(String(e))
  } finally {
    reporting.value = false
  }
}
// ---- The disc is not the one the calibration was made on ----
/** The calibrations here that are for this disc, best rated first, of the size the design is made for. */
const switchOptions = computed(() =>
  s.fitting
    .filter((c) => s.preset && sizeCm(c.preset) === sizeCm(s.preset))
    .map(({ preset, rating }) => ({ value: preset.id, label: rating ? `${labelOf(preset)} · ${t('burn.midRated', { score: rating.average.toFixed(1), n: rating.count })}` : labelOf(preset) })),
)
const switchTo = ref('')
watch(() => p.pendingAsk, (asked) => {
  if (asked?.switches) switchTo.value = switchOptions.value[0]?.value ?? ''
}, { immediate: true })
function burnSwitched() {
  s.presetId = switchTo.value
  p.answerAsk(true)
}
/** The library opens searching for the disc in the drive. */
function toLibrary() {
  p.answerAsk(false)
  p.close()
  s.view = 'models'
}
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
    case 'erasable': return t('burn.warnErase')
  }
  return speedOptions.value.length ? '' : t('burn.warnNoSpeed')
})

const speedOptions = computed(() => {
  const d = s.drive
  const speeds = burnSpeeds(d)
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

watch(speedOptions, () => (b.speed = settledSpeed(burnSpeeds(s.drive), b.speed)), { immediate: true })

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
.library { color: var(--oc-fg-accent); cursor: pointer; }
.library:hover { text-decoration: underline; }
.guides { display: flex; flex-wrap: wrap; align-items: center; gap: var(--oc-space-2xs); }
.process { position: relative; flex: 1; min-width: 0; overflow: hidden; display: flex; align-items: center; padding-left: var(--oc-page-gutter); }
.process-title { display: flex; align-items: center; gap: var(--oc-space-2xs); }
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
.actions { display: flex; flex-wrap: wrap; gap: var(--oc-space-sm); margin-top: var(--oc-space-sm); }
.rate { display: flex; flex-direction: column; gap: var(--oc-space-xs); padding: var(--oc-space-sm) var(--oc-space-md); border-radius: var(--oc-radius-control); background: var(--oc-bg-glass); box-shadow: var(--oc-glass-edge); backdrop-filter: blur(18px); }
.actions-inline { display: flex; }
.stars { display: flex; align-items: center; gap: 2px; }
.star { width: var(--oc-size-md); height: var(--oc-size-md); display: grid; place-items: center; border: 0; border-radius: var(--oc-radius-control); background: transparent; color: var(--oc-fg-muted); }
.star.on { color: var(--oc-fg-accent); }
.field-head { display: flex; justify-content: space-between; align-items: baseline; }
</style>