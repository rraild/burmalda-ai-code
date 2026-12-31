import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import type { AgentEvent } from './types'

export const desktop = isTauri()
export function call<T = void>(name: string, args?: Record<string, unknown>): Promise<T> {
  if (!desktop)
    return Promise.reject('Откройте десктопное приложение Burmalda AI Code для доступа к проекту.')
  return invoke<T>(name, args)
}
export async function subscribe(event: (e: AgentEvent) => void, accounts: () => void) {
  const off = await Promise.all([
    listen<AgentEvent>('agent-event', (e) => event(e.payload)),
    listen('accounts-changed', accounts),
  ])
  return () => off.forEach((f) => f())
}
