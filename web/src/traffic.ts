import { ref, shallowRef, watch } from 'vue'
import { api, type SessionMetrics } from './api'

export function bytes(n: number) {
  const i = Math.min(4, Math.floor(Math.log(Math.max(1,n)) / Math.log(1024)))
  return (n / 1024 ** i).toFixed(i ? 1 : 0) + ' ' + ['B','KiB','MiB','GiB','TiB'][i]
}

export function useTraffic(session: () => number | undefined, interval: number, binding: () => string | null | undefined = () => undefined) {
  const snapshot = shallowRef<SessionMetrics>()
  const offline = ref(false)
  watch([session, binding], ([id], _, onCleanup) => {
    snapshot.value = undefined
    offline.value = false
    if (id == null) return
    const lifetime = new AbortController()
    const signal = lifetime.signal
    let busy = false
    async function refresh() {
      if (busy || document.hidden) return
      busy = true
      try {
        const data = await api<SessionMetrics | null>('acceleration/metrics', undefined, { signal, timeoutMs: 3000 })
        if (signal.aborted) return
        offline.value = data?.id !== id
        if (data && !offline.value) snapshot.value = data
      } catch {
        if (!signal.aborted) offline.value = true
      } finally { busy = false }
    }
    void refresh()
    const timer = window.setInterval(refresh, interval)
    document.addEventListener('visibilitychange', refresh)
    onCleanup(() => {
      lifetime.abort()
      clearInterval(timer)
      document.removeEventListener('visibilitychange', refresh)
    })
  }, { immediate: true })
  return { snapshot, offline }
}
