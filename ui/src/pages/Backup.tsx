import { IconCheck, IconDownload } from '@tabler/icons-react'
import { useMutation } from '@tanstack/react-query'
import { useRef, useState } from 'react'
import { api, type Restored } from '../api.ts'
import { Help } from '../components/Help.tsx'
import { Problem } from '../components/ui.tsx'
import { count } from '../format.ts'
import { useRefresh, useSettings } from '../hooks.ts'

/** All settings as one file, and back. */
export default function Backup() {
  return (
    <>
      <section className="kx-panel kx-glass" aria-labelledby="backup-export">
        <div className="kx-help-label mb-0">
          <h2 id="backup-export" className="kx-panel-title">
            Export
          </h2>
          <Help topic="backup" />
        </div>
        <div>One file with the names, speed groups, OPC UA servers and all recorded variables with their metrics and tags.</div>
        <div className="kx-sub">Passwords, API keys and private keys are not in the file.</div>
        <a className="btn btn-primary align-self-start mt-auto" href="/api/backup" download="kairox-opcua-settings.json">
          <IconDownload size={17} /> Export settings
        </a>
      </section>
      <Import />
    </>
  )
}

function Import() {
  const refresh = useRefresh()
  const settings = useSettings()
  const input = useRef<HTMLInputElement>(null)
  const [text, setText] = useState('')
  const check = useMutation({ mutationFn: (file: string) => api.importSettings(file, false) })
  const apply = useMutation({
    mutationFn: () => api.importSettings(text, true),
    onSuccess: () => {
      refresh()
      reset()
    },
  })
  const reset = () => {
    check.reset()
    setText('')
    if (input.current) input.current.value = ''
  }
  const r = check.data
  return (
    <section className="kx-panel kx-glass" aria-labelledby="backup-import">
      <h2 id="backup-import" className="kx-panel-title">
        Import
      </h2>
      <div>Choose a settings file. You see what will change before anything is saved.</div>
      <input
        ref={input}
        type="file"
        accept=".json,application/json"
        className="form-control"
        aria-label="Settings file"
        onChange={async (e) => {
          const f = e.target.files?.[0]
          if (!f) return
          apply.reset()
          const t = await f.text()
          setText(t)
          check.mutate(t)
        }}
      />
      <Problem error={check.error ?? apply.error} />
      {r && (
        <>
          <Changes r={r} />
          <div className="d-flex gap-2">
            <button type="button" className="btn btn-outline-secondary" onClick={reset}>
              Cancel
            </button>
            <button type="button" className="btn btn-primary" disabled={apply.isPending} onClick={() => apply.mutate()}>
              {apply.isPending ? 'Saving…' : 'Replace the settings'}
            </button>
          </div>
        </>
      )}
      {apply.data && (
        <div role="status">
          <span className="op-state">
            <IconCheck size={16} color="var(--kx-ok)" /> The settings are imported.
          </span>
          <Needs list={apply.data.needs} title="Now type these again:" />
        </div>
      )}
      {!r && settings.data?.was_imported && (
        <a className="mt-auto" href="/api/backup/before" download="kairox-opcua-settings-before.json">
          Download the settings from before the last import
        </a>
      )}
    </section>
  )
}

const Needs = ({ list, title }: { list: string[]; title: string }) =>
  list.length > 0 && (
    <div className="mt-2">
      <strong>{title}</strong>
      <ul className="m-0">
        {list.map((n) => (
          <li key={n}>{n}</li>
        ))}
      </ul>
    </div>
  )

const WORD = { new: 'new', changed: 'changed', same: 'no change', removed: 'removed' }

function Changes({ r }: { r: Restored }) {
  const line = (what: string, [a, b]: [string, string]) =>
    a !== b && (
      <div>
        {what}: <span className="op-mono">{a}</span> becomes <span className="op-mono">{b}</span>
      </div>
    )
  return (
    <div className="kx-chip op-found">
      <div className="kx-sub">Exported {new Date(r.exported_ms).toLocaleString()}</div>
      {line('Name', r.name)}
      {line('Metric prefix', r.prefix)}
      {r.groups_changed && <div>The speed groups change.</div>}
      {r.servers.map((s) => (
        <div key={`${s.change}${s.name}`} title={s.url}>
          <strong>{s.name}</strong> <span className="kx-badge">{WORD[s.change]}</span>{' '}
          {[
            s.change !== 'removed' && `${count(s.variables)} variables`,
            s.change === 'changed' && s.added > 0 && `${count(s.added)} new`,
            s.changed > 0 && `${count(s.changed)} changed`,
            s.removed > 0 && `${count(s.removed)} no longer recorded`,
          ]
            .filter(Boolean)
            .join(', ')}
        </div>
      ))}
      <Needs list={r.needs} title="You will type these again:" />
    </div>
  )
}
