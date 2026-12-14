import { expect, test, type Page } from '@playwright/test'
import type { AccountState } from '../src/api'

const game = { id: 'steam', name: 'Steam 商店', subtitle: 'Steam 社区与商店', platform: 'client', free: true }
const session = { id: 5, gid: 'steam', game: game.name, node: '华东 · 上海', ready: true, host_connected: true, stopping: false, component_build: 5263 }
const signedOut = { authenticated: false, persisted: false, restoring: false, can_retry_restore: false, account_label: null, membership: null, notice: null }
type Fixture = {
  build: number | null
  account: AccountState
  active: typeof session | null
}
async function fixture(page: Page, setup: Partial<Fixture> = {}, failedUpdates = 0) {
  const state: Fixture = { build: 5263, account: { ...signedOut }, active: null, ...setup }
  const actions: string[] = []
  let completeUpdate: () => void = () => {}
  const updateComplete = new Promise<void>(resolve => { completeUpdate = resolve })
  let inUpdate = false
  let zone = 'auto'
  let startGate: Promise<void> | undefined
  let approveStart: () => void = () => {}
  await page.route('**/api/**', async route => {
    const url = new URL(route.request().url())
    const path = url.pathname.slice(5)
    const post = route.request().method() === 'POST'
    if (post) actions.push(path)
    switch (path) {
      case 'events': return route.fulfill({ status: 204 })
      case 'service': return route.fulfill({ json: { account_enabled: true, management_auth: false, host_ingress: true, stopping: false } })
      case 'components':
        if (post) {
          if (failedUpdates > 0) {
            failedUpdates--
            return route.fulfill({ status: 502, body: '无法下载官方安装包。' })
          }
          inUpdate = true
          await updateComplete
          state.build = 5263
          inUpdate = false
          return route.fulfill({ json: { build: state.build, changed: true } })
        }
        return route.fulfill({ json: { build: state.build, catalog_ready: Boolean(state.build), error: null, managed: true, updating: inUpdate, update_stage: inUpdate ? '下载官方安装包' : null } })
      case 'sms/status': return route.fulfill({ json: state.account })
      case 'sms/send': return route.fulfill({ json: { result: 200, attempt: 'fixture' } })
      case 'sms/verify':
        state.account = { ...signedOut, authenticated: true, persisted: true }
        return route.fulfill({ json: { result: 200, authenticated: true } })
      case 'sms/restore':
        state.account = { ...signedOut, authenticated: true, persisted: true }
        return route.fulfill({ status: 204 })
      case 'acceleration': return route.fulfill({ json: state.active })
      case 'acceleration/stop':
        expect(route.request().postDataJSON()).toEqual({ id: 5 })
        state.active = null
        return route.fulfill({ status: 204 })
      case 'catalog': return route.fulfill({ json: { games: [game], page: 1, pages: 1, total: 1 } })
      case 'catalog/steam': return route.fulfill({ json: game })
      case 'games/steam/zones': return route.fulfill({ json: [
        { name: '智能匹配', servers: [{ sid: 'auto', name: '智能匹配' }] },
        { name: '亚洲', servers: [{ sid: 'asia', name: '亚洲' }] },
      ] })
      case 'games/steam/profile':
        zone = route.request().postDataJSON().sid
        return route.fulfill({ status: 204 })
      case 'games/steam/nodes': return route.fulfill({ json: {
        nodes: [{ index: 15, name: '华东 · 上海', location: '上海', mode: 'tun2proxy', rtt: 24, total: 100, online: 19 }],
        sid: zone, revision: 16, can_auto_select: true, total: 1, page: 1, pages: 1,
      } })
      case 'games/steam/nodes/15': return route.fulfill({ json: { type: 'tun2proxy', location: '上海' } })
      case 'games/steam/start':
        expect(route.request().postDataJSON()).toEqual({ sid: 'asia', revision: 16, node_index: 15 })
        if (startGate) await startGate
        state.active = { ...session, ready: !startGate, host_connected: !startGate }
        return route.fulfill({ json: state.active })
      case 'diagnostics': return route.fulfill({ json: { checks: [], operations: [] } })
      default: return route.fulfill({ status: 404, body: path })
    }
  })
  return {
    state, actions, completeUpdate,
    holdStart: () => { startGate = new Promise(resolve => { approveStart = resolve }) },
    approveStart: () => approveStart(),
  }
}

test('空卷安装后可以浏览游戏并在详情完成登录', async ({ page }) => {
  const backend = await fixture(page, { build: null })
  await page.goto('/')
  await expect(page.getByRole('heading', { name: '准备客户端' })).toBeVisible()
  await expect(page.getByRole('button', { name: '登录', exact: true })).toBeHidden()
  await page.getByRole('button', { name: '下载 / 更新客户端' }).click()
  backend.completeUpdate()
  await expect(page.getByRole('heading', { name: '加速概览' })).toBeVisible()
  await page.getByRole('link', { name: '浏览游戏' }).click()
  await page.getByRole('textbox', { name: '搜索游戏' }).fill('Steam')
  await expect.poll(() => new URL(page.url()).hash).toContain('q=Steam')
  await page.getByRole('link', { name: /Steam 商店/ }).click()
  await page.getByRole('button', { name: '登录网易账号' }).click()
  await page.getByLabel('手机号').fill('10000000000')
  await page.getByRole('button', { name: '获取验证码' }).click()
  await page.getByLabel('验证码', { exact: true }).fill('000000')
  await page.getByRole('dialog').getByRole('button', { name: '登录', exact: true }).click()
  await expect(page.getByRole('button', { name: '自动加速' })).toBeEnabled()
  const selector = page.locator('#zone-select')
  await expect(selector).toContainText('智能匹配')
  await selector.click()
  await page.getByText('亚洲', { exact: true }).last().click()
  await page.getByRole('button', { name: /华东 · 上海/ }).click()
  await expect(page.getByRole('dialog')).toContainText('tun2proxy')
  backend.holdStart()
  await page.getByRole('button', { name: '使用此节点' }).click()
  await expect(page.getByText('请求加速授权', { exact: false })).toContainText('1/3')
  backend.approveStart()
  await expect(page.getByText('启动路由引擎与网络接入', { exact: false })).toContainText('2/3')
  backend.state.active = { ...session, host_connected: false }
  await expect(page.getByText('隔离会话已就绪', { exact: false })).toContainText('3/3')
  await expect(page.getByText('宿主游戏和浏览器仍走原有网络。')).toBeVisible()
  backend.state.active = { ...session }
  await expect(page.getByText('已加速', { exact: false })).toContainText('3/3')
  await expect(page.getByRole('button', { name: '停止加速' })).toBeEnabled()
  await page.getByRole('button', { name: '停止加速' }).click()
  await expect(page.getByRole('button', { name: '自动加速' })).toBeEnabled()
})

test('迁移提示可恢复，更新期间仍能从概览停止加速', async ({ page }) => {
  const backend = await fixture(page, {
    account: { ...signedOut, can_retry_restore: true, notice: '本地会话解密失败，请挂载原密钥。' },
    active: { ...session },
  })
  await page.goto('/')
  await page.getByRole('button', { name: '恢复会话', exact: true }).click()
  await expect(page.getByRole('status')).toContainText('原密钥')
  await page.getByRole('main').getByRole('button', { name: '恢复会话' }).click()
  await expect(page.getByText('登录已加密保存')).toBeVisible()
  await page.getByRole('link', { name: '客户端组件', exact: true }).click()
  await page.getByRole('button', { name: '下载 / 更新客户端' }).click()
  await page.getByRole('link', { name: '概览', exact: true }).click()
  await expect(page.getByText('加速中', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: '停止加速' }).click()
  await expect(page.getByRole('heading', { name: '暂无加速会话' })).toBeVisible()
  backend.completeUpdate()
  expect(backend.actions).toEqual(['sms/restore', 'components', 'acceleration/stop'])
})

test('桌面浅色与手机深色页面可用', async ({ page }, info) => {
  await fixture(page, { account: { ...signedOut, authenticated: true, persisted: true }, active: { ...session } })
  await page.goto('/')
  await expect(page.getByRole('heading', { name: game.name })).toBeVisible()
  await page.screenshot({ path: info.outputPath('desktop.png'), fullPage: true })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.getByRole('button', { name: '切换深色主题' }).click()
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390)
  await page.screenshot({ path: info.outputPath('mobile.png'), fullPage: true })
  await page.getByRole('button', { name: '打开导航' }).click()
  await page.getByRole('link', { name: '游戏库', exact: true }).click()
  await expect(page.getByRole('heading', { name: '游戏库' })).toBeVisible()
  await expect(page.getByRole('link', { name: /Steam 商店/ })).toBeVisible()
})

test('失败的首装可重试，过期会话返回登录入口', async ({ page }) => {
  const backend = await fixture(page, { build: null }, 1)
  await page.goto('/')
  const update = page.getByRole('button', { name: '下载 / 更新客户端' })
  await update.click()
  await expect(page.getByRole('status')).toContainText('无法下载官方安装包')
  await expect(update).toBeEnabled()
  await update.click()
  backend.completeUpdate()
  await expect(page.getByRole('heading', { name: '加速概览' })).toBeVisible()
  backend.state.account = { ...signedOut, notice: '网易未接受保存的会话。请使用短信登录。' }
  await page.reload()
  await expect(page.getByRole('status')).toContainText('请使用短信登录')
  await page.getByRole('button', { name: '登录', exact: true }).click()
  await expect(page.getByRole('dialog')).toBeVisible()
})
