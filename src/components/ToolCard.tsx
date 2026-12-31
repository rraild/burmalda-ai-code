import {
  ChevronRight,
  FileText,
  FolderTree,
  LoaderCircle,
  Search,
  Terminal,
  FilePenLine,
} from 'lucide-react'
import type { Tool } from '../lib/types'
import { memo, useLayoutEffect, useRef } from 'react'
import { openLightbox } from './Lightbox'
const labels: Record<string, string> = {
  read_file: 'Чтение',
  write_file: 'Запись',
  edit_file: 'Правка',
  list_dir: 'Список файлов',
  bash: 'Терминал',
  grep: 'Поиск',
  glob: 'Поиск файлов',
}
export const ToolCard = memo(function ToolCard({ tool: t }: { tool: Tool }) {
  const terminal = useRef<HTMLPreElement>(null),
    follow = useRef(true)
  useLayoutEffect(() => {
    const el = terminal.current
    if (el && t.name === 'bash' && follow.current) el.scrollTop = el.scrollHeight
  }, [t.output, t.name])
  const Symbol = t.running
    ? LoaderCircle
    : t.name === 'bash'
      ? Terminal
      : t.name === 'read_file'
        ? FileText
        : t.name === 'list_dir'
          ? FolderTree
          : t.name === 'edit_file' || t.name === 'write_file'
            ? FilePenLine
            : Search
  return (
    <details
      className={'tool ' + (t.isError ? 'failed' : '')}
      open={(t.running && t.name === 'bash') || t.isError || !!t.images?.length}
    >
      <summary>
        <Symbol className={t.running ? 'animate-spin' : ''} />
        {labels[t.name] ?? t.name}
        <code className="truncate">
          {String(t.args?.command ?? t.args?.pattern ?? t.args?.path ?? '.')}
        </code>
        <ChevronRight className="ml-auto" />
      </summary>
      {t.name === 'bash' && <pre className="command">$ {String(t.args?.command ?? '')}</pre>}
      <pre
        ref={terminal}
        onScroll={({ currentTarget: a }) => {
          follow.current = a.scrollHeight - a.scrollTop - a.clientHeight < 40
        }}
      >
        {t.output ?? 'Выполняется…'}
      </pre>
      {t.diff && (
        <pre>
          {t.diff.split('\n').map((s, i) => (
            <span
              key={i}
              className={s.startsWith('+') ? 'added' : s.startsWith('-') ? 'removed' : ''}
            >
              {s + '\n'}
            </span>
          ))}
        </pre>
      )}
      {!!t.images?.length && (
        <div className="tool-images">
          {t.images.map((img, i) => (
            <button
              key={i}
              type="button"
              className="att-thumb tool-shot"
              onClick={() =>
                openLightbox({
                  dataUrl: img.dataUrl,
                  name: img.name ?? 'Изображение',
                  mediaType: img.mediaType,
                })
              }
              aria-label={`Открыть изображение ${img.name ?? ''}`.trim()}
              title="Увеличить"
            >
              <img src={img.dataUrl} alt={img.name ?? 'Изображение'} draggable={false} />
            </button>
          ))}
        </div>
      )}
    </details>
  )
})
