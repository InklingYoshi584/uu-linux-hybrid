<script setup lang="ts">
import { computed, onUnmounted, ref } from 'vue'
import { NButton, NInput } from 'naive-ui'
import { ChevronDown } from 'lucide-vue-next'
import { api, ApiError, message } from './api'
import { refreshActivity } from './state'

type Member = { pid: number; name: string }
type ApplicationGroup = { id: number; unit: string; members: Member[] }
type Inspection = { revision: number; groups: ApplicationGroup[] }

const props = defineProps<{ id: number; manual: boolean }>()
const query = ref('')
const result = ref<Inspection>()
const selected = ref<number[]>([])
const busy = ref<'inspect' | 'bind' | 'auto'>()
const error = ref('')
const maxSelected = 16
const queryBytes = computed(() => new TextEncoder().encode(query.value.trim()).length)
const lifetime = new AbortController()
onUnmounted(() => lifetime.abort())

function clearSelection() {
  result.value = undefined
  selected.value = []
  error.value = ''
}

async function inspect() {
  if (busy.value || !queryBytes.value || queryBytes.value > 64) return
  clearSelection()
  busy.value = 'inspect'
  try {
    result.value = await api<Inspection>('acceleration/groups',
      { id: props.id, action: 'inspect', query: query.value.trim() }, { signal: lifetime.signal })
  } catch (e) {
    if (!lifetime.signal.aborted) error.value = e instanceof ApiError ? message(e) : '无法搜索分组，请重试。'
  } finally {
    busy.value = undefined
  }
}

async function update(action: 'bind' | 'auto') {
  if (busy.value || (action === 'bind' && (!result.value || !selected.value.length))) return
  const binding = result.value && { revision: result.value.revision, group_ids: selected.value }
  clearSelection()
  busy.value = action
  try {
    await api('acceleration/groups', { id: props.id, action, ...(action === 'bind' ? binding : {}) })
  } catch (e) {
    error.value = e instanceof ApiError ? message(e) : '无法确认操作结果，请查看当前分流状态。'
  } finally {
    await refreshActivity()
    busy.value = undefined
  }
}
</script>

<template>
  <details class="group-routing">
    <summary>{{ manual ? '管理手动绑定' : '手动绑定应用' }} <ChevronDown :size="15" /></summary>
    <NButton v-if="manual" size="small" :loading="busy === 'auto'" :disabled="!!busy" @click="update('auto')">恢复自动匹配</NButton>
    <template v-else>
      <form @submit.prevent="inspect">
        <label for="process-query">进程名或 PID</label>
        <NInput v-model:value="query" placeholder="" :input-props="{ id: 'process-query' }"
          :disabled="!!busy" @update:value="clearSelection" />
        <small v-if="queryBytes > 64" class="muted">搜索内容不能超过 64 字节。</small>
        <NButton size="small" attr-type="submit" :loading="busy === 'inspect'" :disabled="!!busy || !queryBytes || queryBytes > 64">搜索分组</NButton>
      </form>
      <p v-if="result && !result.groups.length" class="muted" role="status">没有找到可绑定的应用分组。</p>
      <template v-if="result?.groups.length">
        <p class="muted">整个分组都会分流，包括之后加入的进程。最多选择 {{ maxSelected }} 个分组。</p>
        <fieldset>
          <legend>选择应用分组</legend>
          <div v-for="group in result.groups" :key="group.id" class="group-option">
            <label>
              <input v-model="selected" type="checkbox" :value="group.id"
                :disabled="!!busy || (selected.length >= maxSelected && !selected.includes(group.id))" />
              <span>{{ group.members[0].name }} · PID {{ group.members[0].pid }}
                <small>{{ group.unit }}</small>
              </span>
            </label>
            <details>
              <summary>{{ group.members.length }} 个进程 <ChevronDown :size="14" /></summary>
              <ul>
                <li v-for="member in group.members" :key="member.pid">
                  <span>{{ member.name }}</span> <span>{{ member.pid }}</span>
                </li>
              </ul>
            </details>
          </div>
        </fieldset>
        <NButton size="small" :disabled="!!busy || !selected.length" @click="update('bind')">确认绑定</NButton>
      </template>
      <p v-if="busy === 'bind'" class="muted" role="status">正在绑定应用…</p>
    </template>
    <p v-if="error" class="notice error" role="alert">{{ error }}</p>
  </details>
</template>

<style scoped>
.group-routing { min-width: 0; border-top: 1px solid var(--line); padding-top: 10px; }
summary { justify-content: space-between; }
details:not([open]) > summary svg { transform: none; }
.group-routing[open] > summary { margin-bottom: 10px; }
form { display: grid; gap: 6px; }
fieldset { min-width: 0; max-height: 300px; overflow: auto; padding: 0 10px; margin: 8px 0; border: 1px solid var(--line); border-radius: 8px; }
legend, p { font-size: 13px; }
p { margin: 8px 0 0; overflow-wrap: anywhere; }
.group-option { padding: 8px 0; overflow-wrap: anywhere; }
.group-option + .group-option { border-top: 1px solid var(--line); }
.group-option label { display: flex; gap: 6px; align-items: center; color: var(--ink); cursor: pointer; }
.group-option summary { padding: 5px 0; color: var(--muted); }
small { display: block; margin-top: 3px; font-weight: 400; color: var(--muted); }
ul { margin: 5px 0; padding: 0; }
li { display: flex; gap: 6px; justify-content: space-between; font-size: 12px; font-variant-numeric: tabular-nums; }
</style>
