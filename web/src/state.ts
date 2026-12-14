import { computed, ref } from 'vue'
import { api, ApiError, message } from './api'
import type { AccountState, Activity, ComponentState, ServiceState } from './api'

export const components = ref<ComponentState>()
export const account = ref<AccountState | null>()
export const activity = ref<Activity | null>()
export const service = ref<ServiceState>()
export const stateError = ref('')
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
let current: Promise<void> | undefined
let refreshAgain = false
export function refresh() {
  if (current) {
    refreshAgain = true
    return current
  }
  current = (async () => {
    do {
      refreshAgain = false
      try {
        const availability = await api<ServiceState>('service')
        service.value = availability
        const [build, session, engine] = await Promise.all([
          api<ComponentState>('components'),
          availability.account_enabled ? api<AccountState>('sms/status').catch(onBusy) : null,
          availability.account_enabled ? api<Activity | null>('acceleration') : null,
        ])
        components.value = build
        if (session !== undefined) account.value = session
        activity.value = engine
        stateError.value = ''
      } catch (error) {
        stateError.value = message(error)
      }
    } while (refreshAgain)
  })().finally(() => { current = undefined })
  return current
}

function onBusy(error: unknown) {
  if (error instanceof ApiError && error.status === 409) return undefined
  throw error
}

export async function updateComponents() {
  if (writingComponents || componentBusy.value) return
  writingComponents = true
  updating.value = true
  componentNotice.value = ''
  const firstInstall = !installed.value
  try {
    const result = await api<{ build: number; changed: boolean }>('components', {})
    componentNotice.value = result.changed ? `已启用构建 ${result.build}` : `构建 ${result.build} 已是当前版本`
    await refresh()
    if (firstInstall && account.value?.can_retry_restore && installed.value) {
      await api('sms/restore', {}).catch(() => {})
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
  try { await api('acceleration/stop', { id: activity.value.id }) }
  finally { stopping.value = false; await refresh() }
}
