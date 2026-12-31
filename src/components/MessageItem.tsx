import { memo } from 'react'
import { Box, FileText } from 'lucide-react'
import { modelName } from './ModelPicker'
import { useSettings } from '../stores/settingsStore'
import { ToolCard } from './ToolCard'
import { AttachmentThumb } from './AttachmentThumb'
import { partImageAttachment } from '../lib/attachments'
import { Markdown } from '../lib/markdown'
import type { FilePart, ImagePart, Message } from '../lib/types'
export const MessageItem = memo(function MessageItem({ message: m }: { message: Message }) {
  const display = useSettings((s) => s.models.find((item) => item.id === m.model)?.name)
  if (m.role === 'user') {
    const text = m.parts.map((p) => (p.type === 'text' ? p.text : '')).join('')
    const images = m.parts.filter((p): p is ImagePart => p.type === 'image')
    const files = m.parts.filter((p): p is FilePart => p.type === 'file')
    return (
      <div className="user">
        {text && <div className="user-text">{text}</div>}
        {images.length > 0 && (
          <div className="user-images">
            {images.map((p) => (
              <AttachmentThumb key={p.attachmentId} att={partImageAttachment(p)} />
            ))}
          </div>
        )}
        {files.length > 0 && (
          <ul className="user-files" aria-label="Файлы в контексте">
            {files.map((p) => (
              <li
                key={p.path}
                className="user-file"
                title={
                  p.truncated
                    ? `@${p.path} · показано начало файла`
                    : `@${p.path} · файл в контексте`
                }
              >
                <FileText aria-hidden />
                <span>@{p.path}</span>
                {p.truncated && <em>начало</em>}
              </li>
            ))}
          </ul>
        )}
      </div>
    )
  }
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
