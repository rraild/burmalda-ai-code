import { memo, useEffect, useRef, useState } from 'react'
import {
  ArrowDown, ArrowUp, Check, ChevronDown, CloudUpload, FileCode2, GitBranch,
  GitCommitHorizontal, GitFork, LoaderCircle, Plus, RefreshCw, Sparkles, X,
} from 'lucide-react'
import type { GitChange, GitFile, GitStatus } from '../lib/types'
import { useGit } from '../stores/gitStore'
import { useSessions } from '../stores/sessionStore'
import './git.css'

const labels: Record<GitChange, string> = {
  '': '', modified: 'Изменён', deleted: 'Удалён', added: 'Добавлен',
  copied: 'Копия', renamed: 'Переименован', untracked: 'Новый', conflicted: 'Конфликт',
}

export function GitButton() {
  const sessionId = useSessions((s) => s.id)
  const workspaceId = useSessions((s) => s.workspace?.id)
  const status = useGit((s) => s.status)
  const bind = useGit((s) => s.bind)
  useEffect(() => bind(sessionId), [bind, sessionId, workspaceId])
  return (
    <button
      type="button" className="git-trigger" title="Открыть Git" aria-label="Открыть Git"
      aria-haspopup="dialog" disabled={!sessionId}
      onClick={() => useGit.getState().show(true)}
    >
      <GitBranch />
      <span className="truncate">{status?.branch || status?.head || 'Git'}</span>
    </button>
  )
}

function Branches({ status, busy }: { status: GitStatus; busy: boolean }) {
  const [name, setName] = useState('')
  const perform = useGit((s) => s.perform)
  return (
    <form className="git-branches" onSubmit={async (e) => {
      e.preventDefault()
      if (name.trim() && await perform('git_branch_create', { name })) setName('')
    }}>
      <label className="git-branch-select">
        <GitBranch />
        <select
          aria-label="Локальная ветка"
          value={status.branch ?? ''}
          disabled={busy || !status.branches.length}
          onChange={(e) => void perform('git_branch_switch', { name: e.target.value })}
        >
          {status.detached && <option value="" disabled>Отсоединённый HEAD</option>}
          {!status.hasCommits && <option value={status.branch ?? ''}>{status.branch}</option>}
          {status.branches.map((b) => <option key={b.name} value={b.name}>{b.name}</option>)}
        </select>
        <ChevronDown />
      </label>
      <div className="git-row">
        <input aria-label="Новая ветка" placeholder="Новая ветка" value={name}
          disabled={busy} onChange={(e) => setName(e.target.value)} />
        <button className="git-border" disabled={busy || !name.trim()}>
          <Plus />Создать ветку
        </button>
      </div>
    </form>
  )
}

type GroupProps = { files: GitFile[]; staged: boolean; busy: boolean }
function FileGroup({ files, staged, busy }: GroupProps) {
  const { perform, select, selected } = useGit()
  const action = staged ? 'git_unstage' : 'git_stage'
  return (
    <section className="git-group">
      <div className="git-row">
        <h3>{staged ? 'В индексе' : 'Изменения'} <span>{files.length}</span></h3>
        <button disabled={busy || !files.length} onClick={() => void perform(action, { paths: [] })}>
          {staged ? 'Убрать всё из индекса' : 'Подготовить все'}
        </button>
      </div>
      {!files.length && <small>{staged ? 'Нет подготовленных файлов' : 'Нет изменений'}</small>}
      {files.map((file) => {
        const { path, oldPath } = file
        const title = oldPath ? oldPath + ' → ' + path : path
        const kind = staged ? file.index : file.worktree
        const current = selected?.path === path && selected.staged === staged
        return (
          <div className="git-file" data-selected={current} key={path}>
            <input type="checkbox" checked={staged} disabled={busy}
              aria-label={(staged ? 'Убрать из индекса ' : 'Подготовить ') + path}
              onChange={() => void perform(action, { paths: [path] })} />
            <button title={title} aria-pressed={current} onClick={(event) => {
              void select({ path, staged })
              if (matchMedia('(max-width: 820px)').matches) {
                event.currentTarget.closest('.git-body')?.querySelector('.git-preview')?.scrollIntoView({ block: 'nearest' })
              }
            }}>
              <span dir="auto">{title}</span>
              <small data-kind={kind}>{labels[kind]}</small>
            </button>
          </div>
        )
      })}
    </section>
  )
}

function CommitForm({ status, staged, busy }: { status: GitStatus; staged: boolean; busy: boolean }) {
  const { draft, edit, suggest, perform, generating, operation } = useGit()
  const { branch, remote, upstream, detached, hasCommits } = status
  const reason = detached ? 'Сначала переключитесь на ветку' : !hasCommits ? 'Сначала создайте коммит'
    : !remote ? 'Настройте origin или upstream для отправки' : ''
  return (
    <section className="git-commit">
      <div className="git-row">
        <label htmlFor="git-draft">Сообщение коммита</label>
        <button disabled={!staged || busy} onClick={() => void suggest()}
          aria-label="Придумать сообщение" title="Придумать сообщение по подготовленному diff">
          {generating ? <LoaderCircle className="git-spin" /> : <Sparkles />}
          {generating ? 'Генерация…' : 'Придумать сообщение'}
        </button>
      </div>
      <textarea id="git-draft" rows={3} value={draft} placeholder="Что изменилось?"
        disabled={generating || operation === 'git_commit'}
        onChange={(e) => edit(e.target.value)} />
      <small>При генерации модель получит diff из индекса. Проверьте, что в нём нет секретов.</small>
      <div className="git-row git-submit">
        <button className="primary" disabled={busy || !draft.trim() || !staged}
          onClick={() => void perform('git_commit', { message: draft })}>
          {operation === 'git_commit' ? <LoaderCircle className="git-spin" /> : <GitCommitHorizontal />}
          Создать коммит
        </button>
        <button className="git-border" disabled={busy || !!reason}
          title={reason || ('Отправить ' + branch + ' → ' + (upstream || remote + '/' + branch))}
          onClick={() => void perform('git_push')}>
          <CloudUpload />{operation === 'git_push' ? 'Отправка…' : 'Отправить'}
        </button>
      </div>
    </section>
  )
}

// Merge adjacent lines of one kind to bound the number of DOM nodes in large additions.
const Patch = memo(function Patch({ text }: { text: string }) {
  const runs: { kind: string; first: number; last: number }[] = []
  const lines = text.split('\n')
  for (const [i, line] of lines.entries()) {
    const kind = /^(diff --|index |@@|--- |\+\+\+ |new file |deleted file |rename |similarity )/.test(line)
      ? 'meta' : line.startsWith('+') ? 'plus' : line.startsWith('-') ? 'minus' : 'context'
    const last = runs[runs.length - 1]
    if (last?.kind === kind) last.last = i
    else runs.push({ kind, first: i, last: i })
  }
  return (
    <pre className="git-code" dir="ltr" tabIndex={0}>
      {runs.map(({ kind, first, last }) => (
        <span key={first} className={'git-' + kind}>{lines.slice(first, last + 1).join('\n')}</span>
      ))}
    </pre>
  )
})

function DiffPane({ status }: { status: GitStatus }) {
  const { selected, select, diff, diffLoading, diffError } = useGit()
  const file = status.files.find((f) => f.path === selected?.path)
  return (
    <section className="git-preview" aria-label="Просмотр diff">
      {selected && file && (
        <div className="git-row git-preview-head">
          <FileCode2 />
          <span className="truncate" title={file.path}>{file.path}</span>
          {file.index && file.worktree ? (
            <div className="git-scope">
              {[true, false].map((staged) => (
                <button key={String(staged)} aria-pressed={selected.staged === staged}
                  onClick={() => void select({ path: file.path, staged })}>
                  {staged ? 'В индексе' : 'В работе'}
                </button>
              ))}
            </div>
          ) : <small>{selected.staged ? 'В индексе' : 'В работе'}</small>}
        </div>
      )}
      {diff?.truncated && <div className="git-cut">Diff обрезан</div>}
      {diffError ? <div role="alert" className="git-error">{diffError}</div>
        : diff?.text && !diff.binary ? <Patch key={JSON.stringify(selected)} text={diff.text} />
        : <div className="git-blank">
            <FileCode2 />
            {!selected ? 'Выберите файл, чтобы посмотреть diff' : diffLoading ? 'Загрузка diff…'
              : diff?.binary ? 'Двоичный файл' : 'Текстовых изменений нет'}
          </div>}
    </section>
  )
}

export function GitPanel() {
  const modal = useRef<HTMLDialogElement>(null)
  const { status, show, loading, operation, generating, error, refresh, sessionId, feedback } = useGit()
  const busy = loading || !!operation || generating
  useEffect(() => {
    const dialog = modal.current!
    dialog.showModal()
    return () => {
      dialog.close()
      document.querySelector<HTMLButtonElement>('.git-trigger')?.focus()
    }
  }, [])
  const staged = status?.files.filter((f) => f.index) ?? []
  return (
    <dialog ref={modal} className="git-dialog" aria-label="Git"
      onCancel={(e) => { e.preventDefault(); show(false) }}
      onClick={(e) => { if (e.target === modal.current) show(false) }}>
      <div className="git-panel">
        <div className="git-top git-row">
          <GitBranch />
          <h2 className="truncate" title={status?.root ?? ''}>
            {status?.detached ? 'Отсоединённый HEAD · ' + status.head : status?.branch || 'Git'}
          </h2>
          {status?.upstream && (
            <div className="git-tracking" title={status.upstream}>
              <span className="truncate">{status.upstream}</span>
              <ArrowUp />{status.ahead}<ArrowDown />{status.behind}
            </div>
          )}
          <button title="Обновить" aria-label="Обновить" disabled={busy || !sessionId}
            onClick={() => void refresh()}>
            <RefreshCw className={loading ? 'git-spin' : ''} /><span>Обновить</span>
          </button>
          <button className="icon" title="Закрыть" aria-label="Закрыть" onClick={() => show(false)}><X /></button>
        </div>
        {error ? <div className="git-error" role="alert">{error}</div>
          : feedback && <div className="git-success" role="status"><Check />{feedback}</div>}
        {status?.repo ? (
          <div className="git-body">
            <div className="git-sidebar">
              <Branches key={sessionId} status={status} busy={busy} />
              <div className="git-files">
                <FileGroup files={staged} staged busy={busy} />
                <FileGroup files={status.files.filter((f) => f.worktree)} staged={false} busy={busy} />
              </div>
              <CommitForm status={status} staged={!!staged.length} busy={busy} />
            </div>
            <DiffPane status={status} />
          </div>
        ) : <div className="git-blank">
          <GitFork />
          {loading ? 'Проверяю репозиторий…' : status ? 'Папка не является Git-репозиторием' : 'Статус Git недоступен'}
        </div>}
      </div>
    </dialog>
  )
}
