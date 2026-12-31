import {
  ChevronRight,
  FileText,
  FolderTree,
  LoaderCircle,
  Search,
  Terminal,
  FilePenLine,
  Globe,
} from 'lucide-react'
import type { Tool } from '../lib/types'
import { memo, useLayoutEffect, useRef } from 'react'
import { openLightbox } from './Lightbox'
const labels: Record<string, string> = {
  read_file: 'Чтение',
  write_file: 'Запись',
  edit_file: 'Правка',
  apply_patch: 'Патч',
  webfetch: 'Загрузка страницы',
  skill: 'Навык',
  list_dir: 'Список файлов',
  bash: 'Терминал',
  grep: 'Поиск',
  glob: 'Поиск файлов',
  browser_open: 'Браузер: открыть',
  browser_snapshot: 'Браузер: снимок',
  browser_click: 'Браузер: клик',
  browser_type: 'Браузер: ввод',
  browser_key: 'Браузер: клавиша',
  browser_scroll: 'Браузер: прокрутка',
  browser_wait: 'Браузер: ожидание',
  browser_screenshot: 'Браузер: скриншот',
  browser_back: 'Браузер: назад',
  browser_close: 'Браузер: закрыть',
  browser_eval: 'Браузер: JavaScript',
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
    : t.name.startsWith('browser_')
      ? Globe
      : t.name === 'bash'
        ? Terminal
        : t.name === 'read_file'
          ? FileText
          : t.name === 'list_dir'
            ? FolderTree
            : t.name === 'edit_file' || t.name === 'write_file' || t.name === 'apply_patch'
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
          {String(
            t.args?.command ??
              t.args?.url ??
              t.args?.pattern ??
              t.args?.path ??
              t.args?.name ??
              (t.args?.patch ? String(t.args.patch).split('\n')[0] : undefined) ??
              t.args?.ref ??
              t.args?.selector ??
              t.args?.expression ??
              '.',
          )}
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
