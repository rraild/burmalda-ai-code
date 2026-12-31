import { memo } from 'react'
import { ToolCard } from './ToolCard'
import { Markdown } from '../lib/markdown'
import type { Message } from '../lib/types'
export const MessageItem = memo(function MessageItem({ message: m }: { message: Message }) {
  if (m.role === 'user')
    return <div className="user">{m.parts.map((p) => ('text' in p ? p.text : '')).join('')}</div>
  return (
    <article>
      <div className="author">
        <img width={21} alt="" src="/brand.svg" />
        Burmalda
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
