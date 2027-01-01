import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { AgentEvent } from './types'

export const desktop = isTauri()
// A send or refresh immediately after changing effort must see the latest choice.
let pendingModel = Promise.resolve()
export function call<T = void>(name: string, args?: Record<string, unknown>): Promise<T> {
  if (!desktop)
    return Promise.reject('Откройте десктопное приложение Burmalda AI Code для доступа к проекту.')
  if (name === 'sessions_model') {
    const result = pendingModel.then(() => invoke<T>(name, args))
    pendingModel = result.then(() => {}, () => {})
    return result
  }
  if (name === 'sessions_list' || name === 'send_message' || name === 'git_suggest_message')
    return pendingModel.then(() => invoke<T>(name, args))
  return invoke<T>(name, args)
}
export async function subscribe(
  event: (e: AgentEvent) => void,
  accounts: () => void,
  limits: () => void,
  mcp: () => void,
  oauthReady: (opened: boolean) => void,
) {
  const off = await Promise.all([
    listen<AgentEvent>('agent-event', (e) => event(e.payload)),
    listen('accounts-changed', accounts),
    listen('limits-changed', limits),
    listen('mcp-changed', mcp),
    listen<boolean>('oauth-ready', ({ payload }) => oauthReady(payload)),
  ])
  return () => off.forEach((f) => f())
}
