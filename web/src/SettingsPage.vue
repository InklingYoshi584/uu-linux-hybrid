<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import { Check, Copy, ExternalLink, Monitor, Moon, Sun } from 'lucide-vue-next'
import { NButton } from 'naive-ui'
import { api, message } from './api'
import CachePanel from './CachePanel.vue'
import { repo } from './links'

const themes = [['system', '跟随系统', Monitor], ['light', '浅色', Sun], ['dark', '深色', Moon]] as const
type Appearance = typeof themes[number][0]
defineProps<{ appearance: Appearance; revision: number }>()
defineEmits<{ theme: [value: Appearance] }>()

const credentials = { systemd: 'systemd 加密凭据', file: '本地加密文件', disabled: '不保存登录' }
const ingress = { auto: '自动检测', required: '要求宿主机接入', disabled: '仅隔离网络' }
const paths = [
  ['components_dir', '客户端组件'], ['cache_dir', '缓存目录'], ['install_temp_dir', '安装临时目录'],
  ['state_dir', '状态目录'], ['wine', 'Wine'], ['wineserver', 'Wineserver'],
] as const
type Settings = Record<typeof paths[number][0], string> & {
  listen: string
  management_auth: boolean
  credential_backend: keyof typeof credentials
  ingress: keyof typeof ingress
  build: { version: string | null; commit: string | null; timestamp: number | null; target: string }
}
const settings = ref<Settings>()
const error = ref('')
const copied = ref('')
let feedback: number | undefined
onUnmounted(() => clearTimeout(feedback))
const build = computed(() => settings.value?.build)
const date = computed(() => build.value?.timestamp == null ? '未知' : new Date(build.value.timestamp * 1000).toLocaleString('zh-CN', { hour12: false }))
async function load() {
  error.value = ''
  try { settings.value = await api<Settings>('settings') }
  catch (e) { error.value = message(e) }
}
async function copy(key: string, text: string) {
  try {
    await navigator.clipboard.writeText(text)
    copied.value = key
  } catch { copied.value = 'failed' }
  clearTimeout(feedback)
  feedback = window.setTimeout(() => { copied.value = '' }, 2500)
}
function copyBuild() {
  const info = build.value
  if (info) void copy('build', ['uu-linux-hybrid', info.version, info.commit || '未知提交', date.value, info.target].filter(Boolean).join(' · '))
}
onMounted(load)
</script>

<template>
  <div class="page-heading"><h1>设置</h1></div>
  <div class="preferences">
    <section class="panel theme">
      <h2>网页主题</h2>
      <p class="muted">仅保存在当前浏览器。</p>
      <div class="segment" aria-label="网页主题">
        <button v-for="[value, label, Icon] in themes" :key="value" :aria-pressed="appearance === value" @click="$emit('theme', value)">
          <component :is="Icon" :size="15" />{{ label }}
        </button>
      </div>
    </section>
    <section class="panel config">
      <header><h2>服务配置</h2><a :href="repo + '/blob/main/docs/configuration.md'" target="_blank" rel="noopener">配置文档 <ExternalLink :size="14" /></a></header>
      <p class="muted">当前生效的只读配置。修改配置文件或环境变量后，重启服务或重建容器。</p>
      <p v-if="error" role="alert" class="notice error">{{ error }} <NButton size="small" @click="load">重试</NButton></p>
      <p v-else-if="!settings" role="status">正在读取配置…</p>
      <template v-else>
        <dl>
          <div><dt>监听地址</dt><dd>{{ settings.listen }}</dd></div>
          <div><dt>网页访问密码</dt><dd>{{ settings.management_auth ? '已设置' : '未设置' }}</dd></div>
          <div><dt>登录凭据</dt><dd>{{ credentials[settings.credential_backend] }}</dd></div>
          <div><dt>流量接入策略</dt><dd>{{ ingress[settings.ingress] }}</dd></div>
        </dl>
        <h3>文件与目录</h3>
        <p class="muted">点击路径复制。容器部署显示容器内路径。</p>
        <dl>
          <div v-for="[key, label] in paths" :key="key">
            <dt>{{ label }}</dt>
            <dd><button :aria-label="'复制' + label + '路径'" @click="copy(key, settings[key])">
              <code>{{ settings[key] }}</code><Check v-if="copied === key" :size="15" /><Copy v-else :size="15" />
            </button></dd>
          </div>
        </dl>
      </template>
    </section>
    <CachePanel :revision="revision" />
    <section v-if="build" class="panel about">
      <header><h2>关于</h2><a :href="repo" target="_blank" rel="noopener">GitHub <ExternalLink :size="14" /></a></header>
      <p class="muted">uu-linux-hybrid · Linux 控制端</p>
      <dl>
        <div v-if="build.version"><dt>发行版本</dt><dd>{{ build.version }}</dd></div>
        <div><dt>构建提交</dt><dd><a v-if="build.commit" :href="repo + '/commit/' + build.commit" target="_blank" rel="noopener">{{ build.commit.slice(0, 8) }} <ExternalLink :size="13" /></a><span v-else>未知</span></dd></div>
        <div><dt>构建时间</dt><dd>{{ date }}</dd></div>
        <div><dt>目标平台</dt><dd>{{ build.target }}</dd></div>
        <div><dt>许可证</dt><dd><a :href="repo + '/blob/main/LICENSE'" target="_blank" rel="noopener">MIT <ExternalLink :size="13" /></a></dd></div>
      </dl>
      <NButton block secondary @click="copyBuild"><template #icon><Copy :size="15" /></template>{{ copied === 'build' ? '已复制构建信息' : '复制构建信息' }}</NButton>
    </section>
  </div>
  <p v-if="copied === 'failed'" class="notice error" role="alert">无法写入剪贴板，请手动选择文字复制。</p>
</template>

<style scoped>
.preferences { display: grid; grid-template-columns: minmax(305px, 1fr) minmax(0, 1.7fr); gap: 16px; align-items: start; }
.panel { padding: 20px; }
.config { grid-column: 2; grid-row: 1 / 4; }
header, dl div { display: flex; justify-content: space-between; align-items: center; gap: 14px; }
a, button { display: inline-flex; align-items: center; gap: 6px; }
a { color: var(--accent); font-size: 13px; }
a:hover { text-decoration: underline; }
p { margin-top: 6px; line-height: 1.6; }
.segment { display: flex; margin-top: 15px; }
.segment button { flex: 1; justify-content: center; padding: 8px 5px; }
dl { margin: 12px 0 0; font-size: 14px; }
dl div { padding: 11px 0; }
dl div + div { border-top: 1px solid var(--line); }
dt { flex-shrink: 0; color: var(--muted); }
dd { margin: 0; text-align: right; overflow-wrap: anywhere; min-width: 0; }
dd button { background: none; border: 0; padding: 3px 0; color: inherit; max-width: 100%; text-align: inherit; }
dd button:hover, dd svg { color: var(--accent); }
code { font-size: 13px; min-width: 0; }
.about dl { margin-bottom: 12px; }
h3 { margin: 18px 0 0; }
@media (max-width: 1050px) {
  .preferences { grid-template-columns: minmax(0, 1fr); }
  .config { grid-column: auto; grid-row: auto; }
}
@media (max-width: 540px) {
  .panel { padding: 15px; }
  .config dl:last-child div { display: block; }
  .config dl:last-child dd { text-align: left; margin-top: 4px; }
}
</style>
