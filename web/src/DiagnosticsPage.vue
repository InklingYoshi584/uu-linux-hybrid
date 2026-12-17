<script setup lang="ts">
import { computed, onUnmounted, ref, watch } from 'vue'
import { NButton, NInput, NSelect } from 'naive-ui'
import { Activity as Trace, ChevronDown, RefreshCw } from 'lucide-vue-next'
import { api, message } from './api'
import { activity, installed, service } from './state'

type Step = { name: string; outcome: string; detail: string; elapsed_ms?: number; count?: number }
type Check = Step & { key: string; steps: Step[] }
type OperationRecord = { id: number; timestamp: number; category: string; name: string; outcome: string; summary: string; steps: Step[] }
type Snapshot = { checks: Check[]; operations: OperationRecord[] }
const props = defineProps<{ revision: number }>()
const data = ref<Snapshot>({ checks: [], operations: [] })
const error = ref('')
const action = ref('')
const offlineBusy = computed(() => data.value.operations.some(row => row.name === '离线自检' && row.outcome === 'running'))
const busy = computed(() => Boolean(action.value) || offlineBusy.value)
const outcome = ref('')
const category = ref('')
const domain = ref('')
const outcomeOptions = [
  { value: '', label: '全部结果' }, { value: 'failed', label: '失败' },
  { value: 'passed', label: '通过' }, { value: 'running', label: '运行中' }, { value: 'skipped', label: '已跳过' },
]
const labels: Record<string, string> = Object.fromEntries(outcomeOptions.map(({value,label}) => [value,label]))
const actions: Record<string, [string, string]> = {
  tun2proxy: ['probe/tun2proxy', '检测路由引擎'], localproxy: ['probe/localproxy', '检测进程引擎'],
  route_bridge: ['diagnostics/route-bridge', '检测路由桥接'], steam_direct: ['diagnostics/steam-community', '检测直连'],
  steam_accelerated: ['diagnostics/steam-accelerated', '检测当前会话'],
}
const checksList = [
  ['environment', '本机环境与组件'], ['catalog', '本地游戏目录'],
  ['account', '登录会话'], ['credential', '本地加密会话'], ['tun', '隔离 TUN'], ['host_authorization', '宿主机透明接入授权'],
  ['tun2proxy', '路由引擎 · Tun2Proxy'], ['localproxy', '进程引擎 · LocalProxy'], ['acceleration', '加速控制'],
  ['route_bridge', '隔离路由桥接'], ['steam_direct', 'Steam 社区直连'], ['steam_accelerated', 'Steam 社区加速链路'], ['route_check', '当前会话域名检测'],
]
const componentIndependent = ['environment', 'catalog', 'account', 'credential', 'tun', 'host_authorization', 'steam_direct']
const sessionChecks = ['acceleration', 'route_check', 'steam_accelerated']
const checks = computed(() => checksList.filter(([key]) => installed.value ||
  componentIndependent.includes(key) || (activity.value && sessionChecks.includes(key))).map(([key, name]) =>
  data.value.checks.find(check => check.key === key) || { key, name, outcome: 'unchecked', detail: '', steps: [] }
))
const categories = computed(() => [{ value: '', label: '全部操作' }, ...[...new Set(data.value.operations.map(row => row.category))].map(value => ({ value, label: value }))])
const records = computed(() => data.value.operations.filter(row =>
  (!category.value || row.category === category.value) &&
  (!outcome.value || row.outcome === outcome.value || row.steps.some(step => step.outcome === outcome.value))))
const time = new Intl.DateTimeFormat('zh-CN', { dateStyle: 'short', timeStyle: 'medium', hour12: false })
let request: AbortController | undefined
async function read() {
  request?.abort()
  const task = new AbortController()
  request = task
  try { data.value = await api<Snapshot>('diagnostics', undefined, { signal: task.signal }) }
  catch (e) { if (!task.signal.aborted) error.value = message(e) }
  finally { if (request === task) request = undefined }
}
async function run(endpoint: string, body = {}) {
  if (busy.value || service.value?.stopping) return
  action.value = endpoint
  error.value = ''
  const timeoutMs = endpoint === 'probe' ? 120_000 : endpoint.startsWith('probe/') ? 60_000 : undefined
  try { await api(endpoint, body, { timeoutMs }) } catch (e) { error.value = message(e) }
  finally { await read(); action.value = '' }
}
watch(() => props.revision, read, { immediate: true })
watch(offlineBusy, (running, _, onCleanup) => {
  if (!running) return
  const poll = window.setInterval(() => { if (!request) void read() }, 3000)
  onCleanup(() => window.clearInterval(poll))
})
onUnmounted(() => request?.abort())
</script>

<template>
  <div class="page-heading heading-actions"><div><h1>诊断</h1><p>查看组件、宿主接入和最近操作的检测结果。</p></div>
    <NButton type="primary" :loading="action === 'probe' || offlineBusy" :disabled="busy" @click="run('probe')"><template #icon><Trace :size="17" /></template>运行离线自检</NButton>
  </div>
  <p v-if="error" class="notice error" role="alert">{{ error }}</p>
  <section class="diagnostics-grid" aria-label="检测项目">
    <article v-for="check in checks" :key="check.key" class="panel check-card">
      <header><h2>{{ check.name }}</h2><span class="pill" :class="check.outcome">{{ labels[check.outcome] || '未检测' }}</span></header>
      <p v-if="check.detail" class="muted">{{ check.detail }}</p>
      <details v-if="check.steps.length"><summary>检测步骤 <ChevronDown :size="15" /></summary>
        <ul class="steps"><li v-for="(step,index) in check.steps" :key="index"><strong>{{ step.name }}</strong> <span :class="step.outcome">{{ labels[step.outcome] }}</span><small>{{ step.detail }}</small></li></ul>
      </details>
      <NButton v-if="actions[check.key]" size="small" :loading="action === actions[check.key][0]"
        :disabled="!!action || (check.key === 'steam_accelerated' && !activity?.ready)" @click="run(actions[check.key][0])">{{ actions[check.key][1] }}</NButton>
      <form v-if="check.key === 'route_check'" class="code-row" @submit.prevent="run('diagnostics/route-check', { host: domain })">
        <NInput v-model:value="domain" placeholder="steamcommunity.com" :maxlength="253" :input-props="{ 'aria-label': '检测域名' }" />
        <NButton size="small" attr-type="submit" :disabled="!activity?.ready || !domain.trim() || busy">检测域名</NButton>
      </form>
    </article>
  </section>
  <section class="panel events-panel">
    <header class="list-heading"><h2>最近操作</h2><NButton text @click="read"><template #icon><RefreshCw :size="16" /></template>刷新</NButton></header>
    <div class="filter-bar event-filters">
      <NSelect v-model:value="category" :options="categories" aria-label="操作类型" />
      <NSelect v-model:value="outcome" :options="outcomeOptions" aria-label="检测结果" />
    </div>
    <details v-for="record in records" :key="record.id" class="event">
      <summary><span class="pill" :class="record.outcome">{{ labels[record.outcome] }}</span><strong>{{ record.name }}</strong><time>{{ time.format(record.timestamp) }}</time><ChevronDown :size="16" /></summary>
      <p v-if="record.summary" class="muted">{{ record.summary }}</p>
      <ul class="steps"><li v-for="(step,index) in record.steps" :key="index"><strong>{{ step.name }}</strong> <span :class="step.outcome">{{ labels[step.outcome] }}</span><small>{{ step.detail }}</small></li></ul>
    </details>
    <p v-if="!records.length" class="empty">没有匹配的操作记录。</p>
  </section>
</template>
