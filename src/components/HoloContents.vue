<template>
  <UiSection name="contents" :icon="mdiLayersOutline" :title="t('holo.contents')">
    <template #actions>
      <span class="adds" data-tutorial="holo.add">
        <UiButton v-if="!group.spin" icon-only variant="ghost" :icon="mdiCubeOutline" :disabled="loading" :aria-label="t('holo.addModel')" @click="$emit('add', 'model')" />
        <UiButton icon-only variant="ghost" :icon="mdiImageOutline" :aria-label="t('holo.addImage')" @click="$emit('add', 'picture')" />
        <UiButton icon-only variant="ghost" :icon="mdiFolderPlusOutline" :aria-label="t('holo.addSequenceFolder')" @click="$emit('add', 'sequenceFolder')" />
        <UiButton v-if="!group.spin" icon-only variant="ghost" :icon="mdiVideoOutline" :aria-label="t('holo.addVideo')" @click="$emit('add', 'video')" />
        <UiButton icon-only variant="ghost" :icon="mdiFormatText" :aria-label="t('holo.addText')" @click="$emit('add', 'text')" />
      </span>
    </template>
    <div ref="list" class="obj-list" role="listbox" aria-multiselectable="true" :aria-label="t('holo.contents')">
      <template v-for="item in group.items" :key="item.id">
        <div
          class="obj-row"
          role="option"
          tabindex="0"
          :data-drag-id="item.id"
          :aria-selected="picked.includes(item.id)"
          :class="{ on: picked.includes(item.id) && !(item.id === picked[0] && frame !== null), hidden: isModel(item) && !item.visible, dragging: drag.dragging.value.includes(item.id) }"
          @pointerdown="drag.start($event, item.id)"
          @pointermove="drag.move"
          @pointerup="drag.end"
          @pointercancel="drag.end"
          @keydown="drag.key($event, item.id)"
          @click="!drag.swallowClick() && $emit('pick', item.id, $event)"
          @keydown.enter.self.prevent="$emit('pick', item.id, $event)"
          @keydown.space.self.prevent="$emit('pick', item.id, $event)"
        >
          <span class="thumb-wrap" :class="{ stack: moving(item) }">
            <img v-if="isPicture(item) && thumbnails[item.path]" class="thumb" :src="thumbnails[item.path]" alt="" draggable="false" />
            <span v-else class="thumb"><UiIcon :path="isModel(item) ? mdiCubeOutline : mdiImageOutline" :size="16" class="muted" /></span>
            <template v-if="moving(item)">
              <span class="count" aria-hidden="true">{{ framesOf(item).length }}</span>
              <button type="button" class="expand" :class="{ open: expanded === item.id }" :aria-expanded="expanded === item.id" :aria-label="foldWords(item)" :data-tooltip="foldWords(item)" @click.stop="expanded = expanded === item.id ? null : item.id">
                <UiIcon :path="mdiChevronDown" :size="14" />
              </button>
            </template>
          </span>
          <span class="grow ellipsis" :data-tooltip="item.name" data-tooltip-overflow>{{ item.name }}</span>
          <span class="obj-tools">
            <UiButton v-if="isPicture(item) && !item.text && !group.spin" icon-only variant="ghost" :icon="mdiPlus" :aria-label="t('holo.framesAdd')" :disabled="framesOf(item).length >= MAX_ANIMATION_FRAMES" @click.stop="$emit('addFrames', item)" />
            <UiButton v-if="isModel(item)" icon-only variant="ghost" :icon="item.visible ? mdiEyeOutline : mdiEyeOffOutline" :aria-label="t(item.visible ? 'holo.hide' : 'holo.show')" @click.stop="$emit('toggle', together(item.id), !item.visible)" />
            <UiButton icon-only variant="ghost" :icon="mdiNumeric2BoxMultipleOutline" :aria-label="t('carve.duplicate')" @click.stop="$emit('duplicate', together(item.id))" />
            <UiButton icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.delete')" @click.stop="$emit('delete', together(item.id))" />
          </span>
        </div>
        <!-- An animation's frames, its own first, each placed and toned on its own. -->
        <UiFold v-if="moving(item)" class="frames" :open="expanded === item.id">
          <div :ref="(el) => (frameList = el as HTMLElement | null)" class="frame-list" role="group" :aria-label="t('holo.frames')">
            <div
              v-for="(f, k) in frameRows(item)"
              :key="f.id"
              class="obj-row frame-row"
              role="option"
              tabindex="0"
              :data-frame-id="f.id"
              :aria-selected="picked[0] === item.id && frame === k"
              :class="{ on: picked[0] === item.id && frame === k, dragging: frameDrag.dragging.value.includes(f.id) }"
              @pointerdown="frameDrag.start($event, f.id)"
              @pointermove="frameDrag.move"
              @pointerup="frameDrag.end"
              @pointercancel="frameDrag.end"
              @keydown="frameDrag.key($event, f.id)"
              @click="!frameDrag.swallowClick() && $emit('frame', item, k)"
              @keydown.enter.self.prevent="$emit('frame', item, k)"
              @keydown.space.self.prevent="$emit('frame', item, k)"
            >
              <img v-if="thumbnails[f.path]" class="thumb" :src="thumbnails[f.path]" alt="" draggable="false" />
              <span v-else class="thumb"><UiIcon :path="mdiImageOutline" :size="16" class="muted" /></span>
              <span class="grow ellipsis">{{ t('holo.frameN', { n: k + 1 }) }}</span>
              <span v-if="!group.spin" class="small muted tabular">{{ angle(item, k) }}</span>
              <span class="obj-tools">
                <UiButton icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.frameRemove')" @click.stop="$emit('removeFrame', item, f.id)" />
              </span>
            </div>
          </div>
        </UiFold>
      </template>
    </div>
    <div v-if="!group.items.length" class="empty small" aria-hidden="true">
      {{ t('holo.addHint') }}
      <UiIcon :path="mdiArrowTopRight" :size="14" />
    </div>
  </UiSection>
</template>

<script lang="ts">
export type AddKind = 'model' | 'picture' | 'sequenceFolder' | 'video' | 'text'
</script>

<script setup lang="ts">
// What a view group shows, top first: where two want the same disc, the higher wins.
import { mdiArrowTopRight, mdiChevronDown, mdiNumeric2BoxMultipleOutline, mdiCubeOutline, mdiEyeOffOutline, mdiEyeOutline, mdiFolderPlusOutline, mdiFormatText, mdiImageOutline, mdiLayersOutline, mdiPlus, mdiTrashCanOutline, mdiVideoOutline } from '@mdi/js'
import { computed, ref } from 'vue'
import { frameRows, framesOf, frameTilt, isAnimation, MAX_ANIMATION_FRAMES, setFrames } from '../holo/animation'
import { placedGroup, useListDrag } from '../holo/listDrag'
import { isModel, isPicture, type HoloImage, type HoloItem, type HoloPosition } from '../holo/scene'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiFold from './UiFold.vue'
import UiIcon from './UiIcon.vue'
import UiSection from './UiSection.vue'

const props = defineProps<{
  group: HoloPosition
  /** Picked models and pictures, the one being set first. */
  picked: string[]
  /** The frame of it picked, by its place. */
  frame: number | null
  /** By path. */
  thumbnails: Record<string, string>
  /** A model is being read. */
  loading: boolean
  /** `useSceneHistory`'s: a drag is one step. */
  history: { begin: () => void; finish: (changed: boolean) => void }
}>()
const emit = defineEmits<{
  pick: [id: string, e: MouseEvent | KeyboardEvent]
  frame: [image: HoloImage, k: number]
  add: [kind: AddKind]
  addFrames: [image: HoloImage]
  removeFrame: [image: HoloImage, frameId: string]
  toggle: [ids: string[], visible: boolean]
  duplicate: [ids: string[]]
  delete: [ids: string[]]
  /** The held items go to the place `to`, `id` among them (`placedGroup`). */
  place: [ids: string[], id: string, to: number]
}>()
/** The animation whose frames are listed. */
const expanded = defineModel<string | null>('expanded', { required: true })

const moving = (item: HoloItem): item is HoloImage => isPicture(item) && isAnimation(item)
const foldWords = (img: HoloImage) => t(expanded.value === img.id ? 'holo.framesHide' : 'holo.framesShow', { n: framesOf(img).length })
const angle = (img: HoloImage, k: number) => {
  const d = frameTilt(img, k)
  return `${d > 0 ? '+' : ''}${d.toFixed(1)}°`
}

const ids = () => props.group.items.map((x) => x.id)
/** What a row's own buttons and a drag of it act on: every picked row, in list order, when it is one of them, else itself. */
const together = (id: string) => (props.picked.includes(id) ? ids().filter((x) => props.picked.includes(x)) : [id])
const dragHistory = { begin: () => props.history.begin(), finish: (changed: boolean) => props.history.finish(changed) }

const list = ref<HTMLElement | null>(null)
const drag = useListDrag({ list, ids, group: together, place: (group, id, to) => emit('place', group, id, to), ...dragHistory })

const frameList = ref<HTMLElement | null>(null)
const opened = computed(() => props.group.items.filter(moving).find((i) => i.id === expanded.value))
const frameDrag = useListDrag({
  list: frameList,
  attr: 'data-frame-id',
  ids: () => (opened.value ? frameRows(opened.value).map((f) => f.id) : []),
  place: (group, id, to) => {
    if (opened.value) setFrames(opened.value, placedGroup(frameRows(opened.value), group, id, to))
  },
  ...dragHistory,
})
</script>

<style scoped src="./objList.css"></style>
<style scoped>
.adds { display: flex; gap: var(--oc-space-sm); }
.empty { display: flex; align-items: center; justify-content: center; gap: var(--oc-space-2xs); padding: var(--oc-space-sm) 0; color: var(--oc-fg-muted); }
/* An animation's thumbnail sits on the edges of the frames behind it, with their count on its corner. */
.thumb-wrap { position: relative; flex: none; display: grid; }
.stack .thumb { position: relative; box-shadow: 2px -2px 0 -1px var(--oc-bg-raised), 2px -2px 0 0 var(--oc-border-strong), 4px -4px 0 -1px var(--oc-bg-raised), 4px -4px 0 0 var(--oc-border-strong); }
.count { position: absolute; z-index: 1; top: -7px; right: -9px; min-width: 16px; height: 16px; padding: 0 4px; border-radius: 8px; background: var(--oc-accent); color: var(--oc-accent-fg); font-size: 10px; line-height: 16px; text-align: center; font-variant-numeric: tabular-nums; pointer-events: none; }
.expand { position: absolute; inset: 0; display: grid; place-items: center; padding: 0; border: 0; border-radius: 4px; background: var(--oc-bg-glass); color: var(--oc-fg-strong); cursor: pointer; opacity: 0; transition: opacity var(--oc-duration-quick) var(--oc-ease); }
.expand svg { transition: transform var(--oc-duration-fold) var(--oc-ease); }
.expand.open svg { transform: rotate(180deg); }
.thumb-wrap:hover .expand, .expand:focus-visible { opacity: 1; }
/* The list's gap folds away with the frames. */
.frames { margin-top: -2px; }
.frame-list { margin-top: 2px; position: relative; display: flex; flex-direction: column; gap: 2px; margin-left: var(--oc-space-lg); padding-left: var(--oc-space-xs); border-left: 1px solid var(--oc-border-default); }
.frame-row { height: 36px; }
.frame-row .thumb { width: 24px; height: 24px; }
.tabular { font-variant-numeric: tabular-nums; }
</style>
