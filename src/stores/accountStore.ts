import { create } from 'zustand'
import { call } from '../lib/ipc'
import { notify } from './chatStore'
import type { Account } from '../lib/types'

const LIMITS_TTL = 300
// Auto refresh runs at most once a minute, even when the backend cannot update
// the snapshot (for example a web-only mock): this prevents a request loop.
let autoLimitsAt = 0

interface Accounts {
  auth?: { id?: string; phase: 'waiting' | 'success' | 'error' | 'cancelling'; text?: string }
  close: () => void
  oauthReady: (opened: boolean) => void
  copyLink: () => Promise<void>
  reopen: () => Promise<void>
  accounts: Account[]
  busy: boolean
  limitsBusy: boolean
  limitsError?: string
  load: () => Promise<void>
  refreshLimits: (id?: string) => Promise<void>
  login: (id?: string) => Promise<void>
}
export const useAccounts = create<Accounts>((set, get) => ({
  accounts: [],
  busy: false,
  limitsBusy: false,
  async load() {
    try {
      const accounts = await call<Account[]>('accounts_list')
      set({ accounts })
      const now = Date.now() / 1000
      const stale = accounts.some(
        (a) =>
          a.enabled &&
          a.status === 'ok' &&
          (!a.limits || now - a.limits.updatedAt > LIMITS_TTL),
      )
      if (stale && !get().limitsBusy && Date.now() - autoLimitsAt > 60_000) {
        autoLimitsAt = Date.now()
        void get()
          .refreshLimits()
          .catch(() => {})
      }
    } catch (e) {
      notify(e)
    }
  },
  async refreshLimits(id) {
    if (get().limitsBusy) return
    autoLimitsAt = Date.now()
    set({ limitsBusy: true, limitsError: undefined })
    try {
      await call('limits_refresh', { id: id ?? null })
      set({ limitsBusy: false, accounts: await call<Account[]>('accounts_list') })
    } catch (e) {
      set({ limitsBusy: false, limitsError: String(e) })
      void get().load()
      throw e
    }
  },
  close() {
    const { auth, busy } = get()
    if (!busy || !auth) return set({ auth: undefined })
    if (auth.phase === 'cancelling') return
    set({ auth: { ...auth, phase: 'cancelling' } })
    void call('cancel_oauth').catch((e) => {
      if (get().auth?.phase === 'cancelling') set({ auth: { ...auth, text: String(e) } })
    })
  },
  oauthReady(opened) {
    const auth = get().auth
    if (!opened && auth?.phase === 'waiting') {
      set({ auth: { ...auth, text: 'Браузер не открылся. Скопируйте ссылку и откройте её на этом компьютере.' } })
    }
  },
  async copyLink() {
    const auth = get().auth
    if (auth?.phase !== 'waiting') return
    try {
      await call('copy_oauth_link')
      if (get().auth === auth) {
        set({ auth: { ...auth, text: 'Ссылка скопирована. Откройте её в браузере на этом компьютере.' } })
      }
    } catch (e) {
      if (get().auth === auth) set({ auth: { ...auth, text: String(e) } })
    }
  },
  async reopen() {
    const auth = get().auth
    if (auth?.phase !== 'waiting') return
    try {
      await call('reopen_oauth')
      if (get().auth === auth) set({ auth: { ...auth, text: undefined } })
    } catch (e) {
      if (get().auth === auth) set({ auth: { ...auth, text: String(e) } })
    }
  },
  async login(id) {
    if (get().busy) return
    set({ busy: true, auth: { id, phase: 'waiting' } })
    try {
      const email = await call<string>(id ? 'accounts_relogin' : 'accounts_add_oauth', { id })
      set({ busy: false, auth: { id, phase: 'success', text: email } })
      void get().load()
    } catch (e) {
      set({
        busy: false,
        auth:
          get().auth?.phase === 'cancelling' ? undefined : { id, phase: 'error', text: String(e) },
      })
    }
  },
}))
