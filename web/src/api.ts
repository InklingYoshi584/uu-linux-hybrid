export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message)
  }
}

export async function api<T = void>(
  path: string,
  body?: unknown,
  { signal, timeoutMs = body === undefined ? 8_000 : 45_000 }: { signal?: AbortSignal; timeoutMs?: number } = {},
) {
  const timeout = AbortSignal.timeout(timeoutMs)
  try {
    const response = await fetch(`/api/${path}`, {
      method: body === undefined ? 'GET' : 'POST',
      headers: {
        'x-uu-linux-hybrid': '1',
        ...(body === undefined ? {} : { 'content-type': 'application/json' }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
    })
    if (!response.ok) throw new ApiError(response.status, (await response.text()).trim() || `请求失败（${response.status}）`)
    return (response.status === 204 ? undefined : await response.json()) as T
  } catch (error) {
    if (timeout.aborted && !signal?.aborted) {
      throw new Error(body === undefined ? '读取超时' : '等待操作结果超时，请查看当前状态。')
    }
    throw error
  }
}

export const message = (error: unknown) => error instanceof Error ? error.message : '操作失败，请重试。'

export type ComponentState = {
  build: number | null
  error: string | null
  managed: boolean
  updating: boolean
  catalog_ready: boolean
  update_stage: string | null
  update_step?: number | null
}
export type AccountState = {
  authenticated: boolean
  persisted: boolean
  restoring: boolean
  can_retry_restore: boolean
  account_label: string | null
  membership: string | null
  notice: string | null
}
export type Activity = {
  id: number
  gid: string
  game: string
  node: string
  ready: boolean
  stopping: boolean
  host_connected: boolean
  component_build: number
}
export type ServiceState = {
  account_enabled: boolean
  management_auth: boolean
  host_ingress: boolean | null
  stopping: boolean
}
export type Game = {
  id: string
  name: string
  subtitle?: string
  platform: string
  free: boolean
}
export type Page<T> = { page: number; pages: number; total: number } & T
export type GamePage = Page<{ games: Game[] }>
export type Zone = { name: string; servers: { sid: string; name: string }[] }
export type Node = {
  index: number
  name?: string
  location?: string
  mode?: string
  rtt?: number
  online?: number
  total?: number
}
export type NodePage = Page<{ nodes: Node[]; sid: string; revision: number; can_auto_select: boolean }>

export const platforms: Record<string, string> = {
  client: 'PC', ps4: 'PlayStation', ps_portal: 'PS Portal', switch: 'Nintendo Switch',
  xbox: 'Xbox', steam_deck: 'Steam Deck', oculus: 'Oculus', simulator: '模拟器', platform: '对战平台',
}
export const modes: Record<string, string> = { tun2proxy: '路由模式', localproxy: '进程模式', https: 'HTTPS' }
export const platformLabel = (platform: string) => platforms[platform] || platform || '未知平台'
export const flight = (id: string, route: string) => `games/${encodeURIComponent(id)}/${route}`
export const number = new Intl.NumberFormat('zh-CN')

let gameQueries: Promise<unknown> = Promise.resolve()
export function gameQuery<T>(query: () => Promise<T>) {
  const next = gameQueries.then(query)
  gameQueries = next.catch(() => {})
  return next
}
