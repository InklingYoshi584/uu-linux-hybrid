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
  let updateStep = 2
  const stageLabels = ["检查官方版本", "下载官方安装包", "安装并提取组件", "校验并启用组件"]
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
      case 'components/repair':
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
        return route.fulfill({ json: { build: state.build, catalog_ready: Boolean(state.build), error: null, managed: true, updating: inUpdate, update_stage: inUpdate ? stageLabels[updateStep - 1] : null, update_step: inUpdate ? updateStep : null } })
      case 'account/status': return route.fulfill({ json: state.account })
      case 'account/sms/send': return route.fulfill({ json: { result: 200, attempt: 'fixture' } })
      case 'account/sms/verify':
        state.account = { ...signedOut, authenticated: true, persisted: true }
        return route.fulfill({ json: { result: 200, authenticated: true } })
      case 'account/restore':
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
    setUpdateStep: (step: number) => { updateStep = step },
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
  await expect(page.getByRole('button', { name: '获取验证码' })).toBeDisabled()
  await page.getByRole('checkbox', { name: /我已阅读并同意/ }).check()
  await page.getByRole('button', { name: '获取验证码' }).click()
  await page.getByLabel('验证码', { exact: true }).fill('000000')
  const agreement = page.getByRole('checkbox', { name: /我已阅读并同意/ })
  await agreement.uncheck()
  await expect(page.getByRole('dialog').getByRole('button', { name: '登录', exact: true })).toBeDisabled()
  await agreement.check()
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
  expect(backend.actions).toEqual(['account/restore', 'components', 'acceleration/stop'])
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

test('组件和账号查询失败时，概览仍能发现并停止已运行的会话', async ({ page }) => {
  const backend = await fixture(page, { active: { ...session } })
  await page.route('**/api/components', route => route.fulfill({ status: 503 }))
  await page.route('**/api/account/status', route => route.fulfill({ status: 503 }))
  await page.goto('/')
  await expect(page.getByRole('alert')).toContainText('组件状态可能已过期')
  await expect(page.getByRole('alert')).toContainText('账号状态可能已过期')
  await expect(page.getByRole('heading', { name: game.name })).toBeVisible()
  await page.getByRole('button', { name: '停止加速' }).click()
  await expect.poll(() => backend.actions).toContain('acceleration/stop')
  await expect(page.getByRole('button', { name: '停止加速' })).toBeHidden()
})

test('宿主授权异常时概览显示异常并可打开调试页', async ({ page }) => {
  await fixture(page)
  await page.route('**/api/service', route => route.fulfill({
    json: { account_enabled: true, management_auth: false, host_ingress: null, stopping: false },
  }))
  await page.goto('/')
  await page.getByRole('link', { name: /流量接入.*接入权限异常/ }).click()
  await expect(page).toHaveURL(/#debug$/)
})

test('普通查询超时后仍可重新读取状态', async ({ page }) => {
  await fixture(page)
  let recover: () => void = () => {}
  const recovered = new Promise<void>(resolve => { recover = resolve })
  let reads = 0
  await page.route('**/api/account/status', async route => {
    ++reads
    await recovered
    await route.fulfill({ json: { ...signedOut, authenticated: true, account_label: '本地测试账号' } }).catch(() => {})
  })
  await page.goto('/')
  await expect.poll(() => reads).toBe(1)
  await expect(page.getByRole('alert')).toContainText('账号状态可能已过期（读取超时）', { timeout: 10_000 })
  recover()
  await expect(page.getByRole('button', { name: '本地测试账号' })).toBeVisible()
})


test('重新下载需要确认，显示实际阶段并保留现有加速', async ({ page }) => {
  const backend = await fixture(page, { active: { ...session } })
  await page.goto('/#components')
  const repair = page.getByRole('button', { name: '重新下载并修复' })
  await repair.click()
  await page.getByRole('button', { name: '取消', exact: true }).click()
  expect(backend.actions).toEqual([])
  await repair.click()
  await page.getByRole('button', { name: '重新下载', exact: true }).click()
  await expect(page.getByRole('status')).toContainText(/2\/4.*下载官方安装包/s)
  await expect(repair).toBeDisabled()
  backend.setUpdateStep(4)
  await expect(page.getByRole('status')).toContainText(/4\/4.*校验并启用组件/s)
  backend.completeUpdate()
  await expect(page.getByRole('status')).toContainText('已重新下载并启用构建 5263')
  await page.getByRole('link', { name: '概览', exact: true }).click()
  await expect(page.getByRole('button', { name: '停止加速' })).toBeEnabled()
  expect(backend.actions).toEqual(['components/repair'])
})

test('首装完成时等待旧查询结束，再用新的状态恢复登录', async ({ page }) => {
  const backend = await fixture(page, { build: null, account: { ...signedOut, can_retry_restore: true } })
  let releaseOldRead: () => void = () => {}
  const oldRead = new Promise<void>(resolve => { releaseOldRead = resolve })
  let held = false
  await page.route('**/api/components', async route => {
    if (route.request().method() === 'GET' && backend.actions.includes('components') && !held) {
      held = true
      await oldRead
      return route.fulfill({ json: { build: null, catalog_ready: false, managed: true, updating: true } })
    }
    return route.fallback()
  })

  await page.goto('/')
  await page.getByRole('button', { name: '下载 / 更新客户端' }).click()
  await expect.poll(() => held).toBe(true)
  const response = page.waitForResponse(res => res.url().endsWith('/api/components') && res.request().method() === 'POST')
  backend.completeUpdate()
  await response
  releaseOldRead()
  await expect.poll(() => backend.actions).toContain('account/restore')
  await expect(page.getByRole('button', { name: '网易账号', exact: true })).toBeVisible()
})

test('离线自检使用独立超时，页面显示后台任务仍在运行', async ({ page }) => {
  await fixture(page)
  await page.addInitScript(() => {
    const timeout = AbortSignal.timeout.bind(AbortSignal)
    Object.defineProperty(window, 'testTimeouts', { value: [] })
    AbortSignal.timeout = (ms) => {
      (window as unknown as { testTimeouts: number[] }).testTimeouts.push(ms)
      return timeout(ms)
    }
  })
  let running = false
  await page.route('**/api/diagnostics', route => route.fulfill({ json: {
    checks: [], operations: running ? [{ id: 1, timestamp: Date.now(), name: '离线自检', category: '自检', outcome: 'running', summary: '', steps: [] }] : [],
  } }))
  await page.route('**/api/probe', route => {
    running = true
    return route.fulfill({ status: 504, body: '仍在执行' })
  })
  await page.goto('/#debug')
  const probe = page.getByRole('button', { name: '运行离线自检' })
  await probe.click()
  await expect(page.getByRole('alert')).toContainText('仍在执行')
  await expect(probe).toBeDisabled()
  expect(await page.evaluate(() => (window as unknown as { testTimeouts: number[] }).testTimeouts)).toContain(120_000)
  running = false
  await expect(probe).toBeEnabled()
})

test('登录窗口说明扫码限制，只提供手机验证码', async ({ page }) => {
  const backend = await fixture(page)
  await page.goto('/')
  await page.getByRole('button', { name: '登录', exact: true }).click()
  await page.getByRole('button', { name: '微信扫码' }).click()
  await expect(page.getByText('暂不支持微信扫码登录。')).toBeVisible()
  await expect(page.getByLabel('手机号')).toHaveCount(0)
  await page.getByRole('button', { name: '手机验证码' }).click()
  await expect(page.getByRole('button', { name: '获取登录码' })).toHaveCount(0)
  await expect(page.getByRole('button', { name: '获取验证码' })).toBeDisabled()
  expect(backend.actions).toEqual([])
})
