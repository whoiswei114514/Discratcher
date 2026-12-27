<template>
  <UiSection name="crops" :icon="mdiContentCut" :title="t('holo.crops')">
    <div v-if="crops.length" ref="list" class="obj-list" role="listbox" :aria-label="t('holo.crops')">
      <div
        v-for="crop in crops"
        :key="crop.id"
        class="obj-row"
        role="option"
        tabindex="0"
        :data-drag-id="crop.id"
        :aria-selected="picked === crop.id"
        :class="{ on: picked === crop.id, hidden: !crop.visible, dragging: drag.dragging.value.includes(crop.id) }"
        @pointerdown="drag.start($event, crop.id)"
        @pointermove="drag.move"
        @pointerup="drag.end"
        @pointercancel="drag.end"
        @keydown="drag.key($event, crop.id)"
        @click="!drag.swallowClick() && $emit('pick', crop.id)"
        @keydown.enter.self.prevent="$emit('pick', crop.id)"
        @keydown.space.self.prevent="$emit('pick', crop.id)"
      >
        <img v-if="crop.kind === 'mask' && thumbnails[crop.path]" class="thumb" :src="thumbnails[crop.path]" alt="" draggable="false" />
        <span v-else class="thumb"><UiIcon :path="CROP_ICONS[crop.kind]" :size="16" class="muted" /></span>
        <span class="grow ellipsis" :data-tooltip="cropLabel(crop)" data-tooltip-overflow>{{ cropLabel(crop) }}</span>
        <span v-if="crop.mode === 'subtract'" class="small muted">{{ t('holo.cropMode.subtract') }}</span>
        <span class="obj-tools">
          <UiButton icon-only variant="ghost" :icon="crop.visible ? mdiEyeOutline : mdiEyeOffOutline" :aria-label="t(crop.visible ? 'holo.hide' : 'holo.show')" @click.stop="$emit('toggle', crop.id)" />
          <UiButton icon-only variant="ghost" :icon="mdiNumeric2BoxMultipleOutline" :aria-label="t('carve.duplicate')" @click.stop="$emit('duplicate', crop.id)" />
          <UiButton icon-only variant="ghost" :icon="mdiTrashCanOutline" :aria-label="t('holo.delete')" @click.stop="$emit('delete', crop.id)" />
        </span>
      </div>
    </div>
    <div v-if="crops.length > 1" class="small muted">{{ t('holo.cropOrderHint') }}</div>
    <div class="adds">
      <UiButton v-for="kind in KINDS" :key="kind" variant="ghost" :icon="CROP_ICONS[kind]" @click="$emit('add', kind)">{{ t(`holo.cropKind.${kind}`) }}</UiButton>
    </div>
  </UiSection>
</template>

<script setup lang="ts">
// Where on the disc a view group is seen: its crops, worked from the top down.
import { mdiNumeric2BoxMultipleOutline, mdiContentCut, mdiEyeOffOutline, mdiEyeOutline, mdiTrashCanOutline } from '@mdi/js'
import { ref } from 'vue'
import { CROP_ICONS, cropLabel } from '../holo/cropWords'
import { useListDrag } from '../holo/listDrag'
import type { CropKind, HoloCrop } from '../holo/scene'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiIcon from './UiIcon.vue'
import UiSection from './UiSection.vue'

const props = defineProps<{
  crops: HoloCrop[]
  picked: string | null
  /** By path. */
  thumbnails: Record<string, string>
  /** `useSceneHistory`'s: a drag is one step. */
  history: { begin: () => void; finish: (changed: boolean) => void }
}>()
const emit = defineEmits<{
  pick: [id: string]
  add: [kind: CropKind]
  toggle: [id: string]
  duplicate: [id: string]
  delete: [id: string]
  /** The held crops go to the place `to`, `id` among them (`placedGroup`). */
  place: [ids: string[], id: string, to: number]
}>()

const KINDS: CropKind[] = ['sector', 'polygon', 'circle', 'mask']
const list = ref<HTMLElement | null>(null)
const drag = useListDrag({
  list,
  ids: () => props.crops.map((c) => c.id),
  place: (ids, id, to) => emit('place', ids, id, to),
  begin: () => props.history.begin(),
  finish: (changed) => props.history.finish(changed),
})
</script>

<style scoped src="./objList.css"></style>
<style scoped>
.adds { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--oc-space-2xs); }
</style>
