import { create } from 'zustand'
import { call } from '../lib/ipc'
import type { McpImportResult, McpInput, McpServer } from '../lib/types'
import { notify } from './chatStore'

type McpState = {
  servers: McpServer[]
  load: () => Promise<void>
  importJson: (text: string) => Promise<McpImportResult>
  save: (input: McpInput) => Promise<void>
  remove: (id: string) => Promise<void>
  setEnabled: (id: string, enabled: boolean) => Promise<void>
  setToolEnabled: (id: string, tool: string, enabled: boolean) => Promise<void>
  reconnect: (id: string) => Promise<void>
}

let revision = 0

export const useMcp = create<McpState>((set, get) => {
  async function change(command: string, args: Record<string, unknown>) {
    try {
      await call(command, args)
      await get().load()
    } catch (e) {
      notify(e)
    }
  }

  return {
    servers: [],
    async load() {
      const current = ++revision
      try {
        const servers = await call<McpServer[]>('mcp_servers_list')
        if (revision === current) set({ servers })
      } catch (e) {
        if (revision === current) notify(e)
      }
    },
    async importJson(text) {
      const result = await call<McpImportResult>('mcp_import', { json: text })
      await get().load()
      return result
    },
    async save(input) {
      // Validation errors belong to the still-open editor.
      await call('mcp_server_save', { input })
      await get().load()
    },
    remove: (id) => change('mcp_server_delete', { id }),
    setEnabled: (id, enabled) => change('mcp_server_set_enabled', { id, enabled }),
    setToolEnabled: (id, tool, enabled) =>
      change('mcp_server_set_tool_enabled', { id, tool, enabled }),
    reconnect: (id) => change('mcp_server_reconnect', { id }),
  }
})
