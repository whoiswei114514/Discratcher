<template>
  <div class="seg" :class="{ wrap }" role="radiogroup" :aria-disabled="disabled || undefined">
    <button
      v-for="o in options"
      :key="o.value"
      type="button"
      role="radio"
      :aria-checked="o.value === modelValue"
      :class="{ on: o.value === modelValue }"
      :disabled="disabled"
      :data-tooltip="wrap ? undefined : o.label"
      :data-tooltip-overflow="wrap ? undefined : true"
      @click="$emit('update:modelValue', o.value)"
    >{{ o.label }}</button>
  </div>
</template>

<script setup lang="ts">
defineProps<{ modelValue: string; options: { value: string; label: string }[]; disabled?: boolean; wrap?: boolean }>()
defineEmits<{ 'update:modelValue': [string] }>()
</script>

<style scoped>
.seg { display: flex; min-width: 0; max-width: 100%; padding: 2px; gap: 2px; background: var(--oc-seg-track); border-radius: var(--oc-radius-control); }
button { flex: 1 1 0; min-width: 0; height: 24px; padding: 0 6px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; border: 0; border-radius: 4px; background: transparent; color: var(--oc-fg-muted); font-size: var(--oc-text-sm); }
.seg.wrap button { height: auto; min-height: 26px; padding: 4px 6px; white-space: normal; line-height: 1.25; overflow: visible; text-overflow: clip; word-break: break-word; }
button:hover:not(:disabled) { background-image: linear-gradient(var(--oc-bg-hover), var(--oc-bg-hover)); }
.on { background: var(--oc-seg-on); box-shadow: var(--oc-seg-on-shadow); color: var(--oc-fg-default); }
button:disabled { opacity: var(--oc-opacity-disabled); cursor: default; }
</style>
