<template>
  <div ref="list" class="positions" role="tablist" data-tutorial="holo.positions" :aria-label="t('holo.positions')">
    <UiButton
      v-for="(q, i) in positions"
      :key="q.id"
      role="tab"
      class="pos"
      :data-pos="q.id"
      :aria-selected="picked.includes(q.id)"
      :variant="picked.includes(q.id) ? 'soft' : 'ghost'"
      :class="{ lead: many && q.id === shown.id, dragging: drag.dragging.value.includes(q.id) }"
      :data-tooltip="t(positions.length > 1 ? 'holo.positionTabHint' : 'holo.pickMore')"
      @pointerdown="drag.start($event, q.id)"
      @pointermove="drag.move"
      @pointerup="drag.end"
      @pointercancel="drag.end"
      @keydown="drag.key($event, q.id)"
      @click="!drag.swallowClick() && $emit('pick', q.id, $event)"
    >{{ i + 1 }}</UiButton>
    <UiButton icon-only variant="ghost" :icon="mdiPlus" :disabled="positions.length >= max" :aria-label="t('holo.addPosition')" @click="$emit('add')" />
    <UiButton icon-only variant="ghost" :icon="mdiNumeric2BoxMultipleOutline" :disabled="many || positions.length >= max" :aria-label="t('holo.duplicatePosition')" @click="$emit('duplicate')" />
    <UiButton icon-only variant="ghost" :icon="mdiTrashCanOutline" :disabled="many || positions.length < 2" :aria-label="t('holo.removePosition')" @click="$emit('remove')" />
  </div>
  <div v-if="many" class="small muted">{{ t('holo.pickedMany', { n: picked.length }) }}</div>
  <UiSwitch :model-value="!!shown.spin" :disabled="many" @update:model-value="$emit('spin', $event)">{{ t('holo.positionSpin') }}</UiSwitch>
  <UiSlider v-if="positions.length > 1 && !shown.spin" :model-value="shown.phiDeg" :label="t('holo.phi')" :min="0" :max="359" :step="1" :format="(v) => `${Math.round(v)}°`" :disabled="many" @pointerdown="$emit('edit')" @update:model-value="$emit('turn', $event)" />
</template>

<script setup lang="ts">
// The view groups as numbered tabs, and how the disc is turned for the one shown. They claim the
// disc in their order: where two want the same cells, the later one keeps them (`turntable::solve`).
import { mdiNumeric2BoxMultipleOutline, mdiPlus, mdiTrashCanOutline } from '@mdi/js'
import { computed, ref } from 'vue'
import { useListDrag } from '../holo/listDrag'
import type { HoloPosition } from '../holo/scene'
import { t } from '../i18n'
import UiButton from './UiButton.vue'
import UiSlider from './UiSlider.vue'
import UiSwitch from './UiSwitch.vue'

const props = defineProps<{
  positions: HoloPosition[]
  shown: HoloPosition
  /** Those picked together, the shown one among them. */
  picked: string[]
  max: number
  /** `useSceneHistory`'s: a drag is one step. */
  history: { begin: () => void; finish: (changed: boolean) => void }
}>()
const emit = defineEmits<{
  pick: [id: string, e: MouseEvent]
  add: []
  duplicate: []
  remove: []
  spin: [on: boolean]
  turn: [deg: number]
  edit: []
  /** The held groups go to the place `to`, `id` among them (`placedGroup`). */
  place: [ids: string[], id: string, to: number]
}>()

const many = computed(() => props.picked.length > 1)
const list = ref<HTMLElement | null>(null)
const ids = () => props.positions.map((q) => q.id)
const drag = useListDrag({
  list,
  attr: 'data-pos',
  wraps: true,
  ids,
  group: (id) => (props.picked.includes(id) ? ids().filter((x) => props.picked.includes(x)) : [id]),
  place: (group, id, to) => emit('place', group, id, to),
  begin: () => props.history.begin(),
  finish: (changed) => props.history.finish(changed),
})
</script>

<style scoped>
.positions { position: relative; display: flex; flex-wrap: wrap; gap: 2px; }
/* Square, like the add button beside them. */
.pos { width: var(--oc-size-md); padding: 0; touch-action: none; }
/* With several picked, the one shown is ringed. */
.pos.lead { box-shadow: inset 0 0 0 1px var(--oc-accent); }
.pos.dragging { position: relative; z-index: 1; cursor: grabbing; box-shadow: inset 0 0 0 1px var(--oc-accent), var(--oc-shadow-md); }
</style>
