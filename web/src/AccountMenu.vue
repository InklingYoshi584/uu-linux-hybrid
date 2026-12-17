<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { NButton } from 'naive-ui'
import { ChevronDown, ExternalLink, LogOut } from 'lucide-vue-next'
import { api, message } from './api'
import { account, canLogIn, canRestoreAccount, installed, refresh, service } from './state'
import LoginDialog from './LoginDialog.vue'

const memberships = new Map([
  ['inactive', '非会员'], ['trial', '试用会员'], ['advanced', '高级会员'], ['global', '全球会员'],
])
const membership = computed(() => memberships.get(account.value?.membership ?? ''))
const label = computed(() => account.value?.account_label || '网易账号')
const panel = ref<HTMLElement>()
const login = ref(false)
const confirming = ref(false)
const pending = ref(false)
const error = ref('')

function close() {
  panel.value?.hidePopover()
  login.value = false
}
function open() {
  if (account.value?.authenticated || canRestoreAccount.value) {
    panel.value?.showPopover()
    panel.value?.focus()
  } else if (canLogIn.value) login.value = true
}
defineExpose({ open, close })

watch([() => account.value?.authenticated, canRestoreAccount, installed], () => {
  if (!canLogIn.value || account.value?.authenticated) login.value = false
  if (!account.value?.authenticated && !canRestoreAccount.value) panel.value?.hidePopover()
})
async function submit(action: 'restore' | 'logout') {
  if (pending.value) return
  pending.value = true
  error.value = ''
  try {
    await api('account/' + action, {})
    await refresh()
    close()
  } catch (e) { error.value = message(e) }
  finally { pending.value = false }
}
</script>

<template>
  <div class="account-entry">
    <button v-if="account?.authenticated" class="signed-account" type="button" popovertarget="account-menu" :aria-label="label" :title="label">
      <span class="avatar" aria-hidden="true">U</span><span class="name">{{ label }}</span><ChevronDown :size="15" />
    </button>
    <span v-else :title="!installed ? '请先安装客户端组件' : service && !service.account_enabled ? '局域网模式下无法登录' : undefined">
      <NButton secondary type="primary" :disabled="pending || (!canLogIn && !canRestoreAccount)" @click="open">
        {{ account?.restoring ? '恢复登录中' : account?.can_retry_restore ? '恢复会话' : '登录' }}
      </NButton>
    </span>

    <section ref="panel" id="account-menu" popover="auto" class="panel account-menu" tabindex="-1" aria-label="账号菜单"
      @beforetoggle="confirming = false; error = ''">
      <template v-if="account?.authenticated">
        <div class="identity">
          <span class="avatar" aria-hidden="true">U</span>
          <div>
            <h3>{{ label }}</h3>
            <span v-if="membership" class="membership">{{ membership }}</span>
            <p class="muted">{{ account.persisted ? '登录已加密保存' : '登录未保存到本机' }}</p>
          </div>
        </div>
        <a class="action" href="https://uu.163.com/" target="_blank" rel="noopener noreferrer" @click="close">
          <ExternalLink :size="17" />网易 UU 官网
        </a>
        <button v-if="!confirming" class="action logout" type="button" @click="confirming = true">
          <LogOut :size="17" />退出本机登录
        </button>
        <div v-else class="confirm">
          <p>{{ account.persisted ? '退出将删除本机保存的登录会话。' : '确认退出本机登录？' }}</p>
          <div class="actions">
            <NButton size="small" :disabled="pending" @click="confirming = false; error = ''">取消</NButton>
            <NButton size="small" type="error" :loading="pending" @click="submit('logout')">退出</NButton>
          </div>
        </div>
      </template>
      <div v-else-if="canRestoreAccount" class="confirm">
        <h3>恢复本机登录</h3>
        <p class="muted">{{ account?.notice || '可尝试恢复已保存的会话，或重新登录。' }}</p>
        <div class="actions">
          <NButton size="small" :disabled="pending || !canLogIn" @click="close(); login = true">重新登录</NButton>
          <NButton size="small" type="primary" :loading="pending" @click="submit('restore')">重试恢复</NButton>
        </div>
      </div>
      <p v-if="error" role="alert" class="notice error">{{ error }}</p>
    </section>
    <LoginDialog v-if="login" @close="login = false" />
  </div>
</template>

<style scoped>
.account-entry { display: flex; align-items: center; gap: 12px; margin-left: 6px; }
.account-entry::before { content: ''; height: 22px; border-left: 1px solid var(--line); }
.signed-account, .identity, .action { display: flex; align-items: center; gap: 9px; }
.signed-account, .action { border: 0; background: transparent; color: inherit; font-size: 14px; border-radius: 8px; }
.signed-account { padding: 4px 6px; min-height: 36px; }
.signed-account:hover, .action:hover { background: var(--tint); }
.name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 160px; }
.avatar { display: grid; place-items: center; flex: none; width: 29px; height: 29px; color: var(--accent); background: var(--tint); border-radius: 50%; font-weight: 750; }
.account-menu { position: absolute; inset: 60px 34px auto auto; margin: 0; width: min(284px, 94vw); max-height: calc(100dvh - 76px); padding: 7px; box-shadow: 0 10px 32px #09132b26; overflow-wrap: anywhere; }
.identity { padding: 10px 9px 15px; margin-bottom: 5px; border-bottom: 1px solid var(--line); gap: 12px; }
.identity .avatar { width: 42px; height: 42px; font-size: 19px; }
.membership { color: var(--accent); font-size: 13px; }
.identity p { margin-top: 3px; }
.action { width: 100%; padding: 11px; }
.logout { color: var(--error); }
.confirm { font-size: 14px; padding: 10px; }
.confirm p { margin: 5px 0 12px; }
@media (max-width: 780px) {
  .signed-account .name, .signed-account svg { display: none; }
  .account-entry { gap: 5px; }
  .account-menu { inset: 51px 10px auto auto; }
}
</style>
