// What is selected in the designer: one thing, read by the lists, the settings and the disc alike.
//
// `raw` is what was last asked for. `selected` is that as the scene now has it, worked out each time
// it is read, so whatever undo, a deletion, an opened design or an assistant takes away, nothing
// has to be told: a picture that is gone leaves its group, a group that is gone the one before it.
import { computed, shallowRef, type Ref } from 'vue'
import { LAMP_ID } from './constants'
import { isModel, positionOf, type HoloPosition, type HoloScene } from './scene'

/** Something that can be selected. */
export interface Target { kind: 'group' | 'crop' | 'item'; id: string }

interface Raw {
  kind: Target['kind']
  /** Everything picked of that kind, the lead first: its settings are the ones shown. */
  ids: string[]
  /** Groups picked together, the shown one first; what it holds may be picked while they stay. */
  groups: string[]
  /** Where the shown group stood, for when it goes. */
  at: number
  /** The frame of the lead animation picked to be placed on its own. */
  frameId: string | null
  /** The lamp's handles are up on the disc. */
  lamp: boolean
}

export interface Selected {
  kind: Target['kind']
  /** Picked models and pictures, lead first, all in the shown group; empty unless `kind` is item. */
  items: string[]
  cropId: string | null
  /** Picked groups, the shown one first. */
  groups: string[]
  /** The group the disc shows. */
  groupId: string
  frameId: string | null
  lamp: boolean
}

const cropHolder = (scene: HoloScene, id: string) => scene.positions.find((q) => q.crops.some((c) => c.id === id))

/** `raw` as `scene` has it. */
export function resolve(scene: HoloScene, raw: Raw): Selected {
  const has = (id: string) => scene.positions.some((q) => q.id === id)
  const known = raw.groups.filter(has)
  const fallback = known[0] ?? scene.positions[Math.min(raw.at, scene.positions.length - 1)].id
  const none = { items: [], cropId: null, frameId: null, lamp: raw.lamp }
  /** Group `id` is shown: those picked with it stay picked, unless it is not one of them. */
  const showing = (id: string) => ({ groups: known.includes(id) ? [id, ...known.filter((x) => x !== id)] : [id], groupId: id })
  if (raw.kind === 'item') {
    const lead = raw.ids.map((id) => positionOf(scene, id)).find((q) => q)
    if (lead) {
      const items = raw.ids.filter((id) => positionOf(scene, id) === lead)
      return { ...none, kind: 'item', items, ...showing(lead.id), frameId: items[0] === raw.ids[0] ? raw.frameId : null }
    }
  }
  if (raw.kind === 'crop') {
    const q = cropHolder(scene, raw.ids[0])
    if (q) return { ...none, kind: 'crop', cropId: raw.ids[0], ...showing(q.id) }
  }
  return { ...none, kind: 'group', groups: known.length ? known : [fallback], groupId: fallback }
}

/** `ids` with `id` taken in as the lead, or let go; the lead's place falls to the last picked. */
function toggled(ids: string[], id: string): string[] {
  if (!ids.includes(id)) return [id, ...ids]
  const rest = ids.filter((x) => x !== id)
  return ids[0] === id && rest.length ? [rest[rest.length - 1], ...rest.slice(0, -1)] : rest
}
/** The run from the lead to `id` in `order`, the lead staying first. */
function runTo(order: string[], lead: string, id: string): string[] {
  const [a, b] = [order.indexOf(lead), order.indexOf(id)].sort((x, y) => x - y)
  return a < 0 ? [id] : [lead, ...order.slice(a, b + 1).filter((x) => x !== lead)]
}

export function useSelection(scene: Ref<HoloScene>) {
  const start: Raw = { kind: 'group', ids: [], groups: [scene.value.positions[0].id], at: 0, frameId: null, lamp: false }
  const raw = shallowRef<Raw>(start)
  const selected = computed(() => resolve(scene.value, raw.value))

  function set(next: Partial<Raw> & Pick<Raw, 'kind'>, groups: string[] = selected.value.groups) {
    const to: Raw = { ids: [], frameId: null, lamp: false, ...next, groups, at: 0 }
    const now = resolve(scene.value, to)
    raw.value = { ...to, groups: now.groups, at: scene.value.positions.findIndex((q) => q.id === now.groupId) }
  }

  const selectGroups = (ids: string[]) => set({ kind: 'group' }, ids)
  const selectGroup = (id: string = selected.value.groupId) => selectGroups([id])
  const selectItems = (ids: string[]) => (ids.length ? set({ kind: 'item', ids }) : selectGroup())
  const selectCrop = (id: string) => set({ kind: 'crop', ids: [id] })
  /** One frame of an animation, or all of it. */
  const selectFrame = (id: string, frameId: string | null) => set({ kind: 'item', ids: [id], frameId })
  const selectLamp = () => set({ kind: 'group', lamp: true })

  function select(to: Target) {
    if (to.kind === 'group') selectGroup(to.id)
    else if (to.kind === 'crop') selectCrop(to.id)
    else selectItems([to.id])
  }
  /** A click on something: alone, with Shift a run from the lead, with Ctrl/Cmd one more or less. Groups go with groups, and models and pictures with the others in the shown group. */
  function click(to: Target, e?: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean }) {
    const now = selected.value
    const run = !!e?.shiftKey
    const more = run || !!e?.metaKey || !!e?.ctrlKey
    if (to.kind === 'group' && more) {
      const ids = run ? runTo(scene.value.positions.map((q) => q.id), now.groupId, to.id) : toggled(now.groups, to.id)
      if (ids.length) selectGroups(ids)
    } else if (to.kind === 'item' && now.kind === 'item' && more && positionOf(scene.value, to.id)?.id === now.groupId) {
      const ids = run ? runTo(position.value.items.map((i) => i.id), now.items[0], to.id) : toggled(now.items, to.id)
      if (ids.length) selectItems(ids)
    } else select(to)
  }
  /** From one of its crops back to the group, with any picked beside it. */
  const leaveCrop = () => selectGroups(selected.value.groups)
  /** Turn to a group; what is selected in it stays so. */
  const showGroup = (id: string) => {
    if (id !== selected.value.groupId) selectGroup(id)
  }

  /** What is left to select once `gone` is deleted: the next of its kind in the group, else the one before, else the group. Asked before the deletion. */
  function heir(kind: 'crop' | 'item', gone: string[]): Target {
    const lead = kind === 'crop' ? cropHolder(scene.value, gone[0]) : positionOf(scene.value, gone[0])
    if (!lead) return { kind: 'group', id: selected.value.groupId }
    const list: { id: string }[] = kind === 'crop' ? lead.crops : lead.items
    const at = list.findIndex((x) => x.id === gone[0])
    const next = list.slice(at).find((x) => !gone.includes(x.id)) ?? list.slice(0, at).reverse().find((x) => !gone.includes(x.id))
    return next ? { kind, id: next.id } : { kind: 'group', id: lead.id }
  }

  /** What an opened design starts on: the first thing in its first group, or the group while it is empty. */
  function begin() {
    const first = scene.value.positions[0]
    if (first.items[0]) set({ kind: 'item', ids: [first.items[0].id] }, [first.id])
    else selectGroup(first.id)
  }

  const position = computed<HoloPosition>(() => scene.value.positions.find((q) => q.id === selected.value.groupId)!)
  const pickedPositions = computed(() => scene.value.positions.filter((q) => selected.value.groups.includes(q.id)))
  /** Every picked model and picture, lead first. */
  const pickedItems = computed(() => selected.value.items.map((id) => positionOf(scene.value, id)!.items.find((i) => i.id === id)!))
  const lead = computed(() => pickedItems.value[0] ?? null)

  return {
    selected, position, pickedPositions, pickedItems,
    selectedCrop: computed(() => position.value.crops.find((c) => c.id === selected.value.cropId) ?? null),
    selectedModel: computed(() => (lead.value && isModel(lead.value) ? lead.value : null)),
    selectedImage: computed(() => (lead.value && !isModel(lead.value) ? lead.value : null)),
    /** What the disc's handles are on. */
    handleId: computed(() => (selected.value.lamp ? LAMP_ID : lead.value && isModel(lead.value) ? lead.value.id : null)),
    select, click, selectGroups, selectGroup, selectItems, selectCrop, selectFrame, selectLamp, leaveCrop, showGroup, heir, begin,
  }
}
export type Selection = ReturnType<typeof useSelection>
