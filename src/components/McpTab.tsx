import { useEffect, useRef, useState } from 'react'
import { Pencil, Plus, Plug, RefreshCw, Trash2, X } from 'lucide-react'
import type { McpInput, McpServer, McpKeyValue } from '../lib/types'
import { useMcp } from '../stores/mcpStore'

const status = {
  ready: 'Подключён',
  connecting: 'Подключение…',
  error: 'Ошибка',
  disabled: 'Отключён',
}

const initial: McpInput = {
  name: '',
  enabled: true,
  transport: 'stdio',
  command: '',
  args: [],
  env: [],
  url: '',
  headers: [],
  disabledTools: [],
}

function SecretRows({
  http,
  pairs,
  change,
}: {
  http: boolean
  pairs: McpKeyValue[]
  change: (next: McpKeyValue[]) => void
}) {
  const title = http ? 'Заголовки' : 'Переменные окружения'
  const example = http ? 'Name: Value' : 'KEY=VALUE'
  const separator = http ? ':' : '='
  function update(i: number, patch: Partial<McpKeyValue>) {
    change(pairs.map((row, index) => (index === i ? { ...row, ...patch } : row)))
  }
  return (
    <fieldset className="mcp-pairs">
      <legend>
        {title} <small>({example}, по одной паре в строке)</small>
      </legend>
      {pairs.map((pair, i) => (
        <div className="mcp-pair" key={i}>
          <input
            aria-label={'Ключ ' + (i + 1)}
            placeholder={http ? 'Authorization' : 'API_KEY'}
            autoComplete="off"
            spellCheck={false}
            value={pair.key}
            onChange={(e) => update(i, { key: e.target.value })}
            onPaste={(e) => {
              const lines = e.clipboardData.getData('text').split(/\r?\n/).filter(Boolean)
              if (!lines.length || !lines.every((line) => line.includes(separator))) return
              e.preventDefault()
              const parsed = lines.map((line) => {
                const at = line.indexOf(separator)
                const value = line.slice(at + 1)
                return { key: line.slice(0, at).trim(), value: http ? value.trimStart() : value }
              })
              change([...pairs.slice(0, i), ...parsed, ...pairs.slice(i + 1)])
            }}
          />
          <span>{separator}</span>
          <input
            aria-label={'Значение ' + (i + 1)}
            type="password"
            autoComplete="new-password"
            placeholder="Значение"
            value={pair.value}
            onChange={(e) => update(i, { value: e.target.value })}
          />
          <button
            type="button"
            aria-label={'Удалить строку ' + (i + 1)}
            onClick={() => change(pairs.filter((_, n) => n !== i))}
          >
            <X />
          </button>
        </div>
      ))}
      <button type="button" onClick={() => change([...pairs, { key: '', value: '' }])}>
        <Plus />
        {http ? 'Добавить заголовок' : 'Добавить переменную'}
      </button>
    </fieldset>
  )
}

function Editor({ value, close }: { value: McpInput; close: () => void }) {
  const [form, set] = useState(value)
  const [args, setArgs] = useState(value.args.join('\n'))
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const http = form.transport === 'http'
  const save = useMcp((s) => s.save)
  function patch(data: Partial<McpInput>) {
    set((current) => ({ ...current, ...data }))
    setError('')
  }

  return (
    <form
      className="mcp-editor"
      onSubmit={async (e) => {
        e.preventDefault()
        if (busy) return
        setBusy(true)
        try {
          const { id, name, transport, command, env, url, headers, enabled } = form
          await save({
            id,
            name,
            enabled,
            disabledTools: form.disabledTools,
            transport,
            command: http ? '' : command,
            args: http ? [] : args.split('\n').filter((arg) => arg.trim().length > 0),
            env: http ? [] : env,
            url: http ? url : '',
            headers: http ? headers : [],
          })
          close()
        } catch (reason) {
          setError(reason instanceof Error ? reason.message : String(reason))
          setBusy(false)
        }
      }}
    >
      <h2>{form.id ? 'Изменить MCP-сервер' : 'Новый MCP-сервер'}</h2>
      <label>
        Название
        <input autoFocus value={form.name} onChange={(e) => patch({ name: e.target.value })} />
      </label>
      <label>
        Транспорт
        <select
          value={form.transport}
          onChange={(e) => patch({ transport: e.target.value as McpInput['transport'] })}
        >
          <option value="stdio">stdio — локальная команда</option>
          <option value="http">HTTP (Streamable HTTP / SSE)</option>
        </select>
      </label>
      {http ? (
        <label>
          URL
          <input
            placeholder="https://example.org/mcp"
            spellCheck={false}
            value={form.url}
            onChange={(e) => patch({ url: e.target.value })}
          />
        </label>
      ) : (
        <>
          <label>
            Команда
            <input
              placeholder="npx"
              spellCheck={false}
              value={form.command}
              onChange={(e) => patch({ command: e.target.value })}
            />
          </label>
          <label>
            Аргументы (по одному в строке)
            <textarea
              rows={3}
              spellCheck={false}
              placeholder={'-y\n@modelcontextprotocol/server-everything'}
              value={args}
              onChange={(e) => setArgs(e.target.value)}
            />
          </label>
        </>
      )}
      <SecretRows
        http={http}
        pairs={http ? form.headers : form.env}
        change={(pairs) => patch(http ? { headers: pairs } : { env: pairs })}
      />
      <label className="mcp-switch">
        <input
          type="checkbox"
          role="switch"
          checked={form.enabled}
          onChange={(e) => patch({ enabled: e.target.checked })}
        />
        Включён
      </label>
      <small>
        {http
          ? 'Сервер получит аргументы вызовов. Передавайте токены только через HTTPS.'
          : 'При включении команда запускается с вашими правами. Используйте только доверенные серверы.'}
      </small>
      {error && (
        <div role="alert" className="failed">
          {error}
        </div>
      )}
      <div className="mcp-line">
        <button className="primary" disabled={busy}>
          Сохранить
        </button>
        <button type="button" onClick={close} disabled={busy}>
          Отмена
        </button>
      </div>
    </form>
  )
}

function Server({ server: s, edit }: { server: McpServer; edit: () => void }) {
  const { remove, setEnabled, setToolEnabled, reconnect } = useMcp()
  const [confirm, ask] = useState(false)
  const [busy, setBusy] = useState(false)
  async function run(action: Promise<void>) {
    setBusy(true)
    try {
      await action
    } finally {
      setBusy(false)
    }
  }
  return (
    <article className="mcp-server">
      <div className="mcp-line">
        <strong>{s.name}</strong>
        <span className="mcp-status" data-status={s.status} role="status">
          {status[s.status]}
        </span>
        <label className="mcp-switch">
          <input
            type="checkbox"
            role="switch"
            checked={s.enabled}
            disabled={busy || !s.transport}
            onChange={(e) => void run(setEnabled(s.id, e.target.checked))}
          />
          Включён
        </label>
      </div>
      {s.transport && (
        <code>
          {s.transport === 'http'
            ? 'HTTP · ' + new URL(s.url).host
            : 'stdio · ' + [s.command, ...s.args].join(' ')}
        </code>
      )}
      {s.error && (
        <div role="alert" className="failed">
          {s.error}
        </div>
      )}
      {s.tools.length ? (
        <details>
          <summary>
            {s.toolsCount === s.tools.length
              ? `Инструментов: ${s.toolsCount}`
              : `Инструменты: ${s.toolsCount} из ${s.tools.length}`}
          </summary>
          {s.tools.map((tool) => {
            const enabled = !s.disabledTools.includes(tool.name)
            return (
              <div className="mcp-tool" key={tool.name} data-disabled={!enabled}>
                <div className="mcp-line">
                  <code>{tool.name}</code>
                  <label className="mcp-switch">
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label={`Доступен инструмент ${tool.name}`}
                      checked={enabled}
                      disabled={busy}
                      onChange={(e) => void run(setToolEnabled(s.id, tool.name, e.target.checked))}
                    />
                    Доступен
                  </label>
                </div>
                {tool.description && <small>{tool.description}</small>}
              </div>
            )
          })}
        </details>
      ) : (
        <small>Инструментов: 0</small>
      )}
      {s.log && (
        <details>
          <summary>Диагностика</summary>
          <pre>{s.log}</pre>
        </details>
      )}
      {confirm ? (
        <div className="mcp-line">
          <span>Удалить сервер «{s.name}»?</span>
          <button onClick={() => ask(false)}>Отмена</button>
          <button className="failed" disabled={busy} onClick={() => void run(remove(s.id))}>
            Удалить сервер
          </button>
        </div>
      ) : (
        <div className="mcp-line">
          <button
            disabled={busy || !s.transport || !s.enabled || s.status === 'connecting'}
            onClick={() => void run(reconnect(s.id))}
          >
            <RefreshCw />
            Переподключить
          </button>
          <button disabled={busy || !s.transport} onClick={edit}>
            <Pencil />
            Изменить
          </button>
          <button disabled={busy} onClick={() => ask(true)}>
            <Trash2 />
            Удалить
          </button>
        </div>
      )}
    </article>
  )
}

export function McpTab() {
  const { load, servers } = useMcp()
  const [editing, edit] = useState<McpInput>()
  const panel = useRef<HTMLDivElement>(null)
  useEffect(() => {
    void load()
  }, [load])
  useEffect(() => {
    panel.current?.parentElement?.scrollTo(0, 0)
  }, [editing])
  return (
    <div ref={panel} className="mcp-tab">
      {editing ? (
        <Editor value={editing} close={() => edit(undefined)} />
      ) : (
        <>
          <h2>MCP-серверы</h2>
          <p>
            Инструменты подключённых серверов доступны агенту во всех чатах. В режимах «Спрашивать
            разрешение» и «Одобрять за меня» вызовы требуют подтверждения. В «Полном доступе» агент
            вызывает их сразу. Секреты хранятся локально.
          </p>
          <button className="primary" onClick={() => edit(initial)}>
            <Plus />
            Добавить сервер
          </button>
          {!servers.length && (
            <div className="mcp-empty">
              <Plug />
              <strong>MCP-серверы не добавлены</strong>
              <small>Пример запуска через stdio</small>
              <code>npx -y @modelcontextprotocol/server-everything</code>
            </div>
          )}
          {servers.map((server) => (
            <Server key={server.id} server={server} edit={() => edit(server)} />
          ))}
        </>
      )}
    </div>
  )
}
