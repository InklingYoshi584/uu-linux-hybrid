import { computed, ref, type Ref } from 'vue'
import { api, ApiError, message } from './api'
import type { AccountState, Activity, ComponentState, ServiceState } from './api'

export const components = ref<ComponentState>()
export const account = ref<AccountState | null>()
export const activity = ref<Activity | null>()
export const service = ref<ServiceState>()
const stateErrors = ref<Record<string, string>>({})
export const stateError = computed(() => Object.values(stateErrors.value).filter(Boolean).join('；'))
export const componentNotice = ref('')
export const stopping = ref(false)
export const updating = ref(false)
export const pendingGame = ref('')
export const componentBusy = computed(() => updating.value || components.value?.updating)
export const installed = computed(() => Boolean(components.value?.build && components.value.catalog_ready))
export const activityLabel = computed(() => stopping.value || activity.value?.stopping ? '停止中'
  : activity.value?.ready ? (activity.value.host_connected ? '加速中' : '隔离会话已就绪')
    : activity.value || pendingGame.value ? '启动中' : '空闲')

let writingComponents = false
function refreshState<T>(label: string, state: Ref<T>, query: () => Promise<T>) {
  let current: Promise<void> | undefined
  let queued: Promise<void> | undefined

  function start() {
    current = (async () => {
      try {
        state.value = await query()
        delete stateErrors.value[label]
      } catch (error) {
        stateErrors.value[label] = `${label}状态可能已过期（${message(error)}）`
      }
    })().finally(() => { current = undefined })
    return current
  }

  return function load() {
    if (queued) return queued
    if (!current) return start()
    queued = current.then(() => {
      queued = undefined
      return start()
    })
    return queued
  }
}

const refreshService = refreshState('控制服务', service, () => api<ServiceState>('service'))
const refreshComponents = refreshState('组件', components, () => api<ComponentState>('components'))
const refreshAccount = refreshState('账号', account, async () => {
  try { return await api<AccountState>('account/status') }
  catch (error) {
    if (error instanceof ApiError && error.status === 404) return null
    if (error instanceof ApiError && error.status === 409) return account.value
    throw error
  }
})
const refreshActivity = refreshState('加速', activity, async () => {
  try { return await api<Activity | null>('acceleration') }
  catch (error) {
    if (error instanceof ApiError && error.status === 404) return null
    throw error
  }
})

export async function refresh() {
  await Promise.all([refreshService(), refreshComponents(), refreshAccount(), refreshActivity()])
}

export async function updateComponents(mode: 'check' | 'repair' = 'check') {
  if (writingComponents || componentBusy.value) return
  writingComponents = true
  updating.value = true
  componentNotice.value = ''
  const firstInstall = !installed.value
  try {
    const path = mode === 'repair' ? 'components/repair' : 'components'
    const result = await api<{ build: number; changed: boolean }>(path, {}, { timeoutMs: 480_000 })
    componentNotice.value = mode === 'repair' ? `已重新下载并启用构建 ${result.build}`
      : result.changed ? `已启用构建 ${result.build}` : `构建 ${result.build} 已是当前版本`
    await refresh()
    if (firstInstall && account.value?.can_retry_restore && installed.value) {
      await api('account/restore', {}).catch(() => {})
      await refresh()
    }
  } catch (error) {
    componentNotice.value = message(error)
  } finally {
    writingComponents = false
    updating.value = false
    void refresh()
  }
}

export async function stopAcceleration() {
  if (!activity.value || stopping.value || activity.value.stopping) return
  stopping.value = true
  const id = activity.value.id
  try {
    await api('acceleration/stop', { id }, { timeoutMs: 8_000 })
    if (activity.value?.id === id) activity.value = { ...activity.value, stopping: true }
  } finally {
    stopping.value = false
    void refreshActivity()
  }
}
