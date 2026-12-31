import { create } from 'zustand'
import { call } from '../lib/ipc'
import { notify } from './chatStore'
import type { Account } from '../lib/types'
interface Accounts {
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
  async login(id) {
    if (get().busy) return call('cancel_oauth').catch(notify)
    set({ busy: true })
    try {
      await call(id ? 'accounts_relogin' : 'accounts_add_oauth', { id })
      await get().load()
    } catch (e) {
      notify(e)
    } finally {
      set({ busy: false })
    }
  },
}))
