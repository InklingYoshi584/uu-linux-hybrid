<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { darkTheme, NButton, NConfigProvider, NPopconfirm } from 'naive-ui'
import { Activity as ActivityIcon, ArrowRight, CircleHelp, Download, Gamepad2, Gauge, Layers3, Menu, Moon, Network, Settings2, Sun, Terminal, X } from 'lucide-vue-next'
import { account, activity, activityLabel, components, componentBusy, componentNotice, installed, refresh, service, stateError, stopAcceleration, updateComponents } from './state'
import { api, message } from './api'
import AccountPage from './AccountPage.vue'
import CatalogPage from './CatalogPage.vue'
import GamePage from './GamePage.vue'
import DiagnosticsPage from './DiagnosticsPage.vue'

const navigation = [
  ['overview', '概览', Gauge],
  ['games', '游戏库', Gamepad2],
  ['components', '客户端组件', Layers3],
  ['debug', '诊断', Terminal],
  ['settings', '设置', Settings2],
] as const
const route = ref(location.hash.slice(1) || 'overview')
const page = computed(() => route.value.split(/[/?]/)[0])
const gameId = computed(() => page.value === 'game' ? route.value.split('/')[1]?.split('?')[0] || '' : '')
const catalogHash = ref('#games')
const menu = ref(false)
const login = ref(false)
const error = ref('')
const stop = async () => {
  error.value = ''
  try { await stopAcceleration() } catch (e) { error.value = message(e) }
}
type Appearance = 'light' | 'dark' | 'system'
const storedTheme = localStorage.getItem('appearance')
const appearance = ref<Appearance>(storedTheme === 'light' || storedTheme === 'dark' ? storedTheme : 'system')
const media = matchMedia('(prefers-color-scheme: dark)')
const systemDark = ref(media.matches)
const dark = computed(() => appearance.value === 'dark' || (appearance.value === 'system' && systemDark.value))
function chooseTheme(theme: Appearance) {
  appearance.value = theme
  localStorage.setItem('appearance', theme)
}
function mediaChange(event: MediaQueryListEvent) { systemDark.value = event.matches }

const activeNav = computed(() => page.value === 'game' ? 'games' : page.value)
const pageLabel = computed(() => page.value === 'account' ? '账号' : navigation.find(([key]) => key === activeNav.value)?.[1] ?? '概览')
function readRoute() {
  route.value = location.hash.slice(1) || 'overview'
  menu.value = false
  error.value = ''
  window.scrollTo(0, 0)
}
function openAccount() {
  if (account.value?.authenticated || account.value?.can_retry_restore) location.hash = 'account'
  else login.value = true
}
const phase = computed(() => !components.value ? '加载中' : !installed.value ? '初始设置'
  : account.value?.restoring ? '恢复登录中' : account.value?.authenticated ? '已登录' : '未登录')
const themeOverrides = {
  common: {
    primaryColor: '#4d48e5',
    primaryColorHover: '#635bf4',
    primaryColorPressed: '#3b37b9',
    primaryColorSuppl: '#635bf4',
    borderRadius: '8px',
    fontFamily: 'Inter, "Noto Sans SC", "Microsoft YaHei", sans-serif',
  },
}
let stream: EventSource | undefined
let timer: number | undefined
let signalTimer: number | undefined
const revision = ref(0)
onMounted(() => {
  addEventListener('hashchange', readRoute)
  media.addEventListener('change', mediaChange)
  void refresh()
  stream = new EventSource('/api/events')
  stream.addEventListener('change', () => {
    clearTimeout(signalTimer)
    signalTimer = window.setTimeout(() => {
      revision.value += 1
      void refresh()
    }, 120)
  })
  stream.onerror = () => { void refresh() }
  timer = window.setInterval(() => {
    if (!document.hidden && (componentBusy.value || account.value?.restoring || activity.value || stream?.readyState !== 1)) void refresh()
  }, 1600)
})
onUnmounted(() => {
  removeEventListener('hashchange', readRoute)
  media.removeEventListener('change', mediaChange)
  stream?.close()
  clearInterval(timer)
  clearTimeout(signalTimer)
})
async function logout() {
  error.value = ''
  try {
    await api('sms/logout', {})
    await refresh()
  } catch (e) { error.value = message(e) }
}
</script>

<template>
  <NConfigProvider :theme="dark ? darkTheme : null" :theme-overrides="themeOverrides">
    <div class="shell" :class="{ dark }">
      <aside class="sidebar" :class="{ shown: menu }" aria-label="主导航">
        <a class="brand" href="#overview" @click="menu = false">
          <span class="brand-mark"><Network :size="21" /></span>
          <span><strong>UU Linux</strong><small>Hybrid</small></span>
        </a>
        <nav class="nav">
          <a v-for="[key,label,Icon] in navigation" :key="key"
            :href="key === 'games' ? catalogHash : '#' + key" :aria-current="activeNav === key ? 'page' : undefined"
            :class="{ unavailable: key === 'games' && !installed }" @click="menu = false">
            <component :is="Icon" :size="19" :stroke-width="1.8" />
            <span>{{ label }}</span>
          </a>
        </nav>
        <a class="side-footer" href="#settings" @click="menu = false">
          <span class="side-signal" :class="{ off: !service || stateError }"></span>
          <span><strong>本机控制服务</strong><small>{{ stateError ? '连接中断' : service ? '运行中' : '连接中' }}</small></span>
        </a>
      </aside>
      <button v-if="menu" class="menu-scrim" aria-label="关闭导航" @click="menu = false"></button>
      <div class="workspace">
        <header class="topbar">
          <div class="top-left">
            <button class="icon-button mobile-toggle" :aria-label="menu ? '关闭导航' : '打开导航'" :aria-expanded="menu" @click="menu = !menu">
              <X v-if="menu" :size="21" /><Menu v-else :size="21" />
            </button>
            <span class="breadcrumb">{{ pageLabel }}</span>
          </div>
          <div class="top-actions">
            <button class="icon-button" :aria-label="dark ? '切换浅色主题' : '切换深色主题'" @click="chooseTheme(dark ? 'light' : 'dark')">
              <Sun v-if="dark" :size="19" /><Moon v-else :size="19" />
            </button>
            <span v-if="components?.build" class="build-label">构建 {{ components.build }}</span>
            <button v-if="installed && account?.authenticated" type="button" class="signed-account" @click="openAccount">
              <span class="avatar" aria-hidden="true">U</span>{{ account.account_label || '网易账号' }}
            </button>
            <NButton v-else-if="installed" secondary type="primary" :disabled="account?.restoring" @click="openAccount">
              {{ account?.restoring ? '恢复登录中' : account?.can_retry_restore ? '恢复会话' : '登录' }}
            </NButton>
          </div>
        </header>
        <main class="main">
          <p v-if="stateError" class="notice error" role="alert">{{ stateError }} <button class="text-button" @click="refresh">重试</button></p>
          <p v-if="service?.stopping" class="notice" role="status">控制服务正在停止。</p>
          <p v-if="installed && page !== 'account' && !account?.authenticated && !account?.restoring && account?.notice" class="notice" role="status">{{ account.notice }}</p>

          <template v-if="!components">
            <div v-if="!stateError" class="panel empty" role="status">正在连接本机控制服务…</div>
          </template>

          <template v-else-if="(page === 'components') || (!installed && ['overview','game','games','account'].includes(page))">
            <div class="page-heading"><h1>{{ installed ? '客户端组件' : '准备客户端' }}</h1>
              <p>{{ installed ? '管理网易官方网络组件和本地游戏目录。' : '下载并校验官方组件后，即可浏览游戏并登录网易账号。' }}</p>
            </div>
            <section class="panel install-panel">
              <span class="feature-icon"><Layers3 :size="28" /></span>
              <div class="grow"><h2>{{ installed ? '官方组件' : '安装官方组件' }}</h2>
                <p class="muted">{{ components.error || (installed ? `当前构建 ${components.build}` : '尚未安装可用的组件') }}</p>
                <p v-if="componentNotice || componentBusy" class="action-status" role="status">{{ componentBusy ? components.update_stage || '正在检查官方组件…' : componentNotice }}</p>
                <p v-if="!components.managed" class="muted">当前服务以只读方式管理组件。</p>
              </div>
              <NButton type="primary" :loading="componentBusy" :disabled="!components.managed || service?.stopping" @click="updateComponents">
                <template #icon><Download :size="17" /></template>下载 / 更新客户端
              </NButton>
            </section>
            <a class="standalone-link" href="#debug"><CircleHelp :size="17" /> 查看环境诊断 <ArrowRight :size="15" /></a>
          </template>

          <CatalogPage v-else-if="page === 'games'" :route="route" @catalog="catalogHash = $event" />
          <GamePage v-else-if="page === 'game'" :key="gameId" :id="gameId" :back="catalogHash" @login="openAccount" />
          <DiagnosticsPage v-else-if="page === 'debug'" :revision="revision" />

          <template v-else-if="page === 'settings'">
            <div class="page-heading"><h1>设置</h1><p>管理网页外观，查看当前服务权限。</p></div>
            <section class="panel settings">
              <div class="setting"><div><h2>网页主题</h2><p>主题偏好保存在此浏览器。</p></div>
                <div class="segment" aria-label="网页主题">
                  <button v-for="[value, label] in ([['system','跟随系统'], ['light','浅色'], ['dark','深色']] as const)" :key="value"
                    :aria-pressed="appearance === value" @click="chooseTheme(value)">{{ label }}</button>
                </div>
              </div>
              <div class="setting"><div><h2>网页管理认证</h2><p>与网易账号独立。通过服务配置设定管理密码。</p></div><span class="pill">{{ service?.management_auth ? '已启用' : '本机访问' }}</span></div>
              <div class="setting"><div><h2>宿主机接入</h2><p>宿主辅助服务参与流量接入和网络回滚。</p></div><span class="pill">{{ service?.host_ingress ? '已启用' : '隔离模式' }}</span></div>
            </section>
          </template>

          <template v-else-if="page === 'account'">
            <div class="page-heading"><h1>网易账号</h1><p>查看登录状态与本地会话。</p></div>
            <section class="panel account-panel">
              <span class="avatar big">U</span>
              <div class="grow"><h2>{{ account?.account_label || phase }}</h2>
                <p class="muted">{{ account?.persisted ? '登录已加密保存' : '暂无加密登录会话' }}</p>
                <p v-if="account?.notice" class="action-status" role="status">{{ account.notice }}</p>
                <p v-if="error" class="notice error" role="alert">{{ error }}</p>
              </div>
              <NPopconfirm v-if="account?.authenticated" positive-text="退出" negative-text="取消" @positive-click="logout">
                <template #trigger><NButton>退出本机登录</NButton></template>
                退出会删除本机保存的登录会话。
              </NPopconfirm>
              <template v-else>
                <NButton v-if="account?.can_retry_restore" type="primary" @click="async () => { try { await api('sms/restore', {}); await refresh() } catch (e) { error = message(e) } }">恢复会话</NButton>
                <NButton :disabled="account?.restoring" @click="login = true">登录</NButton>
              </template>
            </section>
          </template>

          <template v-else>
            <div class="page-heading"><h1>加速概览</h1><p>管理当前会话，或从游戏库开始加速。</p></div>
            <section class="hero" aria-label="当前加速">
              <div class="hero-content">
                <span class="hero-state"><span class="state-dot" :class="{ live: activity?.ready && !activity?.stopping }"></span>{{ activityLabel }}</span>
                <h2>{{ activity?.game || (activityLabel === '启动中' ? '准备加速' : '暂无加速会话') }}</h2>
                <p>{{ activity?.node || (activityLabel === '启动中' ? '正在建立加速连接。' : '从游戏库选择游戏，由客户端匹配合适的路由节点。') }}</p>
                <NButton v-if="activity" color="#4e4786" :disabled="activityLabel === '停止中'" @click="stop">停止加速</NButton>
                <NButton v-else tag="a" :href="catalogHash" type="primary">浏览游戏 <ArrowRight :size="17" /></NButton>
              </div>
              <div class="hero-graphic" aria-hidden="true">
                <i></i><i></i><i></i><span><ActivityIcon :size="65" :stroke-width="1.2" /></span>
              </div>
            </section>
            <p v-if="error" class="notice error" role="alert">{{ error }}</p>
            <section class="overview-status" aria-label="客户端状态">
              <a class="panel status-card" href="#components"><span class="feature-icon"><Layers3 :size="21" /></span><div><h3>客户端组件</h3><p>{{ componentBusy ? components.update_stage || '更新中' : `构建 ${components.build}` }}</p></div><ArrowRight :size="16" /></a>
              <button class="panel status-card" @click="openAccount"><span class="feature-icon"><span class="small-initial">U</span></span><span><strong>网易账号</strong><small>{{ phase }}</small></span><ArrowRight :size="16" /></button>
              <a class="panel status-card" href="#debug"><span class="feature-icon"><Network :size="21" /></span><div><h3>流量接入</h3><p>{{ activity?.host_connected ? '宿主机已接入' : service?.host_ingress ? '宿主机接入待命' : '隔离模式' }}</p></div><ArrowRight :size="16" /></a>
            </section>
          </template>
        </main>
      </div>
      <AccountPage v-if="login" @close="login = false" />
    </div>
  </NConfigProvider>
</template>
