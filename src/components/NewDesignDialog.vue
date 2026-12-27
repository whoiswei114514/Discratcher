<template>
  <UiDialog wide :title="t('wizard.title')" @close="busy || $emit('close')">
    <div class="layout">
      <div class="pick" role="listbox" :aria-label="t('wizard.templates')" tabindex="0" @keydown="onGridKey">
        <section v-for="g in groups" :key="g.key" class="group" role="group" :aria-label="g.title">
          <header class="group-head">
            <span class="group-title">{{ g.title }}</span>
            <span v-if="g.cards.length" class="count">{{ g.cards.length }}</span>
            <span class="grow"></span>
            <UiButton
              v-if="g.key === 'library'"
              class="head-btn"
              variant="ghost"
              icon-only
              :icon="mdiRefresh"
              :disabled="community.state === 'loading'"
              :aria-label="t('wizard.libraryRefresh')"
              :data-tooltip="t('wizard.libraryRefresh')"
              @click="loadCommunity(true)"
            />
            <UiButton
              v-if="g.key === 'library'"
              class="head-btn"
              variant="ghost"
              icon-only
              :icon="mdiOpenInNew"
              :aria-label="t('wizard.libraryPage')"
              @click="openInBrowser(TEMPLATES_REPOSITORY_URL)"
            />
          </header>

          <div v-if="g.key === 'library' && community.state === 'failed'" class="notice warn">
            <UiIcon :path="mdiCloudOffOutline" />
            <div class="grow">{{ t('wizard.communityFailed') }}</div>
            <UiButton class="notice-btn" variant="ghost" :icon="mdiRefresh" @click="loadCommunity()">{{ t('wizard.retry') }}</UiButton>
          </div>
          <div v-else-if="g.key === 'library' && community.state === 'offline'" class="notice warn">
            <UiIcon :path="mdiCloudOffOutline" />
            <div class="grow">{{ t('wizard.communityOffline') }}</div>
            <UiButton class="notice-btn" variant="ghost" :icon="mdiRefresh" @click="loadCommunity()">{{ t('wizard.retry') }}</UiButton>
          </div>

          <div v-if="g.cards.length || (g.key === 'library' && community.state === 'loading')" class="grid">
            <button
              v-for="c in g.cards"
              :key="c.key"
              :ref="(el) => (cardEls[c.key] = el as HTMLElement | null)"
              type="button"
              role="option"
              class="card"
              tabindex="-1"
              :aria-selected="picked === c.key"
              :class="{ on: picked === c.key }"
              @click="picked = c.key"
              @dblclick="useCard"
            >
              <span class="figure">
                <img v-if="c.thumb && thumbUrls[c.thumb]" :src="thumbUrls[c.thumb]" alt="" />
                <span v-else-if="c.key === 'blank'" class="blank-mark"><DiscMark /></span>
                <UiIcon v-else :path="c.icon" :size="24" />
              </span>
              <span class="card-text">
                <span class="card-name ellipsis" :data-tooltip="c.title" data-tooltip-overflow>{{ c.title }}</span>
                <span class="card-tag ellipsis">{{ c.tag }}</span>
              </span>
            </button>
            <template v-if="g.key === 'library' && community.state === 'loading' && !g.cards.length">
              <span v-for="n in 3" :key="n" class="card skeleton" aria-hidden="true">
                <span class="figure"></span>
                <span class="card-text"><span class="bar"></span><span class="bar short"></span></span>
              </span>
            </template>
          </div>
          <div v-else-if="g.key === 'library' && community.state === 'ready'" class="empty">{{ t('wizard.libraryEmpty') }}</div>
        </section>
      </div>

      <div class="detail">
        <div class="info">
          <div class="preview">
            <img v-if="current?.thumb && thumbUrls[current.thumb]" :src="thumbUrls[current.thumb]" alt="" />
            <span v-else-if="current?.key === 'blank'" class="blank-mark"><DiscMark /></span>
            <UiIcon v-else-if="current" :path="current.icon" :size="40" />
          </div>
          <div class="title-row">
            <div class="detail-name grow">{{ current?.title }}</div>
            <UiButton
              v-if="current?.local"
              variant="ghost"
              icon-only
              :icon="mdiTrashCanOutline"
              :aria-label="t('wizard.deleteTemplateShort')"
              :disabled="busy"
              @click="removing = current.local.name"
            />
          </div>
          <!-- Where it comes from, and who made it when that is known. -->
          <div v-if="current" class="meta">
            <template v-if="current.community">
              <span class="fact" :data-tooltip="t('wizard.source')"><UiIcon :path="mdiBookshelf" :size="14" />{{ t('wizard.library') }}</span>
              <a class="fact" role="button" tabindex="0" :data-tooltip="t('wizard.contributor')" @click="openInBrowser(profileOf(current.community))" @keydown.enter="openInBrowser(profileOf(current.community))"><UiIcon :path="mdiAccountOutline" :size="14" />{{ current.community.author.name || current.community.author.login }}<UiIcon :path="mdiOpenInNew" :size="12" /></a>
            </template>
            <template v-else-if="current.builtin">
              <span class="fact" :data-tooltip="t('wizard.source')"><UiIcon :path="mdiPackageVariantClosed" :size="14" />{{ t('wizard.builtin') }}</span>
              <a class="fact" role="button" tabindex="0" :data-tooltip="t('wizard.author')" @click="openInBrowser(REPOSITORY_URL)" @keydown.enter="openInBrowser(REPOSITORY_URL)"><UiIcon :path="mdiAccountOutline" :size="14" />Discratcher<UiIcon :path="mdiOpenInNew" :size="12" /></a>
            </template>
            <span v-else class="fact" :data-tooltip="t('wizard.source')"><UiIcon :path="mdiHarddisk" :size="14" />{{ t('wizard.savedHere') }}</span>
          </div>
          <p v-if="current?.description" class="desc">{{ current.description }}</p>
          <div v-if="current?.newer" class="notice info">
            <UiIcon :path="mdiInformationOutline" />
            <div class="grow">{{ t('wizard.newer') }}</div>
            <UiButton class="notice-btn" variant="ghost" :icon="mdiDownload" :disabled="busy" @click="download(current.newer)">{{ t('wizard.update') }}</UiButton>
          </div>
        </div>

        <div v-if="inLibrary" class="form">
          <p class="small muted">{{ t('wizard.downloadHint') }}</p>
          <div v-if="error" class="notice danger">
            <UiIcon :path="mdiAlertCircleOutline" />
            <div>{{ error }}</div>
          </div>
        </div>
        <div v-else class="form">
          <label class="field">
            <span class="label">{{ t('holo.designName') }}</span>
            <input v-model="name" class="text-input" autocomplete="off" spellcheck="false" @input="nameTouched = true" @keydown.enter.prevent="create" />
            <span v-if="nameError" class="field-error">{{ nameError }}</span>
          </label>
          <div class="field">
            <span class="label">{{ t('holo.designLocation') }}</span>
            <div class="location">
              <span class="path" :data-tooltip="location || undefined"><bdi>{{ location }}</bdi></span>
              <UiButton :disabled="busy" @click="chooseLocation">{{ t('holo.chooseLocation') }}</UiButton>
            </div>
          </div>
          <UiAdvanced>
            <label class="field">
              <span class="label">{{ t('wizard.description') }}</span>
              <textarea v-model="description" class="text-input area" rows="3"></textarea>
            </label>
          </UiAdvanced>
          <div v-if="error" class="notice danger">
            <UiIcon :path="mdiAlertCircleOutline" />
            <div>{{ error }}</div>
          </div>
        </div>
      </div>
    </div>

    <UiDialog v-if="removing" :title="t('wizard.deleteTemplateTitle')" @close="removing = ''">
      <p>{{ t('wizard.deleteTemplateBody', { name: removingTitle }) }}</p>
      <template #actions>
        <UiButton variant="ghost" @click="removing = ''">{{ t('common.cancel') }}</UiButton>
        <UiButton variant="danger" @click="removeTemplate">{{ t('common.delete') }}</UiButton>
      </template>
    </UiDialog>

    <template #actions>
      <UiLoading v-if="busy && loading" bare :label="t('holo.opening')" :progress="loading" />
      <UiButton variant="ghost" :disabled="busy" @click="$emit('close')">{{ t('common.cancel') }}</UiButton>
      <UiButton v-if="inLibrary" variant="solid" :icon="mdiDownload" :disabled="busy" @click="download(current!.community!)">{{ busy ? t('wizard.downloading') : t('wizard.download') }}</UiButton>
      <UiButton v-else variant="solid" :disabled="!canCreate" @click="create">{{ busy ? t('wizard.creating') : t('wizard.create') }}</UiButton>
    </template>
  </UiDialog>
</template>

<script setup lang="ts">
import { mdiAccountOutline, mdiAlertCircleOutline, mdiBookshelf, mdiCloudOffOutline, mdiDownload, mdiEarth, mdiFlowerOutline, mdiHarddisk, mdiInformationOutline, mdiOpenInNew, mdiPackageVariantClosed, mdiRefresh, mdiShapeOutline, mdiTrashCanOutline } from '@mdi/js'
import { computed, onMounted, reactive, ref, watch } from 'vue'
import { call, defaultDesignLocation, loadIndex, openInBrowser, pickFolder } from '../api'
import { contributorHere, contributors, REPOSITORY_URL } from '../catalog'
import { communityThumb, fetchCommunity, profileOf, TEMPLATES_REPOSITORY_URL, type CommunityTemplate } from '../holo/community'
import { designNameError, joinFolderPath, type DesignFolderState } from '../holo/designFolder'
import type { LocalTemplate } from '../holo/templates'
import { t } from '../i18n'
import { useStudio } from '../stores/studio'
import DiscMark from './DiscMark.vue'
import UiAdvanced from './UiAdvanced.vue'
import UiButton from './UiButton.vue'
import UiDialog from './UiDialog.vue'
import UiIcon from './UiIcon.vue'
import UiLoading, { type Loading } from './UiLoading.vue'

/** Where a new design starts from. A template keeps its own lamp; a blank design starts under the default one. */
export type DesignStart =
  | { kind: 'blank' }
  /** A template on this machine, by its folder: the user's own, or one downloaded from the library. */
  | { kind: 'local'; name: string }
  /** The contributor disc, made for `login` with everyone else who has shared a calibration. */
  | { kind: 'thanks'; login: string; others: string[] }
export interface DesignTarget {
  name: string
  dir: string
  location: string
  description: string
}

const props = defineProps<{
  /** Makes the design and saves it in its folder; a failure stays in the dialog. */
  create: (start: DesignStart, target: DesignTarget) => Promise<void>
  /** How far the design being made has been read. */
  loading?: Loading | null
  /** The card picked at first, by key. */
  pick?: string
}>()
defineEmits<{ close: [] }>()
const s = useStudio()

// ---- The templates: those on this machine, then those in the library not yet here ----
const local = ref<LocalTemplate[]>([])
const community = reactive<{ state: 'loading' | 'ready' | 'offline' | 'failed'; templates: CommunityTemplate[] }>({ state: 'loading', templates: [] })
const thumbUrls = reactive<Record<string, string>>({})

interface Card {
  key: string
  title: string
  tag: string
  icon: string
  description?: string | null
  thumb?: string
  /** On this machine, by its folder. */
  local?: LocalTemplate
  /** From the library: where it came from, for one already here. */
  community?: CommunityTemplate
  /** A newer version of one already here, there to download. */
  newer?: CommunityTemplate
  /** Comes with the app. */
  builtin?: boolean
}
const latest = computed(() => new Map(community.templates.map((c) => [c.id, c])))
/** Who shared a calibration from here, as the library has it, and everyone else who has; null for someone who has not. */
const thanks = ref<{ login: string; others: string[] } | null>(null)
/** The library has answered, so the contributor disc is known to be offered or not. */
const thanksKnown = ref(false)
async function loadThanks() {
  try {
    const index = await loadIndex()
    const login = contributorHere(s.presets, index)
    thanks.value = login ? { login, others: contributors(index).filter((n) => n !== login) } : null
  } catch {
    thanks.value = null
  } finally {
    thanksKnown.value = true
  }
}
const localCards = computed<Card[]>(() => [
  { key: 'blank', title: t('template.empty'), tag: t('wizard.blankTag'), icon: '', builtin: true },
  ...(thanks.value ? [{ key: 'thanks', title: t('thanks.title'), tag: t('thanks.tag'), icon: mdiFlowerOutline, description: t('thanks.description'), builtin: true }] : []),
  ...local.value.map((u): Card => {
    const base = { key: `local:${u.name}`, description: u.description, local: u }
    if (!u.source) return { ...base, title: u.name, tag: t('wizard.savedHere'), icon: mdiShapeOutline }
    const now = latest.value.get(u.source.id)
    return { ...base, title: u.source.name, tag: t('wizard.fromLibrary'), icon: mdiEarth, thumb: u.source.thumb, community: u.source, newer: now && now.version > u.source.version ? now : undefined }
  }),
])
const libraryCards = computed<Card[]>(() => {
  const here = new Set(local.value.flatMap((u) => (u.source ? [u.source.id] : [])))
  return community.templates
    .filter((c) => !here.has(c.id))
    .map((c) => ({
      key: `library:${c.id}`,
      title: c.name,
      tag: c.author.name || c.author.login,
      icon: mdiEarth,
      description: c.description,
      thumb: c.thumb,
      community: c,
    }))
})
const groups = computed(() => [
  { key: 'local', title: t('wizard.local'), cards: localCards.value },
  { key: 'library', title: t('wizard.library'), cards: libraryCards.value },
])
/** In the order shown, for the arrow keys. */
const cards = computed(() => groups.value.flatMap((g) => g.cards))

const picked = ref(props.pick ?? 'blank')
const current = computed(() => cards.value.find((c) => c.key === picked.value))
/** One in the library and not yet here: it is looked at, and downloaded before it is used. */
const inLibrary = computed(() => !!current.value?.key.startsWith('library:'))
// One deleted is not left picked.
watch([cards, thanksKnown], ([list]) => {
  // The contributor disc picked at the start shows once the library has answered.
  if (picked.value === 'thanks' && !thanksKnown.value) return
  if (!list.some((c) => c.key === picked.value)) picked.value = list[0]?.key ?? ''
})


watch(
  () => cards.value.map((c) => c.thumb).filter((x): x is string => !!x),
  (paths) => {
    for (const p of paths) if (!(p in thumbUrls)) {
      thumbUrls[p] = ''
      communityThumb(p).then((url) => (thumbUrls[p] = url), () => {})
    }
  },
)

async function loadLocal() {
  try {
    local.value = await call('design_templates')
  } catch {
    local.value = []
  }
}
async function loadCommunity(latest = false) {
  community.state = 'loading'
  try {
    const l = await fetchCommunity(latest)
    community.templates = l.templates
    community.state = l.offline ? 'offline' : 'ready'
  } catch {
    community.state = 'failed'
  }
}

const removing = ref('')
const removingTitle = computed(() => {
  const u = local.value.find((x) => x.name === removing.value)
  return u?.source?.name ?? removing.value
})
async function removeTemplate() {
  const n = removing.value
  removing.value = ''
  try {
    await call('design_template_delete', { name: n })
  } catch (e) {
    error.value = String(e)
  }
  await loadLocal()
}

// ---- The design's name and folder, asked here so creating saves it straight away ----
const name = ref('')
const nameTouched = ref(false)
const description = ref('')
const location = ref('')
const error = ref('')
const busy = ref(false)
const nameError = computed(() => designNameError(name.value.trim()))
const canCreate = computed(() => !busy.value && !!current.value && !nameError.value && !!location.value.trim())

/** The template's name, numbered past any folder already there. */
async function suggestName() {
  const base = current.value?.key === 'blank' ? t('holo.untitled') : (current.value?.title ?? t('holo.untitled'))
  for (let i = 1; i < 50; i++) {
    const candidate = i === 1 ? base : `${base} ${i}`
    try {
      const state = await call<DesignFolderState>('design_folder_state', { dir: joinFolderPath(location.value, candidate) })
      if (state === 'missing' || state === 'empty') return candidate
    } catch {
      return candidate
    }
  }
  return base
}
async function refreshName() {
  if (nameTouched.value || !location.value) return
  const n = await suggestName()
  if (!nameTouched.value) name.value = n
}
watch([picked, location], () => void refreshName())
watch([name, picked], () => (error.value = ''))

async function chooseLocation() {
  const p = await pickFolder(location.value || undefined)
  if (p) location.value = p
}

async function create() {
  const c = current.value
  if (!canCreate.value || !c) return
  const target: DesignTarget = { name: name.value.trim(), location: location.value.trim(), dir: joinFolderPath(location.value.trim(), name.value.trim()), description: description.value.trim() }
  busy.value = true
  error.value = ''
  try {
    const state = await call<DesignFolderState>('design_folder_state', { dir: target.dir })
    if (state !== 'missing' && state !== 'empty') {
      error.value = t('wizard.folderTaken')
      return
    }
    const start: DesignStart = c.local
      ? { kind: 'local', name: c.local.name }
      : c.key === 'thanks' && thanks.value
        ? { kind: 'thanks', ...thanks.value }
        : { kind: 'blank' }
    await props.create(start, target)
  } catch (e) {
    error.value = String(e)
  } finally {
    busy.value = false
  }
}

/** Keeps `template` on this machine, a version already here giving way, and picks it there. */
async function download(template: CommunityTemplate) {
  if (busy.value) return
  busy.value = true
  error.value = ''
  try {
    const name = await call<string>('community_template_download', { template })
    await loadLocal()
    picked.value = `local:${name}`
  } catch (e) {
    error.value = String(e)
  } finally {
    busy.value = false
  }
}

/** What Enter or a double click does: download one from the library, create from any other. */
function useCard() {
  if (inLibrary.value && current.value?.community) void download(current.value.community)
  else void create()
}

// ---- Keyboard: arrows move through the cards as laid out, Enter creates ----
const cardEls: Record<string, HTMLElement | null> = {}
/** The card beside `from` in that direction: left and right in reading order, up and down to the nearest row. */
function neighbour(from: number, key: string) {
  const list = cards.value
  if (key === 'ArrowRight' || key === 'ArrowLeft') return list[from + (key === 'ArrowRight' ? 1 : -1)]
  const box = (c: (typeof list)[number]) => cardEls[c.key]?.getBoundingClientRect()
  const here = box(list[from])
  if (!here) return undefined
  const down = key === 'ArrowDown'
  const rows = list.flatMap((c) => {
    const r = box(c)
    return r && (down ? r.top > here.top + 1 : r.top < here.top - 1) ? [{ c, r }] : []
  })
  if (!rows.length) return undefined
  const row = down ? Math.min(...rows.map((x) => x.r.top)) : Math.max(...rows.map((x) => x.r.top))
  const centre = (r: DOMRect) => r.left + r.width / 2
  return rows
    .filter((x) => Math.abs(x.r.top - row) < 1)
    .sort((x, y) => Math.abs(centre(x.r) - centre(here)) - Math.abs(centre(y.r) - centre(here)))[0]?.c
}
function onGridKey(e: KeyboardEvent) {
  if (e.key === 'Enter') {
    e.preventDefault()
    useCard()
    return
  }
  if (!['ArrowRight', 'ArrowLeft', 'ArrowDown', 'ArrowUp'].includes(e.key)) return
  e.preventDefault()
  const next = neighbour(Math.max(0, cards.value.findIndex((c) => c.key === picked.value)), e.key)
  if (!next) return
  picked.value = next.key
  cardEls[next.key]?.focus()
  cardEls[next.key]?.scrollIntoView({ block: 'nearest' })
}

onMounted(async () => {
  void loadLocal()
  void loadThanks()
  void loadCommunity()
  location.value = s.designLocation || (await defaultDesignLocation())
})
</script>

<style scoped>
/* One height whatever is listed or opened: each side scrolls inside it. */
.layout { display: grid; grid-template-columns: minmax(0, 1fr) 264px; gap: var(--oc-space-md); height: min(540px, calc(100vh - 180px)); }

/* ---- Templates ---- */
.pick { min-height: 0; overflow-y: auto; display: flex; flex-direction: column; gap: var(--oc-space-lg); padding: 2px; outline: none; }
.group { display: flex; flex-direction: column; gap: var(--oc-space-sm); }
.group-head { display: flex; align-items: center; gap: var(--oc-space-xs); height: var(--oc-size-sm); }
.group-title { font-size: var(--oc-text-sm); font-weight: 600; color: var(--oc-fg-muted); }
.count { min-width: 18px; height: 18px; padding: 0 5px; display: inline-grid; place-items: center; border-radius: var(--oc-radius-pill); background: var(--oc-bg-raised); color: var(--oc-fg-muted); font-size: var(--oc-text-xs); }
.head-btn { width: var(--oc-size-sm); height: var(--oc-size-sm); color: var(--oc-fg-muted); }
.notice-btn { flex: none; align-self: center; height: var(--oc-size-sm); margin: -2px 0; }
.empty { padding: var(--oc-space-lg) 0; text-align: center; font-size: var(--oc-text-sm); color: var(--oc-fg-subtle); }

.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(132px, 1fr)); gap: var(--oc-space-sm); }
.card { display: flex; flex-direction: column; gap: var(--oc-space-xs); padding: var(--oc-space-xs); border: 1px solid var(--oc-border-muted); border-radius: var(--oc-radius-control); background: var(--oc-bg-surface); color: var(--oc-fg-default); text-align: left; min-width: 0; cursor: pointer; transition: border-color var(--oc-duration-quick) var(--oc-ease), background-color var(--oc-duration-quick) var(--oc-ease); }
.card:hover { border-color: var(--oc-border-strong); }
.card.on { border-color: var(--oc-accent); }
.card:focus-visible { outline: none; box-shadow: var(--oc-focus-ring); }
.figure { display: grid; place-items: center; aspect-ratio: 4 / 3; border-radius: calc(var(--oc-radius-control) - 2px); background: var(--oc-bg-base); color: var(--oc-fg-muted); overflow: hidden; }
.figure img { width: 100%; height: 100%; object-fit: cover; }
/* A blank design: an empty disc, drawn to the frame's size. */
.blank-mark { width: 52%; }
.card-text { display: flex; flex-direction: column; gap: 1px; padding: 0 2px 2px; min-width: 0; }
.card-name { font-weight: 600; }
.card-tag { font-size: var(--oc-text-xs); color: var(--oc-fg-muted); }
.card.skeleton { cursor: default; pointer-events: none; }
.card.skeleton .figure, .bar { animation: pulse 1.4s var(--oc-ease) infinite; }
.bar { display: block; height: 10px; margin: 3px 0; border-radius: 5px; background: var(--oc-bg-raised); }
.bar.short { width: 55%; }
@keyframes pulse { 50% { opacity: 0.45; } }
@media (prefers-reduced-motion: reduce) { .card.skeleton .figure, .bar { animation: none; } }

/* ---- Detail: what was picked, then the new design's name and folder right under it ---- */
.detail { display: flex; flex-direction: column; min-width: 0; min-height: 0; overflow-y: auto; padding: 2px; }
.info { flex: none; display: flex; flex-direction: column; gap: var(--oc-space-xs); }
.preview { flex: none; display: grid; place-items: center; aspect-ratio: 4 / 3; margin-bottom: var(--oc-space-xs); border-radius: var(--oc-radius-control); background: var(--oc-bg-base); color: var(--oc-fg-muted); overflow: hidden; }
.preview img { width: 100%; height: 100%; object-fit: contain; }
.title-row { display: flex; align-items: center; gap: var(--oc-space-xs); min-height: var(--oc-size-md); }
.detail-name { font-size: var(--oc-text-lg); font-weight: 600; color: var(--oc-fg-strong); overflow-wrap: anywhere; }
.meta { display: flex; align-items: center; flex-wrap: wrap; gap: var(--oc-space-xs) var(--oc-space-md); font-size: var(--oc-text-sm); color: var(--oc-fg-muted); }
.fact { display: inline-flex; align-items: center; gap: 4px; }
.desc { margin: var(--oc-space-2xs) 0 0; font-size: var(--oc-text-sm); line-height: 1.5; color: var(--oc-fg-default); white-space: pre-wrap; overflow-wrap: anywhere; }

.form { flex: none; display: flex; flex-direction: column; gap: var(--oc-space-sm); padding-top: var(--oc-space-md); margin-top: var(--oc-space-sm); border-top: 1px solid var(--oc-border-muted); }
.label { font-size: var(--oc-text-sm); color: var(--oc-fg-muted); }
.field-error { font-size: var(--oc-text-sm); color: var(--oc-fg-danger); }
.text-input { width: 100%; min-width: 0; height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border: 1px solid transparent; border-radius: var(--oc-radius-control); background: var(--oc-bg-input); color: var(--oc-fg-default); font: inherit; }
.text-input:focus { outline: none; border-color: var(--oc-accent); }
.text-input.area { height: auto; padding: var(--oc-space-xs) var(--oc-space-sm); resize: none; line-height: 1.5; }
.location { display: flex; align-items: center; gap: var(--oc-space-xs); min-width: 0; }
/* The end of a path names the folder, so it is the start that gives way. */
.path { flex: 1; min-width: 0; height: var(--oc-size-md); line-height: var(--oc-size-md); padding: 0 var(--oc-space-sm); border-radius: var(--oc-radius-control); background: var(--oc-bg-block); border: 1px solid var(--oc-border-muted); color: var(--oc-fg-muted); font-size: var(--oc-text-sm); overflow: hidden; white-space: nowrap; text-overflow: ellipsis; direction: rtl; text-align: left; }
.location > :not(.path) { flex: none; }
</style>
