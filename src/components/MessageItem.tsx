import { memo } from 'react'
import { Box } from 'lucide-react'
import { modelName } from './ModelPicker'
import { useSettings } from '../stores/settingsStore'
import { ToolCard } from './ToolCard'
import { Markdown } from '../lib/markdown'
import type { Message } from '../lib/types'
export const MessageItem = memo(function MessageItem({ message: m }: { message: Message }) {
  const display = useSettings((s) => s.models.find((item) => item.id === m.model)?.name)
  if (m.role === 'user')
    return <div className="user">{m.parts.map((p) => ('text' in p ? p.text : '')).join('')}</div>
  return (
    <article>
      <div className="author" title={m.model ?? undefined}>
        <Box />
        {m.model ? (display ?? modelName(m.model)) : 'OpenAI · модель не сохранена'}
      </div>
      {m.parts.map((p, i) => {
        switch (p.type) {
          case 'reasoning':
            return (
              <details key={i} className="thinking">
                <summary>Размышления</summary>
                {p.text}
              </details>
            )
          case 'text':
            return <Markdown key={i} text={p.text} />
          case 'error':
            return (
              <p key={i} className="failed">
                {p.text}
              </p>
            )
          case 'tool_call':
            return <ToolCard key={i} tool={p} />
        }
      })}
    </article>
  )
})
