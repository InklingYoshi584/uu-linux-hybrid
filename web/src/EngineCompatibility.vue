<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { NButton } from 'naive-ui'
import { api, message } from './api'
import { componentMutationReason, components, mutateComponents } from './state'

defineProps<{ disabled?: boolean }>()
const activeId = computed(() => components.value?.active_id)
const engines = computed(() => activeId.value ? components.value?.engines : null)
const labels = { compatible: '兼容', unsupported: '暂不兼容', failed: '检测失败' }
const names = { route: '路由引擎', process: '进程引擎' }
const notice = ref('')
watch(activeId, () => { notice.value = '' })

async function recheck() {
  const id = activeId.value
  if (!id || componentMutationReason.value) return
  notice.value = ''
  try {
    await mutateComponents(() => api(`components/local/${encodeURIComponent(id)}/recheck`, {}, { timeoutMs: 300_000 }))
    if (id === activeId.value) notice.value = '已完成引擎兼容性检测。'
  } catch (error) {
    if (id === activeId.value) notice.value = message(error)
  }
}
</script>

<template>
  <section v-if="activeId" class="panel engine-compatibility" aria-label="已启用组件的引擎兼容性">
    <div class="list-heading">
      <h2>引擎兼容性</h2>
      <NButton size="small" :disabled="disabled || Boolean(componentMutationReason)" @click="recheck">重新检测</NButton>
    </div>
    <template v-if="engines">
      <div v-for="(result, engine) in engines" :key="engine">
        <strong>{{ names[engine] }}</strong> <span class="pill">{{ labels[result.status] }}</span>
        <p v-if="result.detail" class="muted">{{ result.detail }}</p>
      </div>
    </template>
    <p v-else class="muted">{{ componentMutationReason || '暂无引擎兼容性结果。' }}</p>
    <p v-if="notice" class="action-status" role="status">{{ notice }}</p>
  </section>
</template>

<style scoped>
.engine-compatibility { margin: 12px 0; padding: 16px; overflow-wrap: anywhere; }
.engine-compatibility .list-heading { margin-bottom: 8px; }
.engine-compatibility p { margin: 4px 0 8px; }
</style>
