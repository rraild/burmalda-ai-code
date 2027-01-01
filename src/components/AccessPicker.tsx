import { useOptionDrag } from './useOptionDrag'
import { mcpRef } from '../lib/mcp'
import { useLayoutEffect, useRef, useState } from 'react'
import { Shield, ShieldCheck, ShieldAlert, Check, ChevronDown } from 'lucide-react'
import type { Access, AgentEvent } from '../lib/types'
import { call } from '../lib/ipc'
import { useChat, notify } from '../stores/chatStore'
import {
  GlassDropdownMenu,
  GlassDropdownMenuContent,
  GlassDropdownMenuItem,
  GlassDropdownMenuTrigger,
} from './liquid-glass/glass-dropdown-menu'

const choices = {
  ask: {
    name: 'Спрашивать разрешение',
    brief: 'Спрашивать',
    icon: Shield,
    info: 'Запрашивать подтверждение перед каждым действием.',
  },
  auto: {
    name: 'Одобрять за меня',
    brief: 'Авто',
    icon: ShieldCheck,
    info: 'Разрешать обычную работу с файлами проекта и проверенные команды чтения.',
  },
  full: {
    name: 'Полный доступ',
    brief: 'Полный доступ',
    icon: ShieldAlert,
    info: 'Любые команды, сеть и файлы за пределами проекта без подтверждения.',
  },
}
export function AccessPicker({
  value,
  select,
  disabled,
  defaults,
}: {
  value: Access
  select: (a: Access) => void
  disabled?: boolean
  defaults?: boolean
}) {
  const { name, brief, icon: Icon } = choices[value]
  const drag = useOptionDrag('.access-item', disabled)
  const [warning, warn] = useState(false)
  return (
    <>
      <GlassDropdownMenu tempo="quick">
        <GlassDropdownMenuTrigger
          className="access-trigger"
          aria-label={'Доступ: ' + name}
          title={name}
          disabled={disabled}
        >
          <Icon className={value === 'full' ? 'warm' : ''} />
          <span className="access-label">{defaults ? name : brief}</span>
          <ChevronDown />
        </GlassDropdownMenuTrigger>
        <GlassDropdownMenuContent align="start" className="access-menu" {...drag}>
          {(Object.keys(choices) as Access[]).map((key) => {
            const { name, icon: Icon, info } = choices[key]
            return (
              <GlassDropdownMenuItem
                key={key}
                className="access-item"
                onSelect={() => {
                  if (key === 'full' && value !== 'full') warn(true)
                  else select(key)
                }}
              >
                <Icon className={key === 'full' ? 'warm' : ''} />
                <span className="access-copy">
                  <span>{name}</span>
                  <small>{info}</small>
                </span>
                {key === value && <Check className="ml-auto" />}
              </GlassDropdownMenuItem>
            )
          })}
        </GlassDropdownMenuContent>
      </GlassDropdownMenu>
      {warning && (
        <PermissionDialog title="Включить полный доступ?" cancel={() => warn(false)}>
          <p className="warm">
            {defaults ? 'Во всех новых чатах' : 'В этом чате'} с папкой агент сможет запускать любые
            команды, обращаться к сети и изменять или удалять файлы вне проекта без подтверждения.
          </p>
          <footer>
            <button onClick={() => warn(false)}>Отмена</button>
            <button
              className="primary"
              onClick={() => {
                warn(false)
                select('full')
              }}
            >
              Включить полный доступ
            </button>
          </footer>
        </PermissionDialog>
      )}
    </>
  )
}

function PermissionDialog({
  title,
  cancel,
  children,
}: {
  title: string
  cancel: () => void
  children: React.ReactNode
}) {
  const ref = useRef<HTMLDialogElement>(null)
  useLayoutEffect(() => {
    const el = ref.current!
    el.showModal()
    return () => el.close()
  }, [])
  return (
    <dialog
      ref={ref}
      className="approval"
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault()
        e.stopPropagation()
        cancel()
      }}
    >
      <h3>
        <ShieldAlert className="warm" />
        {title}
      </h3>
      {children}
    </dialog>
  )
}
const toolTitles: Record<string, string> = {
  todowrite: 'обновить план',
  todoread: 'прочитать план',
  question: 'задать вопрос',
  task: 'запустить дочернюю задачу',
}
export function Approval({ event }: { event: AgentEvent }) {
  const [pending, set] = useState(false)
  const { sessionId, requestId, root, name, args } = event
  async function answer(decision: 'deny' | 'allow' | 'always') {
    if (pending) return
    set(true)
    try {
      await call('approve_command', { requestId, decision })
      const chat = useChat.getState()
      if (chat.chats[sessionId]?.approval?.requestId === requestId)
        chat.patch(sessionId, { approval: undefined })
    } catch (e) {
      notify(e)
      set(false)
    }
  }
  const browserDomain = name === 'browser_domain'
  const browserDownload = name === 'browser_download'
  const domain = typeof args?.domain === 'string' ? args.domain : ''
  const filename = typeof args?.filename === 'string' ? args.filename : ''
  const url = typeof args?.url === 'string' ? args.url : ''
  const mcp = mcpRef(name ?? '', event.mcp)
  const title = mcp
    ? `Разрешить вызов «${mcp.tool}» на MCP-сервере «${mcp.server}»?`
    : browserDomain
      ? `Открыть домен ${domain}?`
      : browserDownload
        ? `Скачать файл ${filename}?`
        : `Разрешить ${toolTitles[name ?? ''] ?? name}?`
  return (
    <PermissionDialog title={title} cancel={() => answer('deny')}>
      {mcp ? (
        <>
          <p className="warm">
            Вызов выполнит внешний MCP-сервер «{mcp.server}». Проверьте аргументы.
          </p>
          <pre dir="ltr">{JSON.stringify(args, null, 2)}</pre>
        </>
      ) : browserDomain ? (
        <>
          <p>
            Агент открывает сайт <code>{domain}</code> в браузере.
          </p>
          <p>
            Клики и ввод на этом сайте не требуют подтверждения. При переходе на другой домен
            приложение снова спросит разрешение.
          </p>
        </>
      ) : browserDownload ? (
        <>
          <p>
            Сайт <code>{domain}</code> предлагает скачать файл.
          </p>
          <pre dir="ltr">{filename + (url ? '\n' + url : '')}</pre>
          <p className="warm">
            Скачанные файлы могут быть небезопасны. Открывайте их, только если доверяете сайту.
          </p>
        </>
      ) : (
        <>
          <p>{root}</p>
          <pre dir="ltr">
            {name === 'bash'
              ? String(args?.command) +
                (args?.cwd ? '\n# cwd: ' + String(args.cwd) : '') +
                (args?.env ? '\n# env: ' + JSON.stringify(args.env) : '')
              : name === 'apply_patch'
                ? String(args?.patch)
                : name === 'webfetch'
                  ? String(args?.url)
                  : JSON.stringify(args, null, 2)}
          </pre>
          {name === 'bash' && (
            <p className="warm">
              Команда запускается с вашими правами и может обращаться к сети и другим папкам.
            </p>
          )}
          {name === 'webfetch' && (
            <p className="warm">
              Страница загружается по сети; её содержимое может быть небезопасным.
            </p>
          )}
        </>
      )}
      <p>
        {mcp
          ? '«Разрешить всегда» действует для тех же аргументов в этом чате до смены папки, режима, изменения настроек MCP, переподключения сервера или перезапуска приложения.'
          : browserDomain || browserDownload
            ? '«Разрешить всегда» действует для тех же аргументов в этом чате до смены папки, режима, изменения настроек MCP или перезапуска приложения.'
            : '«Разрешить всегда» запомнит это действие с теми же аргументами в этом чате до смены папки, режима, изменения настроек MCP или перезапуска.'}
      </p>
      <footer>
        <button disabled={pending} onClick={() => answer('deny')}>
          Отклонить
        </button>
        <button disabled={pending} onClick={() => answer('always')}>
          Разрешить всегда
        </button>
        <button disabled={pending} className="primary" onClick={() => answer('allow')}>
          Разрешить
        </button>
      </footer>
    </PermissionDialog>
  )
}
