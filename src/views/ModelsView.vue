<template>
  <div class="page page-flow">
    <div ref="list" class="flow">
      <h1>{{ t('models.title') }}</h1>
      <input ref="field" v-model.trim="query" :aria-label="t('models.codeLabel')" :placeholder="t('models.codeHint')" spellcheck="false" autocomplete="off" @focus="s.codeFocus = true" @blur="s.codeFocus = false" />

      <UiAdvanced>
        <div class="field">
          <span class="small muted">{{ t('models.size') }}</span>
          <UiSegmented v-model="size" :options="sizes" />
        </div>
        <div class="field">
          <span class="small muted">{{ t('models.media') }}</span>
          <UiSegmented v-model="media" :options="medias" />
        </div>
        <div class="field">
          <span class="small muted">{{ t('models.correction') }}</span>
          <UiSegmented v-model="correction" :options="corrections" />
        </div>
        <div class="field">
          <span class="small muted">{{ t('models.sort') }}</span>
          <UiSegmented v-model="order" :options="orders" />
        </div>
      </UiAdvanced>

      <div v-if="syncing && !index.length" class="small muted">{{ t('models.syncing') }}</div>

      <section v-for="g in sections" :key="g.key" class="group">
        <div class="small muted">{{ g.title }}</div>
        <div class="stage-list">
          <template v-for="grp in g.groups" :key="grp.key">
            <div
              v-if="grp.rows.length > 1"
              class="stage-row summary"
              :class="{ current: !!currentRow(grp), open: isPopoverOpen(grp.key) }"
              role="button"
              tabindex="0"
              aria-haspopup="dialog"
              :aria-expanded="isPopoverOpen(grp.key)"
              :aria-label="t('models.groupToggle', { n: grp.rows.length })"
              @click="togglePopover(grp, $event)"
              @mouseenter="openPopover(grp, $event)"
              @mouseleave="schedulePopoverClose"
              @keydown.enter.self="togglePopover(grp, $event)"
              @pointerenter="previewOn(groupHead(grp).look)"
              @pointerleave="previewOff"
            >
              <span class="lead disc-cycle" aria-hidden="true">
                <span
                  v-for="d in cycleDiscs(grp)"
                  :key="d.row.id"
                  class="cycle-disc disc-thumb"
                  :class="{ on: d.on }"
                  :style="{ '--dye': dyeOf(d.row.look) }"
                />
                <span class="state" :class="groupHead(grp).state" :data-tooltip="stateLabel[groupHead(grp).state]"><UiIcon :path="stateIcon[groupHead(grp).state]" /></span>
              </span>
              <div class="lines">
                <div v-if="groupHead(grp).look.stamperCode" class="ellipsis" :data-tooltip="groupHead(grp).look.stamperCode" data-tooltip-overflow>{{ groupHead(grp).look.stamperCode }}</div>
                <div v-else class="muted">{{ t('models.noCode') }}</div>
                <div class="meta badges">
                  <span :data-tooltip="t('models.groupTip', { n: grp.rows.length })"><UiIcon :path="mdiRulerSquareCompass" :size="12" /><span class="text">{{ t('models.groupCalibrations', { n: grp.rows.length }) }}</span></span>
                  <span><UiIcon :path="mdiAccountOutline" :size="12" /><span class="text">{{ t('models.groupCalibrators', { n: calibratorCount(grp) }) }}</span></span>
                  <span v-if="currentRow(grp)" class="inuse" :data-tooltip="t('models.inUse')"><UiIcon :path="mdiCheckCircleOutline" :size="12" /><span class="text">{{ inUseLabel(grp) }}</span></span>
                </div>
              </div>
              <button
                type="button"
                class="group-toggle"
                :class="{ open: isPopoverOpen(grp.key) }"
                aria-haspopup="dialog"
                :aria-expanded="isPopoverOpen(grp.key)"
                :aria-label="t('models.groupToggle', { n: grp.rows.length })"
                :data-tooltip="t('models.groupTip', { n: grp.rows.length })"
                @click.stop="togglePopover(grp, $event)"
              >
                <UiIcon :path="mdiChevronRight" />
              </button>
            </div>
            <template v-else>
              <div
                v-for="r in grp.rows"
                :key="r.id"
                class="stage-row"
                :class="{ current: inUse(r) }"
                :data-flip="r.id"
                :role="r.preset ? 'button' : undefined"
                :tabindex="r.preset ? 0 : undefined"
                :aria-pressed="r.preset ? inUse(r) : undefined"
                @click="r.preset && use(r)"
                @keydown.enter.self="r.preset && use(r)"
                @pointerenter="previewOn(r.look)"
                @pointerleave="previewOff"
              >
                <span class="lead disc-thumb" :style="{ '--dye': dyeOf(r.look) }" aria-hidden="true">
                  <span class="state" :class="r.state" :data-tooltip="stateLabel[r.state]"><UiIcon :path="stateIcon[r.state]" /></span>
                </span>
                <div class="lines">
                  <div v-if="r.look.stamperCode" class="ellipsis" :data-tooltip="r.look.stamperCode" data-tooltip-overflow>{{ r.look.stamperCode }}</div>
                  <div v-else class="muted">{{ t('models.noCode') }}</div>
                  <div class="meta badges">
                    <span v-if="r.look.mediaId" class="selectable"><UiIcon :path="mdiIdentifier" :size="12" /><span class="text" :data-tooltip="r.look.mediaId" data-tooltip-overflow>{{ r.look.mediaId }}</span></span>
                    <span v-if="r.brand"><UiIcon :path="mdiTagOutline" :size="12" /><span class="text" :data-tooltip="r.brand" data-tooltip-overflow>{{ r.brand }}</span></span>
                    <span><UiIcon :path="mdiDiameterVariant" :size="12" /><span class="text">{{ sizeLabel(r.size) }}</span></span>
                    <span v-if="r.corrected" class="corrected" :data-tooltip="t('models.correctedTip')"><UiIcon :path="mdiAngleAcute" :size="12" /><span class="text">{{ t('models.corrected') }}</span></span>
                    <span v-if="r.contributor" :data-tooltip="t('models.by', { name: r.contributor })"><UiIcon :path="mdiAccountOutline" :size="12" /><span class="text">{{ r.contributor }}</span></span>
                    <span v-else-if="r.preset" class="said" :class="r.state"><UiIcon :path="stateIcon[r.state]" :size="12" /><span class="text">{{ stateLabel[r.state] }}</span></span>
                  </div>
                </div>
                <span v-if="r.rating" class="rating small" :data-tooltip="t('models.rated', { n: r.rating.count })"><UiIcon :path="mdiStar" />{{ r.rating.average.toFixed(1) }}</span>
                <UiMenuButton v-if="r.preset" :icon="mdiDotsHorizontal" :label="t('models.more')" :actions="menuOf(r)" />
                <UiButton v-else icon-only variant="solid" :icon="mdiDownload" :aria-label="t('models.download')" :busy="saving === r.id" :disabled="!!saving" @click="use(r)" />
              </div>
            </template>
          </template>
        </div>
      </section>

      <div v-if="offline" class="notice warn">
        <UiIcon :path="mdiAlertOutline" />
        <div class="grow">{{ t('models.offline') }}</div>
        <UiButton class="retry" variant="ghost" :icon="mdiRefresh" :disabled="syncing" @click="sync(true)">{{ t('models.retry') }}</UiButton>
      </div>

      <div v-else-if="settled && !syncing && !rows.length" class="notice info">
        <UiIcon :path="mdiInformationOutline" />
        <div>{{ t('models.none', { q: settled }) }}</div>
      </div>

      <div class="fallback">
        <span class="grow small muted">{{ t('models.fallback') }}</span>
        <UiButton variant="ghost" :icon="mdiFileImportOutline" @click="importing = true">{{ t('import.open') }}</UiButton>
        <UiButton :variant="settled && !rows.length ? 'solid' : 'soft'" :icon="mdiDiscPlayer" @click="calibrate">{{ t('models.local') }}</UiButton>
      </div>
    </div>

    <Teleport to="body">
      <div
        v-if="popoverGroup"
        ref="popoverEl"
        class="group-popover"
        role="group"
        tabindex="-1"
        :aria-label="t('models.groupToggle', { n: popoverGroup.rows.length })"
        :style="popoverPlace"
        @mouseenter="cancelPopoverClose"
        @mouseleave="schedulePopoverClose"
      >
        <div class="group-popover-head">
          <span class="grow ellipsis title" :data-tooltip="popoverGroup.rows[0].look.stamperCode" data-tooltip-overflow>{{ popoverGroup.rows[0].look.stamperCode || t('models.noCode') }}</span>
          <span class="small muted">{{ t('models.groupCalibrations', { n: popoverGroup.rows.length }) }}</span>
        </div>
        <div class="group-popover-list">
          <div
            v-for="r in popoverGroup.rows"
            :key="r.id"
            class="stage-row pop-row"
            :class="{ current: inUse(r) }"
            :role="r.preset ? 'button' : undefined"
            :tabindex="r.preset ? 0 : undefined"
            :aria-pressed="r.preset ? inUse(r) : undefined"
            @click="r.preset && pickPopover(r)"
            @keydown.enter.self="r.preset && pickPopover(r)"
            @pointerenter="previewOn(r.look)"
            @pointerleave="previewOff"
          >
            <span class="lead disc-thumb" :style="{ '--dye': dyeOf(r.look) }" aria-hidden="true">
              <span class="state" :class="r.state" :data-tooltip="stateLabel[r.state]"><UiIcon :path="stateIcon[r.state]" /></span>
            </span>
            <div class="lines">
              <div class="ellipsis" :data-tooltip="popTitle(r)" data-tooltip-overflow>{{ popTitle(r) }}</div>
              <div class="meta badges">
                <span v-if="r.look.mediaId && popTitle(r) !== r.look.mediaId" class="selectable"><UiIcon :path="mdiIdentifier" :size="12" /><span class="text" :data-tooltip="r.look.mediaId" data-tooltip-overflow>{{ r.look.mediaId }}</span></span>
                <span v-if="r.brand && popTitle(r) !== r.brand"><UiIcon :path="mdiTagOutline" :size="12" /><span class="text" :data-tooltip="r.brand" data-tooltip-overflow>{{ r.brand }}</span></span>
                <span><UiIcon :path="mdiDiameterVariant" :size="12" /><span class="text">{{ sizeLabel(r.size) }}</span></span>
                <span v-if="r.corrected" class="corrected" :data-tooltip="t('models.correctedTip')"><UiIcon :path="mdiAngleAcute" :size="12" /><span class="text">{{ t('models.corrected') }}</span></span>
                <span v-if="r.contributor && popTitle(r) !== r.contributor" :data-tooltip="t('models.by', { name: r.contributor })"><UiIcon :path="mdiAccountOutline" :size="12" /><span class="text">{{ r.contributor }}</span></span>
                <span v-else-if="r.preset && popTitle(r) !== stateLabel[r.state]" class="said" :class="r.state"><UiIcon :path="stateIcon[r.state]" :size="12" /><span class="text">{{ stateLabel[r.state] }}</span></span>
              </div>
            </div>
            <span v-if="r.rating" class="rating small" :data-tooltip="t('models.rated', { n: r.rating.count })"><UiIcon :path="mdiStar" />{{ r.rating.average.toFixed(1) }}</span>
            <UiMenuButton v-if="r.preset" :icon="mdiDotsHorizontal" :label="t('models.more')" :actions="menuOf(r)" />
            <UiButton v-else icon-only variant="solid" :icon="mdiDownload" :aria-label="t('models.download')" :busy="saving === r.id" :disabled="!!saving" @click="pickPopover(r)" />
          </div>
        </div>
      </div>
    </Teleport>

    <ImportPresetDialog v-if="importing" :code="query" @close="importing = false" />
    <ContributeDialog v-if="shareTarget" :preset="shareTarget" @close="shareTarget = null" />
    <UiDialog v-if="editTarget" :title="t('models.edit')" @close="editTarget = null">
      <DiscLabelFields v-model:code="editCode" v-model:brand="editBrand" v-model:color="editColor" @submit="saveEdit" />
      <template #actions>
        <UiButton variant="ghost" @click="editTarget = null">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="solid" :disabled="!isValidDiscCode(editCode.trim())" @click="saveEdit">{{ t('models.save') }}</UiButton>
      </template>
    </UiDialog>
    <UiDialog v-if="deleteTarget" :title="t('presets.deleteTitle')" @close="deleteTarget = null">
      <p>{{ t('presets.deleteBody', { name: labelOf(deleteTarget) }) }}</p>
      <template #actions>
        <UiButton variant="ghost" @click="deleteTarget = null">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="danger" @click="remove">{{ t('common.delete') }}</UiButton>
      </template>
    </UiDialog>
  </div>
</template>

<script setup lang="ts">
import { mdiAccountOutline, mdiAlertOutline, mdiAngleAcute, mdiCheckCircleOutline, mdiChevronRight, mdiDotsHorizontal, mdiCloudOutline, mdiDiameterVariant, mdiDiscPlayer, mdiDownload, mdiExportVariant, mdiFileImportOutline, mdiHarddisk, mdiIdentifier, mdiInformationOutline, mdiOpenInNew, mdiPencilOutline, mdiRefresh, mdiRulerSquareCompass, mdiShareVariantOutline, mdiStar, mdiTagOutline, mdiTrashCanOutline } from '@mdi/js'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch, type CSSProperties } from 'vue'
import { call, loadIndex, loadPreset, openInBrowser, pickDataPath } from '../api'
import { byRating, issueOf, issueUrl, isValidDiscCode, labelOf, matches, mediaOf, normalizeCode, sanitizeDiscCode, sharedAs, sizeCm, sizeLabel, type CatalogEntry, type Rating } from '../catalog'
import ContributeDialog from '../components/ContributeDialog.vue'
import DiscLabelFields from '../components/DiscLabelFields.vue'
import ImportPresetDialog from '../components/ImportPresetDialog.vue'
import UiDialog from '../components/UiDialog.vue'
import UiButton from '../components/UiButton.vue'
import UiAdvanced from '../components/UiAdvanced.vue'
import UiIcon from '../components/UiIcon.vue'
import UiMenuButton, { type MenuItem } from '../components/UiMenuButton.vue'
import UiSegmented from '../components/UiSegmented.vue'
import { t } from '../i18n'
import { notifyError, notifySuccess } from '../notices'
import { flip } from '../flip'
import { lookOf } from '../discLook'
import { useStudio } from '../stores/studio'
import type { DiscGeometryPreset, PresetLook } from '../types'

/** The colour the big disc takes when the row is pointed at, laid over the sheen. A disc's
 *  own colour, given with its calibration, nearly covers it; one made up from its code is
 *  thin, a hint that tells one disc from the next on a closer look. */
const CHOSEN_COVER = 0.85
const MADE_UP_COVER = 0.3
function dyeOf(look: PresetLook) {
  const { tint, chosen } = lookOf(look)
  return `rgb(${tint.map((v) => Math.round(v * 255)).join(' ')} / ${chosen ? CHOSEN_COVER : MADE_UP_COVER})`
}

/** Typing settles before the list is rebuilt, so it never flickers through half-typed codes. */
const DEBOUNCE_MS = 200

/** How far a calibration has been taken. Ours go measured, burned, shared; a download is only held. */
type RowState = 'unverified' | 'tested' | 'contributed' | 'downloaded' | 'online'

interface Row {
  id: string
  state: RowState
  /** The library entry a calibration made here was shared as. */
  shared?: CatalogEntry
  /** What the disc preview draws: a library row carries enough for that. */
  look: PresetLook
  brand: string
  size: 8 | 12
  contributor: string
  rating: Rating | null
  /** Carries an angle correction: the disc's pitch ripples, kept from its own rungs. */
  corrected: boolean
  /** Null for a row that only exists in the library. */
  preset: DiscGeometryPreset | null
}

const stateLabel = computed<Record<RowState, string>>(() => ({
  unverified: t('models.state.unverified'),
  tested: t('models.state.tested'),
  contributed: t('models.state.contributed'),
  downloaded: t('models.state.downloaded'),
  online: t('models.inCloud'),
}))
const stateIcon: Record<RowState, string> = { unverified: mdiAlertOutline, tested: mdiInformationOutline, contributed: mdiCheckCircleOutline, downloaded: mdiHarddisk, online: mdiCloudOutline }

/** A row's lesser actions, behind its "more" button; using or downloading stays a button of its own. */
function menuOf(r: Row): MenuItem[] {
  const p = r.preset
  if (!p) return []
  const items: MenuItem[] = []
  if (r.shared) items.push({ key: 'shared', title: t('models.viewShared'), icon: mdiOpenInNew, run: () => viewShared(r.shared!) })
  else if (r.state !== 'downloaded') items.push({ key: 'share', title: t('models.share'), icon: mdiShareVariantOutline, disabled: !p.burnedAt, tooltip: p.burnedAt ? undefined : t('models.shareTip'), run: () => (shareTarget.value = p) })
  // Shared before angle corrections were kept, and has one now: the new version can go up beside the old.
  if (r.shared && r.corrected && !r.shared.corrected) items.push({ key: 'shareCorrected', title: t('models.shareCorrected'), icon: mdiShareVariantOutline, run: () => (shareTarget.value = p) })
  if (r.state === 'unverified' || r.state === 'tested') items.push({ key: 'edit', title: t('models.edit'), icon: mdiPencilOutline, run: () => startEdit(p) })
  items.push({ key: 'export', title: t('models.export'), icon: mdiExportVariant, run: () => exportPreset(p) })
  if (p.media !== 'cd') items.push({ key: 'exportDis', title: t('models.exportDis'), icon: mdiExportVariant, run: () => exportDis(p) })
  items.push({ key: 'delete', title: t('presets.delete', { name: labelOf(r.look) }), icon: mdiTrashCanOutline, danger: true, disabled: !!s.job, run: () => (deleteTarget.value = p) })
  return items
}

const sizes = computed(() => [{ value: '', label: t('models.sizeAll') }, { value: '12', label: '12 cm' }, { value: '8', label: '8 cm' }])
const orders = computed(() => [{ value: 'rating', label: t('models.sortRating') }, { value: 'new', label: t('models.sortNew') }])
const size = ref('')
const medias = computed(() => [{ value: '', label: t('models.sizeAll') }, { value: 'dvd', label: 'DVD' }, { value: 'cd', label: 'CD' }])
const media = ref('')
const corrections = computed(() => [{ value: '', label: t('models.sizeAll') }, { value: 'yes', label: t('models.corrected') }])
const correction = ref('')
const order = ref('rating')

const s = useStudio()
const field = ref<HTMLInputElement | null>(null)
const query = ref('')
/** What the list is built from: the field settles first. */
const settled = ref('')
const index = shallowRef<CatalogEntry[]>([])
const syncing = ref(false)
const offline = ref(false)
const saving = ref('')
/** The page's column, where rows are found to glide between the lists. */
const list = ref<HTMLElement | null>(null)
const importing = ref(false)
const shareTarget = ref<DiscGeometryPreset | null>(null)
const deleteTarget = ref<DiscGeometryPreset | null>(null)
const editTarget = ref<DiscGeometryPreset | null>(null)
const editCode = ref('')
const editBrand = ref('')
const editColor = ref('')

let typing = 0
watch(query, (v) => {
  clearTimeout(typing)
  typing = window.setTimeout(() => (settled.value = v), DEBOUNCE_MS)
})

/** The library row a calibration here stands for: the one it was downloaded as, or the one it was shared as. */
const libraryRowOf = (p: DiscGeometryPreset) => (issueOf(p.id) != null ? index.value.find((e) => e.id === p.id) : sharedAs(p, index.value))

function localRow(preset: DiscGeometryPreset): Row {
  const downloaded = issueOf(preset.id) != null
  const entry = libraryRowOf(preset)
  const shared = downloaded ? undefined : entry
  const state: RowState = downloaded ? 'downloaded' : shared ? 'contributed' : preset.burnedAt ? 'tested' : 'unverified'
  // Who made one downloaded, as the library says; one made here is the user's own.
  const contributor = downloaded ? (entry?.contributor ?? '') : ''
  const corrected = !!preset.angleCorrection?.length
  return { id: preset.id, state, shared, look: preset, brand: preset.brand ?? '', size: sizeCm(preset), contributor, rating: entry?.rating ?? null, corrected, preset }
}

// Local rows and library rows together: an empty query lists both, downloading one moves it up.
// The library leaves out only what is already here: one downloaded, or the user's own shared.
// Others' calibrations of the same disc stay listed.
const split = computed(() => {
  const want = Number(size.value) || 0
  const fits = (cm: number, family: 'dvd' | 'cd') => (!want || cm === want) && (!media.value || family === media.value)
  const corrected = (has: boolean) => !correction.value || has
  const local = s.presets.filter((p) => fits(sizeCm(p), mediaOf(p)) && corrected(!!p.angleCorrection?.length) && matches(p, settled.value))
  const here = new Set(s.presets.flatMap((p) => libraryRowOf(p)?.id ?? []))
  const remote = index.value
    .filter((e) => e.verified && fits(e.size, mediaOf(e)) && corrected(!!e.corrected) && matches(e, settled.value) && !here.has(e.id))
    .sort(order.value === 'rating' ? byRating : (a, b) => b.createdAt.localeCompare(a.createdAt))
  // The chosen order holds for both groups: a downloaded or shared calibration has the library's rating too.
  const newest = (a: Row, b: Row) => (b.preset?.createdAt ?? '').localeCompare(a.preset?.createdAt ?? '')
  const rated = (a: Row, b: Row) => (b.rating?.average ?? -1) - (a.rating?.average ?? -1) || (b.rating?.count ?? 0) - (a.rating?.count ?? 0) || newest(a, b)
  return {
    local: local.map(localRow).sort(order.value === 'rating' ? rated : newest),
    remote: remote.map((entry): Row => ({ id: entry.id, state: 'online', look: entry, brand: entry.brand, size: entry.size, contributor: entry.contributor, rating: entry.rating, corrected: !!entry.corrected, preset: null })),
  }
})
const rows = computed(() => [...split.value.local, ...split.value.remote])

interface RowGroup {
  key: string
  rows: Row[]
}

/** Rows stay sorted; several calibrations of one printed ring code fold into one entry. */
function groupRows(section: string, list: Row[]): RowGroup[] {
  const groups: RowGroup[] = []
  const seen = new Map<string, RowGroup>()
  for (const r of list) {
    const code = normalizeCode(r.look.stamperCode ?? '')
    const key = `${section}:${code || r.id}`
    const hit = seen.get(key)
    if (hit) hit.rows.push(r)
    else {
      const group = { key, rows: [r] }
      seen.set(key, group)
      groups.push(group)
    }
  }
  return groups
}

const sections = computed(() =>
  [
    { key: 'local', title: t('models.mine'), groups: groupRows('local', split.value.local) },
    { key: 'online', title: t('models.online'), groups: groupRows('online', split.value.remote) },
  ].filter((g) => g.groups.length),
)

/** Moving between rows must not blink back to the selected preset in between. */
let previewTimer = 0
function previewOn(look: PresetLook) {
  clearTimeout(previewTimer)
  s.discPreview = look
}
function previewOff() {
  clearTimeout(previewTimer)
  previewTimer = window.setTimeout(() => {
    if (!s.discPreview || s.view === 'models') s.discPreview = null
  }, 90)
}

/** The group's face is the calibration in use, or the best ranked one. */
function groupHead(g: RowGroup): Row {
  return g.rows.find(inUse) ?? g.rows[0]
}

/** How many different people calibrated this ring code; local calibrations count as one. */
function calibratorCount(g: RowGroup): number {
  return new Set(g.rows.map((r) => r.contributor.trim().toLowerCase() || 'self')).size
}

/** The calibration of this group in use, if any. */
function currentRow(g: RowGroup): Row | undefined {
  return g.rows.find(inUse)
}

/** What tells the calibration in use apart, for the summary row's badge: brand, then contributor, then how far it has come. */
function inUseLabel(g: RowGroup): string {
  const r = currentRow(g)
  if (!r) return ''
  const name = r.brand.trim() || r.contributor.trim() || stateLabel.value[r.state]
  return name ? t('models.inUseOf', { name }) : t('models.inUse')
}

/**
 * A popover child's heading: the shared ring code is in the popover's head, so each child leads
 * with whatever tells it apart — brand, then contributor, then MID, then how far it has come.
 * Badges below drop whichever of these the heading already says.
 */
function popTitle(r: Row): string {
  return r.brand.trim() || r.contributor.trim() || r.look.mediaId?.trim() || stateLabel.value[r.state]
}

// ---- The group's popover, set on the page itself beside its summary row ----
// Stacking: menus and panels use --oc-z-overlay (2000) and dialogs sit at 1000 (UiDialog), so the
// popover stays below both (see .group-popover) — a "···" menu opened from a child, and any dialog
// it opens, always draws over it instead of being covered by it.
const POP_GAP_PX = 10
const POPOVER_CLOSE_DELAY = 180
let popoverCloseTimer: ReturnType<typeof setTimeout> | undefined
const POP_EDGE_PX = 8
const popoverKey = ref<string | null>(null)
const popoverAnchor = ref<DOMRect | null>(null)
const popoverEl = ref<HTMLElement | null>(null)
const popoverTrigger = ref<HTMLElement | null>(null)
const popoverSize = ref({ width: 0, height: 0 })

const popoverGroup = computed<RowGroup | null>(() => {
  if (!popoverKey.value) return null
  for (const sec of sections.value) {
    const g = sec.groups.find((gr) => gr.key === popoverKey.value)
    if (g) return g.rows.length > 1 ? g : null
  }
  return null
})
const isPopoverOpen = (key: string) => popoverKey.value === key

const popoverPlace = computed<CSSProperties>(() => {
  const r = popoverAnchor.value
  if (!r) return {}
  const { width: w, height: h } = popoverSize.value
  // Beside the row on the right; when there is no room there, flip to its left if that side has more.
  const rightRoom = window.innerWidth - r.right - POP_GAP_PX - POP_EDGE_PX
  const leftRoom = r.left - POP_GAP_PX - POP_EDGE_PX
  const toLeft = w > 0 && rightRoom < w && leftRoom > rightRoom
  const idealLeft = toLeft ? r.left - POP_GAP_PX - w : r.right + POP_GAP_PX
  const maxLeft = Math.max(POP_EDGE_PX, window.innerWidth - w - POP_EDGE_PX)
  const left = Math.min(Math.max(POP_EDGE_PX, idealLeft), maxLeft)
  // Aligned with the row's top, kept inside the window's top and bottom edges.
  const maxTop = h > 0 ? Math.max(POP_EDGE_PX, window.innerHeight - h - POP_EDGE_PX) : Math.max(POP_EDGE_PX, window.innerHeight - POP_EDGE_PX)
  const top = Math.min(Math.max(POP_EDGE_PX, r.top), maxTop)
  return { left: `${left}px`, top: `${top}px` }
})

function measurePopover() {
  const box = popoverEl.value?.getBoundingClientRect()
  if (box && (box.width !== popoverSize.value.width || box.height !== popoverSize.value.height)) popoverSize.value = { width: box.width, height: box.height }
}

function onOutsidePopover(e: PointerEvent) {
  const t = e.target as Node
  if (popoverEl.value?.contains(t) || popoverTrigger.value?.contains(t)) return
  // A child's "···" menu is teleported to the body, outside this popover's DOM, and the dialog it
  // may open is too: a press on either must not close the popover out from under them (that would
  // unmount the menu before its click could run). They outrank the popover, so they stay usable.
  if (t instanceof Element && t.closest('[role="menu"], [role="dialog"], .back')) return
  closePopover()
}
function onPopoverKey(e: KeyboardEvent) {
  if (e.key !== 'Escape') return
  const t = e.target as Node
  // An open menu or dialog takes Escape first; the popover is the next layer down.
  if (t instanceof Element && t.closest('[role="menu"], [role="dialog"], .back')) return
  e.preventDefault()
  closePopover(true)
}
function onPopoverScroll(e: Event) {
  // Scrolling inside the popover is reading it; scrolling the page strands it.
  if (e.target instanceof Node && popoverEl.value?.contains(e.target)) return
  closePopover()
}
function onPopoverResize() {
  closePopover()
}
function listenPopover(on: boolean) {
  const act = on ? 'addEventListener' : 'removeEventListener'
  document[act]('pointerdown', onOutsidePopover as EventListener, true)
  document[act]('keydown', onPopoverKey as EventListener, true)
  document[act]('scroll', onPopoverScroll, true)
  window[act]('resize', onPopoverResize)
}

function closePopover(refocus = false) {
  cancelPopoverClose()
  popoverKey.value = null
  popoverAnchor.value = null
  popoverSize.value = { width: 0, height: 0 }
  listenPopover(false)
  if (refocus) popoverTrigger.value?.focus({ preventScroll: true })
  popoverTrigger.value = null
}

function cancelPopoverClose() {
  if (popoverCloseTimer !== undefined) clearTimeout(popoverCloseTimer)
  popoverCloseTimer = undefined
}

function schedulePopoverClose() {
  cancelPopoverClose()
  popoverCloseTimer = setTimeout(() => {
    popoverCloseTimer = undefined
    if (document.querySelector('[role="menu"], [role="dialog"], .back')) return
    closePopover()
  }, POPOVER_CLOSE_DELAY)
}

function openPopover(g: RowGroup, e: Event) {
  cancelPopoverClose()
  if (popoverKey.value === g.key) return
  void showPopover(g, e)
}

async function togglePopover(g: RowGroup, e: Event) {
  const cur = e.currentTarget as HTMLElement | null
  const trigger = cur?.closest<HTMLElement>('.stage-row') ?? cur
  if (!trigger) return
  if (popoverKey.value === g.key) return closePopover()
  await showPopover(g, e, true)
}

async function showPopover(g: RowGroup, e: Event, focus = false) {
  const cur = e.currentTarget as HTMLElement | null
  const trigger = cur?.closest<HTMLElement>('.stage-row') ?? cur
  if (!trigger) return
  popoverTrigger.value = trigger
  popoverAnchor.value = trigger.getBoundingClientRect()
  popoverSize.value = { width: 0, height: 0 }
  popoverKey.value = g.key
  listenPopover(true)
  await nextTick()
  measurePopover()
  if (popoverKey.value !== g.key) return
  if (focus) popoverEl.value?.focus({ preventScroll: true })
}

onBeforeUnmount(cancelPopoverClose)

/**
 * Picking from the popover: a local calibration is used and the popover closes. A download keeps
 * it open while it runs (its busy button shows the wait); `flip` only looks under the page list,
 * which the teleported popover is outside of, so the downloaded row simply fades in as a local row
 * — and the watcher below closes the popover if the group is left with one calibration or none.
 */
async function pickPopover(r: Row) {
  await use(r)
  if (r.preset) closePopover()
}

// Gone or down to one calibration (deleted, downloaded, recoded): no popover for it any more.
watch(popoverGroup, (g) => {
  if (popoverKey.value && !g) closePopover()
})
// Its rows changed: take its new size so it stays inside the window.
watch(
  () => popoverGroup.value?.rows.map((r) => r.id).join('|'),
  async () => {
    await nextTick()
    measurePopover()
  },
)

/** Collapsed discs cross-fade through the group on their own; reduced motion shows the head. */
const CAROUSEL_MS = 3000
const reducedMotion = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches
const carouselTick = ref(0)
let carouselTimer = 0
onMounted(() => {
  if (!reducedMotion) {
    carouselTimer = window.setInterval(() => {
      if (s.view === 'models' && document.visibilityState !== 'hidden') carouselTick.value++
    }, CAROUSEL_MS)
  }
})
onBeforeUnmount(() => {
  clearInterval(carouselTimer)
  clearTimeout(previewTimer)
  closePopover()
})

function cyclePhase(key: string) {
  let h = 0
  for (let i = 0; i < key.length; i++) h = (h * 31 + key.charCodeAt(i)) >>> 0
  return h % 7
}

function cycleDiscs(g: RowGroup): { row: Row; on: boolean }[] {
  const n = g.rows.length
  if (n <= 1) return [{ row: g.rows[0], on: true }]
  const active = reducedMotion ? 0 : (carouselTick.value + cyclePhase(g.key)) % n
  return g.rows.map((row, i) => ({ row, on: i === active }))
}

/** A retried sync reports how it went; the automatic one on entry stays quiet. */
async function sync(announce = false) {
  if (syncing.value) return
  syncing.value = true
  try {
    index.value = await loadIndex()
    offline.value = false
    if (announce) notifySuccess(t('models.synced'))
  } catch {
    offline.value = true
    if (announce) notifyError(t('models.offline'))
  } finally {
    syncing.value = false
  }
}

watch(
  () => s.view,
  async (v) => {
    if (v !== 'models') return
    void sync()
    await nextTick()
    field.value?.focus()
  },
  { immediate: true },
)

// The drive names the disc it holds, so the library can be searched for exactly
// that disc without typing anything. What the user typed is never overwritten.
watch([() => s.view, () => s.drive?.mediaId], ([view, mid]) => {
  if (view !== 'models' || !mid || query.value) return
  query.value = mid
})

/** A download saves the geometry and stays put; the row turns local and can then be used. */
/** The calibration every page works with now. */
const inUse = (r: Row) => !!r.preset && r.preset.id === s.preset?.id

async function use(r: Row) {
  saving.value = r.id
  try {
    if (!r.preset) {
      const preset = await download(r.id)
      // Kept under the same id, so the row glides from the library into this machine's list.
      await flip(list.value, async () => {
        await call('save_preset', { preset })
        await s.refreshPresets()
      })
      notifySuccess(t('models.downloaded'))
      return
    }
    // Chosen here and kept: the page stays, the row shows it is the one in use.
    s.presetId = r.preset.id
  } catch (e) {
    notifyError(String(e))
  } finally {
    saving.value = ''
  }
}

/** The geometry behind a row that is not on this machine yet: one folder, one request. */
async function download(id: string) {
  try {
    return await loadPreset(id)
  } catch (e) {
    throw String(e).includes('404') ? t('models.gone') : t('models.offline')
  }
}

/** A local calibration goes out as the same JSON the library publishes for it. */
async function exportPreset(preset: DiscGeometryPreset) {
  const name = (labelOf(preset) || preset.id).replace(/[\\/:*?"<>|]/g, '-')
  const path = await pickDataPath(`${name}.json`)
  if (!path) return
  try {
    await call('export_preset', { path, preset })
    notifySuccess(t('models.exported'))
  } catch (e) {
    notifyError(String(e))
  }
}

/** DiscImageStudio has the same cubic but no angle correction; say how much that leaves out. */
async function exportDis(preset: DiscGeometryPreset) {
  const name = labelOf(preset) || preset.id
  const path = await pickDataPath(`${name.replace(/[\\/:*?"<>|]/g, '-')}.dis.json`)
  if (!path) return
  try {
    const dropped = await call<number>('export_dis_preset', { path, preset, name })
    notifySuccess(dropped >= 0.05 ? t('models.exportedDisLoss', { deg: dropped.toFixed(2) }) : t('models.exportedDis'))
  } catch (e) {
    notifyError(String(e))
  }
}

function viewShared(entry: CatalogEntry) {
  openInBrowser(issueUrl(entry)).catch((e) => notifyError(String(e)))
}

/**
 * A calibration is named by the code printed on the disc, so renaming one means correcting that code.
 * Only before it is shared: the library recognises a contribution by its code.
 */
function startEdit(preset: DiscGeometryPreset) {
  editTarget.value = preset
  editCode.value = sanitizeDiscCode(preset.stamperCode)
  editBrand.value = preset.brand ?? ''
  editColor.value = preset.color ?? ''
}

async function saveEdit() {
  const preset = editTarget.value
  if (!preset) return
  editTarget.value = null
  try {
    await call('save_preset', { preset: { ...preset, stamperCode: editCode.value.trim(), brand: editBrand.value.trim(), color: editColor.value } })
    await s.refreshPresets()
  } catch (e) {
    notifyError(String(e))
  }
}

async function remove() {
  const id = deleteTarget.value?.id
  deleteTarget.value = null
  if (!id) return
  try {
    await call('delete_preset', { id })
    if (s.presetId === id) s.presetId = ''
    await s.refreshPresets()
    notifySuccess(t('presets.deleted'))
  } catch (e) {
    notifyError(String(e))
  }
}

function calibrate() {
  // The media ID filled in for searching is not the disc's code; many stampers share it.
  s.pendingCode = query.value === s.drive?.mediaId ? '' : sanitizeDiscCode(query.value)
  s.view = 'calibrate'
}
</script>

<style scoped>
input { width: 100%; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border: 0; border-radius: var(--oc-radius-control); background: var(--oc-field-on-stage); box-shadow: var(--oc-glass-edge); }
input:focus-visible { box-shadow: var(--oc-focus-ring); }
input::placeholder { color: var(--oc-fg-muted); }
.group { display: flex; flex-direction: column; gap: var(--oc-space-xs); }
.group-toggle { flex: none; width: var(--oc-size-md); height: var(--oc-size-md); display: grid; place-items: center; border: 0; padding: 0; background: transparent; box-shadow: none; color: var(--oc-fg-muted); transition: color var(--oc-duration-quick) var(--oc-ease); }
.group-toggle:hover, .group-toggle:focus-visible, .group-toggle.open { color: var(--oc-fg-default); }
/* The calibrations of one ring code, beside their summary row: a glass card over the stage, its
   children scrolling when there are too many to fit. Below UiDialog (1000) and the overlay menus
   (--oc-z-overlay, 2000), above the page, so those layers always draw over it. */
.group-popover { position: fixed; z-index: 999; width: min(400px, calc(100vw - 16px)); min-width: min(380px, calc(100vw - 16px)); max-height: calc(100vh - 16px); display: flex; flex-direction: column; gap: var(--oc-space-sm); padding: var(--oc-space-sm); background: var(--oc-bg-glass); border: 0; border-radius: var(--oc-radius-surface); box-shadow: var(--oc-glass-edge), var(--oc-shadow-lg); outline: none; backdrop-filter: blur(var(--oc-glass-blur)); }
.stage-row.summary.open { --row-hover: var(--oc-bg-accent-subtle); }
.group-popover:focus-visible { box-shadow: var(--oc-shadow-lg); }
.group-popover-head { display: flex; align-items: baseline; gap: var(--oc-space-sm); padding: 0 var(--oc-space-2xs); }
.group-popover-list { min-height: 0; flex: 1 1 auto; overflow-y: auto; display: flex; flex-direction: column; gap: var(--oc-card-gap); }
/* Rows inside the card sit on it directly, not as glass on glass. */
.pop-row { background-color: transparent; backdrop-filter: none; box-shadow: none; }
.pop-row.current { box-shadow: inset 0 0 0 1px var(--oc-accent); }
.stage-row > .lead.disc-cycle { background: none; }
.cycle-disc { position: absolute; inset: 0; opacity: 0; transition: opacity 700ms var(--oc-ease); }
.cycle-disc.on { opacity: 1; }
@media (prefers-reduced-motion: reduce) {
  .cycle-disc { transition: none; }
}
.disc-cycle .state { z-index: 2; }
/* A small disc for each row; its badge says how far the calibration has come. */
.state { position: absolute; right: -3px; bottom: -3px; width: 16px; height: 16px; display: grid; place-items: center; border-radius: 50%; background: var(--oc-bg-surface); color: var(--oc-fg-muted); }
.state svg { width: 12px; height: 12px; }
.state.contributed, .said.contributed { color: var(--oc-fg-success); }
.state.tested, .said.tested { color: var(--oc-fg-accent); }
.state.unverified, .said.unverified { color: var(--oc-fg-warning); }
/* The library's facts as badges, each with its icon; a long one ends in an ellipsis and shows in full on hover. */
.stage-row .meta.badges { gap: var(--oc-space-2xs); }
.stage-row .meta.badges > span { display: inline-flex; align-items: center; gap: 3px; max-width: 160px; height: 18px; padding: 0 6px; border-radius: var(--oc-radius-pill); background: var(--oc-bg-raised); font-size: var(--oc-text-xs); }
.stage-row .meta.badges > span + span::before { content: none; }
.stage-row .meta.badges svg { flex: none; }
.stage-row .meta.badges .text { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.meta.badges > .corrected { color: var(--oc-fg-accent); background: var(--oc-bg-accent-subtle); }
.meta.badges > .said.contributed { background: var(--oc-bg-success-subtle); }
.meta.badges > .said.tested { background: var(--oc-bg-accent-subtle); }
.meta.badges > .said.unverified { background: var(--oc-bg-warning-subtle); }
.fallback { display: flex; align-items: center; gap: var(--oc-space-sm); padding-top: var(--oc-space-md); border-top: 1px solid var(--oc-border-muted); }
.rating { display: inline-flex; align-items: center; gap: 2px; color: var(--oc-fg-accent); }
.rating svg { width: 14px; height: 14px; }
.field { display: flex; flex-direction: column; gap: var(--oc-space-2xs); }
.retry { flex: none; align-self: center; }
</style>
