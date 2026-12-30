<script setup lang="ts">
import { computed } from 'vue'
import { mdiInformationOutline } from '@mdi/js'
import { locale } from '../i18n'
import type { PluginUiPanelSpec } from '../api'
import UiAdvanced from './UiAdvanced.vue'
import UiIcon from './UiIcon.vue'
import UiSelect, { type UiSelectOption } from './UiSelect.vue'
import UiSlider from './UiSlider.vue'
import UiSwitch from './UiSwitch.vue'
import UiButton from './UiButton.vue'

interface ControlOption {
  value: unknown
  label: string
  labelZh?: string
  help?: string
  helpZh?: string
}

interface PresetButtonSpec {
  id: string
  label: string
  labelZh?: string
  patch: Record<string, unknown>
}

interface VisibleWhenRule {
  field?: string
  equals?: unknown
  notEquals?: unknown
  in?: unknown[]
  all?: VisibleWhenRule[]
  any?: VisibleWhenRule[]
  not?: VisibleWhenRule
}

interface UiControlSpec {
  type: 'heading' | 'toggle' | 'segmented' | 'select' | 'slider' | 'vec2' | 'presetButtons'
  field: string
  label: string
  labelZh?: string
  help?: string
  helpZh?: string
  default?: unknown
  min?: number
  max?: number
  step?: number
  unit?: string
  options?: ControlOption[]
  buttons?: PresetButtonSpec[]
  visibleWhen?: VisibleWhenRule
}

const props = defineProps<{
  panels: PluginUiPanelSpec[]
  slot: string
  target: Record<string, unknown>
  disabled?: boolean
}>()

const emit = defineEmits<{
  step: []
  edit: []
  patch: [patch: Record<string, unknown>]
}>()

const isZh = computed(() => locale.value.toLowerCase().startsWith('zh'))

const matchedPanels = computed(() =>
  props.panels.filter((p) => {
    const matchesSlot = p.slot === props.slot || (Array.isArray(p.slots) && p.slots.includes(props.slot))
    return matchesSlot && Array.isArray(p.controls) && p.controls.length > 0
  }),
)

function isPanelCollapsible(panel: PluginUiPanelSpec): boolean {
  return Boolean(
    panel.collapsible || (Array.isArray(panel.collapsibleInSlots) && panel.collapsibleInSlots.includes(props.slot)),
  )
}

function panelTitle(panel: PluginUiPanelSpec): string {
  return pickText(panel.title || panel.pluginName, panel.titleZh || panel.pluginNameZh || undefined)
}

function pickText(en?: string, zh?: string): string {
  if (isZh.value && zh) return zh
  return en || zh || ''
}

function defaultOfField(allControls: UiControlSpec[], field: string): unknown {
  return allControls.find((x) => x.field === field)?.default
}

function evalRule(rule: VisibleWhenRule, allControls: UiControlSpec[]): boolean {
  if (Array.isArray(rule.all) && rule.all.length > 0 && !rule.all.every((sub) => evalRule(sub, allControls))) {
    return false
  }
  if (Array.isArray(rule.any) && rule.any.length > 0 && !rule.any.some((sub) => evalRule(sub, allControls))) {
    return false
  }
  if (rule.not && evalRule(rule.not, allControls)) {
    return false
  }
  if (!rule.field) return true
  const raw = props.target[rule.field]
  const cur = raw !== undefined ? raw : defaultOfField(allControls, rule.field)
  if (rule.equals !== undefined && cur !== rule.equals) return false
  if (rule.notEquals !== undefined && cur === rule.notEquals) return false
  if (Array.isArray(rule.in) && !rule.in.includes(cur)) return false
  return true
}

function isControlVisible(c: UiControlSpec, allControls: UiControlSpec[]): boolean {
  return c.visibleWhen ? evalRule(c.visibleWhen, allControls) : true
}

function readValue(c: UiControlSpec): unknown {
  const cur = props.target[c.field]
  return cur !== undefined ? cur : c.default
}

function updateField(field: string, val: unknown) {
  emit('step')
  emit('patch', { [field]: val })
}

function updateContinuousField(field: string, val: unknown) {
  emit('patch', { [field]: val })
}

function applyPresetPatch(patch: Record<string, unknown>) {
  emit('step')
  emit('patch', { ...patch })
}

function selectOptionsOf(c: UiControlSpec): UiSelectOption[] {
  return (c.options ?? []).map((o) => ({
    value: encodeOption(o.value),
    label: pickText(o.label, o.labelZh),
  }))
}

function encodeOption(v: unknown): string {
  if (typeof v === 'boolean') return v ? '__bool_true__' : '__bool_false__'
  return String(v ?? '')
}

function decodeOption(c: UiControlSpec, encoded: string): unknown {
  const matched = (c.options ?? []).find((o) => encodeOption(o.value) === encoded)
  return matched ? matched.value : encoded
}

function optionHelpOf(c: UiControlSpec): string {
  const cur = encodeOption(readValue(c))
  const matched = (c.options ?? []).find((o) => encodeOption(o.value) === cur)
  return matched ? pickText(matched.help, matched.helpZh) : ''
}

function vec2Value(c: UiControlSpec): [number, number] {
  const raw = readValue(c)
  if (Array.isArray(raw) && raw.length >= 2) {
    return [Number(raw[0]) || 0, Number(raw[1]) || 0]
  }
  return [0, 0]
}

function updateVec2Axis(c: UiControlSpec, axis: 0 | 1, val: number) {
  const cur = vec2Value(c)
  const next: [number, number] = axis === 0 ? [val, cur[1]] : [cur[0], val]
  updateContinuousField(c.field, next)
}

function formatSlider(c: UiControlSpec, v: number): string {
  const step = c.step ?? 1
  const decimals = step < 0.1 ? 2 : step < 1 ? 1 : 0
  return `${v.toFixed(decimals)}${c.unit ?? ''}`
}

function shouldWrapSegmented(c: UiControlSpec): boolean {
  const labels = (c.options ?? []).map((o) => pickText(o.label, o.labelZh))
  const total = labels.reduce((sum, s) => sum + s.length, 0)
  return total > 10 || labels.some((s) => s.length >= 6)
}

function isPresetActive(btn: PresetButtonSpec, allControls: UiControlSpec[]): boolean {
  return Object.entries(btn.patch).every(([k, v]) => {
    const raw = props.target[k]
    const cur = raw !== undefined ? raw : defaultOfField(allControls, k)
    if (Array.isArray(v) && Array.isArray(cur)) {
      return v.length === cur.length && v.every((n, i) => Math.abs(Number(n) - Number(cur[i])) < 0.5)
    }
    return cur === v
  })
}
</script>

<template>
  <template v-for="panel in matchedPanels" :key="`${panel.pluginId}:${slot}:${panel.slot}`">
    <UiAdvanced v-if="isPanelCollapsible(panel)" :label="panelTitle(panel)">
      <div class="plugin-ui-panel">
        <template v-for="ctrl in (panel.controls as unknown as UiControlSpec[])" :key="ctrl.field">
          <template v-if="isControlVisible(ctrl, panel.controls as unknown as UiControlSpec[])">
            <div v-if="ctrl.type === 'heading'" class="row plugin-ui-heading">
              <span class="grow small plugin-ui-heading-label">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
              <span
                v-if="pickText(ctrl.help, ctrl.helpZh)"
                class="muted info-tip"
                tabindex="0"
                :aria-label="pickText(ctrl.help, ctrl.helpZh)"
                :data-tooltip="pickText(ctrl.help, ctrl.helpZh)"
              >
                <UiIcon :path="mdiInformationOutline" :size="15" />
              </span>
            </div>

            <div v-else-if="ctrl.type === 'toggle'" class="row plugin-ui-row">
              <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
              <span
                v-if="pickText(ctrl.help, ctrl.helpZh)"
                class="muted info-tip"
                tabindex="0"
                :aria-label="pickText(ctrl.help, ctrl.helpZh)"
                :data-tooltip="pickText(ctrl.help, ctrl.helpZh)"
              >
                <UiIcon :path="mdiInformationOutline" :size="15" />
              </span>
              <UiSwitch
                :model-value="Boolean(readValue(ctrl))"
                :disabled="disabled"
                :aria-label="pickText(ctrl.label, ctrl.labelZh)"
                @update:model-value="updateField(ctrl.field, $event)"
              />
            </div>

            <div v-else-if="ctrl.type === 'segmented'" class="field plugin-ui-field">
              <div class="row">
                <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
                <span
                  v-if="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                  class="muted info-tip"
                  tabindex="0"
                  :aria-label="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                  :data-tooltip="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                >
                  <UiIcon :path="mdiInformationOutline" :size="15" />
                </span>
              </div>
              <div
                class="plugin-seg"
                :class="{ wrap: shouldWrapSegmented(ctrl) }"
                role="radiogroup"
                :aria-disabled="disabled || undefined"
              >
                <button
                  v-for="o in selectOptionsOf(ctrl)"
                  :key="o.value"
                  type="button"
                  role="radio"
                  :aria-checked="o.value === encodeOption(readValue(ctrl))"
                  :class="{ on: o.value === encodeOption(readValue(ctrl)) }"
                  :disabled="disabled"
                  :data-tooltip="shouldWrapSegmented(ctrl) ? undefined : o.label"
                  :data-tooltip-overflow="shouldWrapSegmented(ctrl) ? undefined : true"
                  @click="updateField(ctrl.field, decodeOption(ctrl, o.value))"
                >{{ o.label }}</button>
              </div>
            </div>

            <div v-else-if="ctrl.type === 'select'" class="field plugin-ui-field">
              <div class="row">
                <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
                <span
                  v-if="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                  class="muted info-tip"
                  tabindex="0"
                  :aria-label="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                  :data-tooltip="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                >
                  <UiIcon :path="mdiInformationOutline" :size="15" />
                </span>
              </div>
              <UiSelect
                :model-value="encodeOption(readValue(ctrl))"
                :label="pickText(ctrl.label, ctrl.labelZh)"
                :options="selectOptionsOf(ctrl)"
                :disabled="disabled"
                @update:model-value="updateField(ctrl.field, decodeOption(ctrl, $event))"
              />
            </div>

            <UiSlider
              v-else-if="ctrl.type === 'slider'"
              :model-value="Number(readValue(ctrl) ?? ctrl.min ?? 0)"
              :label="pickText(ctrl.label, ctrl.labelZh)"
              :min="ctrl.min ?? 0"
              :max="ctrl.max ?? 10"
              :step="ctrl.step ?? 0.1"
              :disabled="disabled"
              :format="(v: number) => formatSlider(ctrl, v)"
              @pointerdown="emit('edit')"
              @update:model-value="updateContinuousField(ctrl.field, $event)"
            />

            <div v-else-if="ctrl.type === 'vec2'" class="field plugin-ui-field">
              <div class="row">
                <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
              </div>
              <UiSlider
                :model-value="vec2Value(ctrl)[0]"
                label="X"
                :min="ctrl.min ?? -150"
                :max="ctrl.max ?? 150"
                :step="ctrl.step ?? 1"
                :format="(v: number) => formatSlider(ctrl, v)"
                @pointerdown="emit('edit')"
                @update:model-value="updateVec2Axis(ctrl, 0, $event)"
              />
              <UiSlider
                :model-value="vec2Value(ctrl)[1]"
                label="Y"
                :min="ctrl.min ?? -150"
                :max="ctrl.max ?? 150"
                :step="ctrl.step ?? 1"
                :format="(v: number) => formatSlider(ctrl, v)"
                @pointerdown="emit('edit')"
                @update:model-value="updateVec2Axis(ctrl, 1, $event)"
              />
            </div>

            <div v-else-if="ctrl.type === 'presetButtons'" class="field plugin-ui-field">
              <div class="row">
                <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
              </div>
              <div class="plugin-preset-row">
                <UiButton
                  v-for="btn in (ctrl.buttons ?? [])"
                  :key="btn.id"
                  :variant="isPresetActive(btn, panel.controls as unknown as UiControlSpec[]) ? 'solid' : 'soft'"
                  :disabled="disabled"
                  @click="applyPresetPatch(btn.patch)"
                >
                  {{ pickText(btn.label, btn.labelZh) }}
                </UiButton>
              </div>
            </div>
          </template>
        </template>
      </div>
    </UiAdvanced>

    <div v-else class="plugin-ui-panel">
      <template v-for="ctrl in (panel.controls as unknown as UiControlSpec[])" :key="ctrl.field">
        <template v-if="isControlVisible(ctrl, panel.controls as unknown as UiControlSpec[])">
          <div v-if="ctrl.type === 'heading'" class="row plugin-ui-heading">
            <span class="grow small plugin-ui-heading-label">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
            <span
              v-if="pickText(ctrl.help, ctrl.helpZh)"
              class="muted info-tip"
              tabindex="0"
              :aria-label="pickText(ctrl.help, ctrl.helpZh)"
              :data-tooltip="pickText(ctrl.help, ctrl.helpZh)"
            >
              <UiIcon :path="mdiInformationOutline" :size="15" />
            </span>
          </div>

          <div v-else-if="ctrl.type === 'toggle'" class="row plugin-ui-row">
            <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
            <span
              v-if="pickText(ctrl.help, ctrl.helpZh)"
              class="muted info-tip"
              tabindex="0"
              :aria-label="pickText(ctrl.help, ctrl.helpZh)"
              :data-tooltip="pickText(ctrl.help, ctrl.helpZh)"
            >
              <UiIcon :path="mdiInformationOutline" :size="15" />
            </span>
            <UiSwitch
              :model-value="Boolean(readValue(ctrl))"
              :disabled="disabled"
              :aria-label="pickText(ctrl.label, ctrl.labelZh)"
              @update:model-value="updateField(ctrl.field, $event)"
            />
          </div>

          <div v-else-if="ctrl.type === 'segmented'" class="field plugin-ui-field">
            <div class="row">
              <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
              <span
                v-if="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                class="muted info-tip"
                tabindex="0"
                :aria-label="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                :data-tooltip="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
              >
                <UiIcon :path="mdiInformationOutline" :size="15" />
              </span>
            </div>
            <div
              class="plugin-seg"
              :class="{ wrap: shouldWrapSegmented(ctrl) }"
              role="radiogroup"
              :aria-disabled="disabled || undefined"
            >
              <button
                v-for="o in selectOptionsOf(ctrl)"
                :key="o.value"
                type="button"
                role="radio"
                :aria-checked="o.value === encodeOption(readValue(ctrl))"
                :class="{ on: o.value === encodeOption(readValue(ctrl)) }"
                :disabled="disabled"
                :data-tooltip="shouldWrapSegmented(ctrl) ? undefined : o.label"
                :data-tooltip-overflow="shouldWrapSegmented(ctrl) ? undefined : true"
                @click="updateField(ctrl.field, decodeOption(ctrl, o.value))"
              >{{ o.label }}</button>
            </div>
          </div>

          <div v-else-if="ctrl.type === 'select'" class="field plugin-ui-field">
            <div class="row">
              <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
              <span
                v-if="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                class="muted info-tip"
                tabindex="0"
                :aria-label="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
                :data-tooltip="optionHelpOf(ctrl) || pickText(ctrl.help, ctrl.helpZh)"
              >
                <UiIcon :path="mdiInformationOutline" :size="15" />
              </span>
            </div>
            <UiSelect
              :model-value="encodeOption(readValue(ctrl))"
              :label="pickText(ctrl.label, ctrl.labelZh)"
              :options="selectOptionsOf(ctrl)"
              :disabled="disabled"
              @update:model-value="updateField(ctrl.field, decodeOption(ctrl, $event))"
            />
          </div>

          <UiSlider
            v-else-if="ctrl.type === 'slider'"
            :model-value="Number(readValue(ctrl) ?? ctrl.min ?? 0)"
            :label="pickText(ctrl.label, ctrl.labelZh)"
            :min="ctrl.min ?? 0"
            :max="ctrl.max ?? 10"
            :step="ctrl.step ?? 0.1"
            :disabled="disabled"
            :format="(v: number) => formatSlider(ctrl, v)"
            @pointerdown="emit('edit')"
            @update:model-value="updateContinuousField(ctrl.field, $event)"
          />

          <div v-else-if="ctrl.type === 'vec2'" class="field plugin-ui-field">
            <div class="row">
              <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
            </div>
            <UiSlider
              :model-value="vec2Value(ctrl)[0]"
              label="X"
              :min="ctrl.min ?? -150"
              :max="ctrl.max ?? 150"
              :step="ctrl.step ?? 1"
              :format="(v: number) => formatSlider(ctrl, v)"
              @pointerdown="emit('edit')"
              @update:model-value="updateVec2Axis(ctrl, 0, $event)"
            />
            <UiSlider
              :model-value="vec2Value(ctrl)[1]"
              label="Y"
              :min="ctrl.min ?? -150"
              :max="ctrl.max ?? 150"
              :step="ctrl.step ?? 1"
              :format="(v: number) => formatSlider(ctrl, v)"
              @pointerdown="emit('edit')"
              @update:model-value="updateVec2Axis(ctrl, 1, $event)"
            />
          </div>

          <div v-else-if="ctrl.type === 'presetButtons'" class="field plugin-ui-field">
            <div class="row">
              <span class="grow small muted">{{ pickText(ctrl.label, ctrl.labelZh) }}</span>
            </div>
            <div class="plugin-preset-row">
              <UiButton
                v-for="btn in (ctrl.buttons ?? [])"
                :key="btn.id"
                :variant="isPresetActive(btn, panel.controls as unknown as UiControlSpec[]) ? 'solid' : 'soft'"
                :disabled="disabled"
                @click="applyPresetPatch(btn.patch)"
              >
                {{ pickText(btn.label, btn.labelZh) }}
              </UiButton>
            </div>
          </div>
        </template>
      </template>
    </div>
  </template>
</template>

<style scoped>
.plugin-ui-panel {
  display: flex;
  flex-direction: column;
  gap: var(--oc-space-sm);
  min-width: 0;
  width: 100%;
  max-width: 100%;
  box-sizing: border-box;
}
.plugin-ui-row,
.plugin-ui-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
  width: 100%;
  max-width: 100%;
}
.plugin-ui-field > .row {
  min-width: 0;
  align-items: center;
}
.plugin-ui-row {
  flex-direction: row;
  align-items: center;
  gap: 8px;
}
.plugin-ui-row > .grow,
.plugin-ui-field > .row > .grow,
.plugin-ui-heading > .grow {
  min-width: 0;
  overflow-wrap: anywhere;
  line-height: 1.35;
}
.plugin-seg {
  display: flex;
  min-width: 0;
  width: 100%;
  max-width: 100%;
  box-sizing: border-box;
  padding: 2px;
  gap: 2px;
  background: var(--oc-seg-track);
  border-radius: var(--oc-radius-control);
}
.plugin-seg button {
  flex: 1 1 0;
  min-width: 0;
  height: 24px;
  padding: 0 6px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  border: 0;
  border-radius: 4px;
  background: transparent;
  color: var(--oc-fg-muted);
  font-size: var(--oc-text-sm);
}
.plugin-seg.wrap button {
  height: auto;
  min-height: 26px;
  padding: 4px 6px;
  white-space: normal;
  line-height: 1.25;
  overflow: visible;
  text-overflow: clip;
  word-break: break-word;
}
.plugin-seg button:hover:not(:disabled) {
  background-image: linear-gradient(var(--oc-bg-hover), var(--oc-bg-hover));
}
.plugin-seg button.on {
  background: var(--oc-seg-on);
  box-shadow: var(--oc-seg-on-shadow);
  color: var(--oc-fg-default);
}
.plugin-seg button:disabled {
  opacity: var(--oc-opacity-disabled);
  cursor: default;
}
.plugin-ui-panel :deep(.sl) {
  min-width: 0;
  width: 100%;
  max-width: 100%;
}
.plugin-ui-panel :deep(.sl .head) {
  align-items: baseline;
  gap: var(--oc-space-xs);
  min-width: 0;
}
.plugin-ui-panel :deep(.sl .head > :first-child) {
  min-width: 0;
  overflow-wrap: anywhere;
}
.plugin-ui-panel :deep(.sl .head > .mono) {
  flex: none;
  white-space: nowrap;
}
.plugin-ui-panel :deep(.sel),
.plugin-ui-panel :deep(.sel-btn) {
  min-width: 0;
  width: 100%;
  max-width: 100%;
}
.info-tip {
  flex: none;
  display: inline-flex;
  align-items: center;
  cursor: help;
}
.plugin-ui-row :deep(.sw) {
  flex: none;
}
.plugin-ui-heading {
  display: flex;
  flex-direction: row;
  align-items: center;
  gap: 6px;
  min-width: 0;
  padding-top: 8px;
  margin-top: 4px;
  border-top: 1px solid var(--oc-border-muted);
}
.plugin-ui-heading-label {
  font-weight: 600;
  color: var(--oc-fg-default);
}
.plugin-preset-row {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  min-width: 0;
}
.plugin-preset-row :deep(.btn) {
  max-width: 100%;
  height: auto;
  min-height: var(--oc-size-md);
  padding: 4px 10px;
  white-space: normal;
  line-height: 1.3;
  text-align: center;
}
</style>
