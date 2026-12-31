import { create } from 'zustand'
import { call } from '../lib/ipc'
import { notify } from './chatStore'
import type { Account } from '../lib/types'
interface Accounts {
  auth?: { id?: string; phase: 'waiting' | 'success' | 'error' | 'cancelling'; text?: string }
  close: () => void
  reopen: () => Promise<void>
  accounts: Account[]
  busy: boolean
  load: () => Promise<void>
  login: (id?: string) => Promise<void>
}
export const useAccounts = create<Accounts>((set, get) => ({
  accounts: [],
  busy: false,
  async load() {
    try {
      set({ accounts: await call<Account[]>('accounts_list') })
    } catch (e) {
      notify(e)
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
