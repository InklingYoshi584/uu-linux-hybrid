<script setup lang="ts">
import GameImage from './GameImage.vue'
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { NButton, NInputNumber, NModal, NPagination, NSelect } from 'naive-ui'
import { ArrowLeft, ChevronRight, RefreshCw, Zap } from 'lucide-vue-next'
import { api, flight, gameQuery, message, modes, number, platformLabel } from './api'
import type { Activity, Game, Node, NodePage, ProcessInfo, Zone } from './api'
import { account, activity, activityLabel, canStopAcceleration, canLogIn, canQueryNodes, canRestoreAccount, canStartAcceleration, pendingGame, refresh, stopAcceleration } from './state'

const props = defineProps<{ id: string; back: string }>()
const emit = defineEmits<{ login: [] }>()
const game = ref<Game>()
const zones = ref<{ value: string; label: string }[]>([])
const zone = ref('')
const nodes = ref<NodePage>()
const loading = ref(false)
const error = ref('')
const gameError = ref('')
const feedback = ref('')
const detail = ref<Node>()
const detailText = ref('')
const canCopy = ref(false)
type NodeSort = 'default' | 'rtt' | 'load' | 'process'
type AccelMode = 'route' | 'process'
const sort = ref<NodeSort>('default')
const sortOptions: { label: string; value: NodeSort }[] = [
  { label: '默认排序', value: 'default' },
  { label: '延迟从低到高', value: 'rtt' },
  { label: '负载从低到高', value: 'load' },
  { label: '进程模式优先', value: 'process' },
]
const mode = ref<AccelMode>('route')
const modeOptions: { label: string; value: AccelMode }[] = [
  { label: '路由模式', value: 'route' },
  { label: '进程模式', value: 'process' },
]
const pidPrompt = ref<{ node?: Node } | null>(null)
const targetPid = ref<number | null>(null)
const pidError = ref('')
const processes = ref<ProcessInfo[]>([])
const processLoading = ref(false)
const processError = ref('')
const processOptions = computed(() => processes.value.map(process => ({
  value: process.pid,
  label: `${process.name} (${process.pid})${process.command ? ` · ${process.command}` : ''}`,
})))
const isProcessMode = (node?: Node) => node?.mode === 'proxy' || node?.mode === 'socks5'
const starting = computed(() => pendingGame.value === props.id)
const activeHere = computed(() => activity.value?.gid === props.id)
const phase = computed(() => {
  if (starting.value) return { step: 1, label: '请求加速授权' }
  if (!activeHere.value || !canStopAcceleration.value) return null
  if (!activity.value?.ready) return { step: 2, label: '启动路由引擎与网络接入' }
  return { step: 3, label: activity.value.host_connected ? '已加速' : '隔离会话已就绪' }
})
const canStart = computed(() => nodes.value?.can_auto_select && canStartAcceleration.value && !loading.value)
const isAuthenticated = canQueryNodes
let disposed = false
let detailRequest = 0
const catalogId = (() => {
  try { return decodeURIComponent(props.id) } catch { return '' }
})()
onMounted(async () => {
  if (!catalogId) { gameError.value = '没有找到这款游戏。'; return }
  try { game.value = await api<Game>(`catalog/${encodeURIComponent(catalogId)}`) }
  catch (e) { gameError.value = message(e) }
})
onUnmounted(() => { disposed = true; detailRequest++ })

watch([game, isAuthenticated], ([selected, loggedIn], [, previous]) => {
  if (selected && loggedIn && !nodes.value) void reload()
  if (previous && !loggedIn) {
    nodes.value = undefined
    zone.value = ''
    zones.value = []
    closeDetail()
  }
})
async function reload(selected?: string, manual = false) {
  if (!game.value || !isAuthenticated.value || loading.value) return
  loading.value = true
  nodes.value = undefined
  error.value = ''
  feedback.value = ''
  try {
    await gameQuery(async () => {
      if (disposed || !isAuthenticated.value) return
      if (!zones.value.length) {
        const cached = await api<Zone[] | null>(flight(catalogId, 'zones'))
        if (disposed) return
        const groups = cached === null || (manual && !cached.length) ? await api<Zone[]>(flight(catalogId, 'zones'), {}) : cached
        if (disposed) return
        let automatic: string | undefined
        zones.value = groups.flatMap(group => group.servers.map(server => {
          if (!automatic && [group.name, server.name].some(label => label.trim() === '智能匹配')) automatic = server.sid
          const label = [group.name, server.name !== group.name && server.name !== '所有服务器' ? server.name : ''].filter(Boolean).join(' · ')
          return { value: server.sid, label: label || server.sid }
        }))
        zone.value = automatic || zones.value[0]?.value || ''
      }
      if (selected) zone.value = selected
      if (!zone.value) { error.value = '网易当前没有返回可选区服。'; return }
      await api(flight(catalogId, 'profile'), { sid: zone.value })
      if (!disposed) await loadPage(1, zone.value)
    })
  } catch (e) { if (!disposed) error.value = message(e) }
  finally { loading.value = false }
}
async function loadPage(page: number, sid: string) {
  const result = await api<NodePage>(flight(catalogId, `nodes?${new URLSearchParams({ sid, page: String(page), sort: sort.value })}`))
  if (!disposed && isAuthenticated.value && zone.value === sid) nodes.value = result
}
function changeSort(value: NodeSort) {
  if (sort.value === value) return
  sort.value = value
  if (zone.value) void reload(zone.value)
}
async function paginate(page: number) {
  if (loading.value || !zone.value) return
  loading.value = true
  error.value = ''
  try { await loadPage(page, zone.value) }
  catch (e) { if (!disposed) error.value = message(e) }
  finally { loading.value = false }
}
async function loadProcesses() {
  processLoading.value = true
  processError.value = ''
  try { processes.value = await api<ProcessInfo[]>('processes') }
  catch (e) { processes.value = []; processError.value = message(e) }
  finally { processLoading.value = false }
}
function beginStart(node?: Node) {
  const selected = nodes.value
  if (!canStart.value || !selected?.sid || selected.revision == null) return
  if (node && node.mode !== 'tun2proxy' && !isProcessMode(node)) return
  const process = node ? isProcessMode(node) : mode.value === 'process'
  if (!process) { void launch(node); return }
  closeDetail()
  targetPid.value = null
  pidError.value = ''
  pidPrompt.value = { node }
  void loadProcesses()
}
function cancelPidPrompt() {
  pidPrompt.value = null
  pidError.value = ''
}
function confirmPidPrompt() {
  if (!targetPid.value || targetPid.value <= 0) {
    pidError.value = '请输入有效的目标游戏进程 PID。'
    return
  }
  const node = pidPrompt.value?.node
  pidPrompt.value = null
  void launch(node, targetPid.value)
}
async function launch(node?: Node, pid?: number) {
  const selected = nodes.value
  if (!canStart.value || !selected?.sid || selected.revision == null) return
  closeDetail()
  pendingGame.value = props.id
  feedback.value = ''
  error.value = ''
  try {
    const response = await api<Activity>(flight(catalogId, 'start'), {
      sid: selected.sid, revision: selected.revision, node_index: node?.index,
      target_pid: pid || undefined,
      mode: node ? (isProcessMode(node) ? 'process' : 'route') : mode.value,
    })
    activity.value = response
    feedback.value = ''
  } catch (e) { feedback.value = message(e) }
  finally { pendingGame.value = ''; await refresh() }
}
async function stop() {
  feedback.value = ''
  try { await stopAcceleration() } catch (e) { feedback.value = message(e) }
}
function closeDetail() { detail.value = undefined; detailRequest++ }
async function openNode(node: Node) {
  const selected = nodes.value
  if (!selected?.sid || selected.revision == null) return
  detail.value = node
  detailText.value = '正在读取节点字段…'
  canCopy.value = false
  const request = ++detailRequest
  try {
    const params = new URLSearchParams({ sid: selected.sid, revision: String(selected.revision) })
    const fields = await api<unknown>(flight(catalogId, `nodes/${node.index}?${params}`))
    if (detailRequest !== request) return
    detailText.value = JSON.stringify(fields, null, 2)
    canCopy.value = true
  } catch (e) { if (detailRequest === request) detailText.value = message(e) }
}
const copied = ref(false)
async function copyFields() {
  try { await navigator.clipboard.writeText(detailText.value); copied.value = true }
  catch { copied.value = false }
}
function loadLabel(node: Node) {
  return node.total && node.online != null ? `${Math.round(100 * node.online / node.total)}%` : '未知'
}
</script>

<template>
  <a :href="back" class="standalone-link back-link"><ArrowLeft :size="16" /> 返回游戏库</a>
  <div v-if="activeHere && (!game || !isAuthenticated)" class="notice session-notice">
    <span>{{ activity?.game }} · {{ activityLabel }}</span>
    <NButton :disabled="!canStopAcceleration" @click="stop">停止加速</NButton>
  </div>
  <p v-if="feedback && activeHere && (!game || !isAuthenticated)" class="notice error" role="alert">{{ feedback }}</p>
  <div v-if="gameError" class="notice error" role="alert">{{ gameError }}</div>
  <p v-else-if="!game" class="panel empty" role="status">正在读取游戏信息…</p>
  <template v-else>
    <header class="page-heading game-heading">
      <GameImage :id="game.id" kind="logo" />
      <div><h1>{{ game.name }}</h1><p>{{ [platformLabel(game.platform), game.free ? '免费支持' : '', game.subtitle !== game.name ? game.subtitle : ''].filter(Boolean).join(' · ') }}</p></div>
    </header>
    <div class="game-layout">
      <section class="panel game-actions">
        <h2>加速设置</h2>
        <template v-if="isAuthenticated">
          <label for="zone-select">区服</label>
          <NSelect id="zone-select" :value="zone || null" :options="zones" :loading="loading" :disabled="loading || Boolean(pendingGame)" placeholder="等待区服列表" @update:value="value => reload(value)" />
          <label for="accel-mode">加速模式</label>
          <NSelect id="accel-mode" v-model:value="mode" :options="modeOptions" :disabled="Boolean(pendingGame)" />
          <NButton v-if="activeHere" type="error" secondary :disabled="!canStopAcceleration" @click="stop">{{ !canStopAcceleration ? '停止中' : '停止加速' }}</NButton>
          <NButton v-else type="primary" :loading="starting" :disabled="!canStart" @click="beginStart()"><template #icon><Zap :size="16" /></template>自动加速</NButton>
          <NButton :disabled="loading || Boolean(pendingGame)" @click="reload(undefined, true)"><template #icon><RefreshCw :size="16" /></template>刷新节点</NButton>
          <div v-if="phase" class="acceleration-progress" role="status">
            <div class="progress-heading"><strong>{{ phase.step }}/3</strong> {{ phase.label }}</div>
            <div class="progress-segments" aria-hidden="true"><span v-for="step in 3" :key="step" :class="{ filled: step <= phase.step }"></span></div>
            <small v-if="phase.step === 3 && activity?.node">{{ activity.node }}</small>
            <small v-if="phase.step === 3 && !activity?.host_connected">宿主游戏和浏览器仍走原有网络。</small>
          </div>
          <p v-if="feedback || (activeHere && !canStopAcceleration)" class="action-status" role="status">{{ feedback || '正在停止并恢复网络…' }}</p>
        </template>
        <template v-else><p class="muted">{{ account?.restoring ? '正在恢复登录会话。' : '登录后查询节点并启动加速。' }}</p><NButton type="primary" :disabled="!canLogIn && !canRestoreAccount" @click="emit('login')">{{ canRestoreAccount ? '恢复会话' : '登录网易账号' }}</NButton></template>
      </section>
      <section class="panel node-panel">
        <header class="list-heading node-heading">
          <h2>候选节点</h2>
          <div class="node-heading-meta">
            <span class="muted">{{ nodes ? `${number.format(nodes.total)} 个节点` : '' }}</span>
            <label for="node-sort">排序</label>
            <NSelect id="node-sort" :value="sort" :options="sortOptions" :disabled="loading || Boolean(pendingGame)" style="width: 150px" @update:value="changeSort" />
          </div>
        </header>
        <p v-if="error" class="notice error" role="alert">{{ error }}</p>
        <p v-else-if="loading && !nodes" class="empty" role="status">正在查询区服与节点…</p>
        <p v-else-if="!isAuthenticated" class="empty">登录后可查看区服和节点延迟。</p>
        <p v-else-if="nodes && !nodes.can_auto_select" class="notice">当前区服没有可启动的路由节点。</p>
        <div v-if="nodes?.nodes.length" class="node-list">
          <div class="node-row node-labels" aria-hidden="true"><span>节点</span><span>延迟</span><span>模式</span><span>负载</span><span></span></div>
          <button v-for="node in nodes.nodes" :key="node.index" type="button" class="node-row" @click="copied = false; openNode(node)">
            <span class="node-name"><strong>{{ node.name || `节点 ${node.index + 1}` }}</strong><small v-if="node.location && node.location !== node.name">{{ node.location }}</small></span>
            <span class="node-delay">{{ node.rtt != null ? node.rtt + ' ms' : '未知' }}</span>
            <span>{{ modes[node.mode || ''] || node.mode || '未知' }}</span><span>{{ loadLabel(node) }}</span><ChevronRight :size="16" />
          </button>
        </div>
        <div v-if="nodes && nodes.pages > 1" class="pagination"><NPagination :page="nodes.page" :page-count="nodes.pages" :page-slot="5" :disabled="loading" @update:page="paginate" /></div>
      </section>
    </div>
    <NModal :show="Boolean(detail)" preset="card" class="node-modal" :title="detail?.name || '节点详情'" @update:show="!$event && closeDetail()">
      <pre class="node-json">{{ detailText }}</pre>
      <div class="actions"><NButton :disabled="!canCopy" @click="copyFields">{{ copied ? '已复制' : '复制 JSON' }}</NButton><NButton v-if="detail && (detail.mode === 'tun2proxy' || isProcessMode(detail))" type="primary" :disabled="!canStart" @click="beginStart(detail)">使用此节点</NButton></div>
    </NModal>
    <NModal :show="Boolean(pidPrompt)" preset="card" class="pid-modal" title="进程模式连接" @update:show="!$event && cancelPidPrompt()">
      <div class="form-stack">
        <p class="muted">会接管选中进程及其全部子进程的 TCP 流量，其他程序和浏览器保持原有网络。加速 Steam 创意工坊时请选择名为 steam 的主进程，会自动包含 steamwebhelper 等子进程。</p>
        <label for="process-pick">选择进程（包含子进程）</label>
        <NSelect id="process-pick" v-model:value="targetPid" :options="processOptions" filterable clearable :loading="processLoading" placeholder="搜索进程名称或 PID，例如 steam" />
        <p v-if="processError" class="notice error" role="alert">{{ processError }}</p>
        <label for="process-pid">目标游戏进程 PID（包含子进程）</label>
        <NInputNumber id="process-pid" v-model:value="targetPid" :min="1" placeholder="例如 Minecraft Java 或 Steam 主进程 PID" style="width: 100%" />
        <p v-if="pidError" class="notice error" role="alert">{{ pidError }}</p>
        <div class="actions"><NButton @click="cancelPidPrompt">取消</NButton><NButton type="primary" :loading="Boolean(pendingGame)" @click="confirmPidPrompt">连接</NButton></div>
      </div>
    </NModal>
  </template>
</template>
