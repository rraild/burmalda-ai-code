import type { McpRef } from './types'

export function mcpRef(name: string, ref?: McpRef): McpRef | undefined {
  if (!name.startsWith('mcp__')) return
  const [server, ...tool] = name.slice(5).split('__')
  return ref ?? { server, tool: tool.join('__') }
}
