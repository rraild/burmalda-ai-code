import {
  Bot,
  Plug,
  ChevronRight,
  FileText,
  FolderTree,
  LoaderCircle,
  Search,
  Terminal,
  FilePenLine,
  Globe,
  ListTodo,
  MessageCircleQuestion,
} from 'lucide-react'
import { mcpRef } from '../lib/mcp'
import type { McpRef, Tool } from '../lib/types'
import { memo, useLayoutEffect, useRef } from 'react'
import { openLightbox } from './Lightbox'
const labels: Record<string, string> = {
  read_file: 'Чтение',
  write_file: 'Запись',
  edit_file: 'Правка',
  apply_patch: 'Патч',
  webfetch: 'Загрузка страницы',
  skill: 'Навык',
  todowrite: 'План: обновить',
  todoread: 'План: чтение',
  question: 'Вопрос пользователю',
  task: 'Дочерняя задача',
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
function toolLabel(name: string, ref?: McpRef): string {
  const mcp = mcpRef(name, ref)
  return mcp ? 'MCP · ' + mcp.server : (labels[name] ?? name)
}

function summary(t: Pick<Tool, 'name' | 'args' | 'mcp'>): string {
  const mcp = mcpRef(t.name, t.mcp)
  if (mcp) return mcp.tool
  const args = t.args ?? {}
  if (t.name === 'todowrite') return Array.isArray(args.todos) ? `задач: ${args.todos.length}` : '.'
  if (t.name === 'todoread') return 'текущий план'
  if (t.name === 'question') {
    if (!Array.isArray(args.questions)) return '.'
    const first = args.questions[0] as { question?: unknown } | undefined
    return String(first?.question ?? `вопросов: ${args.questions.length}`)
  }
  if (t.name === 'task') {
    const kind = args.subagent_type === 'explore' ? ' · только чтение' : ''
    return String(args.description ?? 'дочерний агент') + kind
  }
  return String(
    args.command ??
      args.url ??
      args.pattern ??
      args.path ??
      args.name ??
      (args.patch ? String(args.patch).split('\n')[0] : undefined) ??
      args.ref ??
      args.selector ??
      args.expression ??
      '.',
  )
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
    : t.name.startsWith('mcp__')
      ? Plug
      : t.name.startsWith('browser_')
        ? Globe
        : t.name === 'bash'
          ? Terminal
          : t.name === 'task'
            ? Bot
            : t.name === 'read_file'
              ? FileText
              : t.name === 'list_dir'
                ? FolderTree
                : t.name === 'edit_file' || t.name === 'write_file' || t.name === 'apply_patch'
                  ? FilePenLine
                  : t.name === 'todowrite' || t.name === 'todoread'
                    ? ListTodo
                    : t.name === 'question'
                      ? MessageCircleQuestion
                      : Search
  return (
    <details
      className={'tool ' + (t.isError ? 'failed' : '')}
      open={
        (t.running && (t.name === 'bash' || t.name === 'task')) || t.isError || !!t.images?.length
      }
    >
      <summary>
        <Symbol className={t.running ? 'animate-spin' : ''} />
        {toolLabel(t.name, t.mcp)}
        <code className="truncate">{summary(t)}</code>
        <ChevronRight className="ml-auto" />
      </summary>
      {t.name === 'bash' && <pre className="command">$ {String(t.args?.command ?? '')}</pre>}
      {t.name === 'task' && !!t.child?.length && (
        <div className="child-progress" aria-label="Ход дочерней задачи">
          {t.child.map((a, i) =>
            a.kind === 'tool' ? (
              <div key={i} className={'child-tool' + (a.isError ? ' failed' : '')}>
                <span className="child-tool-title">
                  {a.running && <LoaderCircle className="animate-spin" />}
                  {toolLabel(a.name, a.mcp)}
                </span>
                <code>{summary(a)}</code>
              </div>
            ) : (
              <p key={i} className={'child-' + a.kind}>
                {a.text}
              </p>
            ),
          )}
        </div>
      )}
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
