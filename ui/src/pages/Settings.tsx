import { IconCheck } from '@tabler/icons-react'
import { useMutation } from '@tanstack/react-query'
import { useState, type ReactNode } from 'react'
import { api, type Role, type Settings as S } from '../api.ts'
import { Help } from '../components/Help.tsx'
import { Field, PageHeader, Problem } from '../components/ui.tsx'
import type { HelpTopic } from '../help/topics.tsx'
import { useIsAdmin, useRefresh, useSettings } from '../hooks.ts'

export default function Settings() {
  const { data, error } = useSettings()
  const admin = useIsAdmin()
  return (
    <>
      <PageHeader title="Settings" sub={admin ? undefined : 'Your login can look but not change anything.'} />
      <Problem error={error} />
      {data && (
        <div className="kx-page-scroll">
          <div className="op-settings">
            <Kairox s={data} admin={admin} />
            <Names s={data} admin={admin} />
            {admin && <Password role="admin" />}
            {admin && <Password role="viewer" exists={data.viewer} />}
          </div>
        </div>
      )}
    </>
  )
}

/** One part with its own Save button. */
function Part({ title, help, save, action, ready = true, admin = true, children, extra }: { title: string; help: HelpTopic; save: () => Promise<unknown>; action: string; ready?: boolean; admin?: boolean; children: ReactNode; extra?: (run: (f: () => Promise<unknown>) => void) => ReactNode }) {
  const refresh = useRefresh()
  const go = useMutation({ mutationFn: (f: () => Promise<unknown>) => f(), onSuccess: refresh })
  return (
    <form
      className="kx-panel kx-glass"
      onSubmit={(e) => {
        e.preventDefault()
        go.mutate(save)
      }}
    >
      <div className="kx-help-label mb-0">
        <h2 className="kx-panel-title">{title}</h2>
        <Help topic={help} />
      </div>
      <fieldset disabled={!admin} className="d-flex flex-column gap-3">
        {children}
      </fieldset>
      <Problem error={go.error} />
      {admin && (
        <div className="d-flex align-items-center gap-2 mt-auto">
          <button type="submit" className="btn btn-primary" disabled={go.isPending || !ready}>
            {go.isPending ? 'Working…' : action}
          </button>
          {extra?.((f) => go.mutate(f))}
          {go.isSuccess && (
            <span className="op-state" role="status">
              <IconCheck size={16} color="var(--kx-ok)" /> Saved
            </span>
          )}
        </div>
      )}
    </form>
  )
}

function Kairox({ s, admin }: { s: S; admin: boolean }) {
  const [url, setUrl] = useState(s.kairox?.url ?? '')
  const [key, setKey] = useState('')
  const [ca, setCa] = useState(s.kairox?.ca_pem ?? '')
  return (
    <Part title="KairoX server" help="kairox" action="Test and save" admin={admin} ready={!!url.trim()} save={() => api.saveKairox({ url: url.trim(), key: key.trim(), ca_pem: ca.trim() || null }).then(() => setKey(''))}>
      <Field label="Address" id="kx-url">
        <input id="kx-url" className="form-control" placeholder="https://172.16.0.10:8080" value={url} onChange={(e) => setUrl(e.target.value)} />
      </Field>
      <Field label="API key" id="kx-key" hint={`The key must be allowed to write ${s.prefix}.*`}>
        <input id="kx-key" type="password" autoComplete="off" className="form-control" placeholder={s.kairox?.has_key ? 'saved, leave empty to keep it' : 'paste the key'} value={key} onChange={(e) => setKey(e.target.value)} />
      </Field>
      <Field label="Certificate of KairoX (PEM)" id="kx-ca" hint="Only if KairoX uses its own HTTPS certificate that no public authority signed.">
        <textarea id="kx-ca" className="form-control op-mono" rows={3} placeholder="-----BEGIN CERTIFICATE-----" value={ca} onChange={(e) => setCa(e.target.value)} />
      </Field>
    </Part>
  )
}

function Names({ s, admin }: { s: S; admin: boolean }) {
  const [name, setName] = useState(s.name)
  const [prefix, setPrefix] = useState(s.prefix)
  return (
    <Part title="Names" help="prefix" action="Save" admin={admin} ready={name !== s.name || prefix !== s.prefix} save={() => api.saveSettings(name, prefix)}>
      <Field label="Name of this connector" id="c-name" hint="A tag on its heartbeat, so you can tell several connectors apart.">
        <input id="c-name" className="form-control" value={name} onChange={(e) => setName(e.target.value)} />
      </Field>
      <Field label="Metric prefix" id="c-prefix" hint={<span className="op-mono">{prefix}.dcs1.Area1.FIC101.PV</span>}>
        <input id="c-prefix" className="form-control op-mono" value={prefix} onChange={(e) => setPrefix(e.target.value)} />
      </Field>
      {prefix !== s.prefix && <Problem>All metrics get the new prefix from now on. History stays under {s.prefix}, and the API key must allow the new one.</Problem>}
    </Part>
  )
}

function Password({ role, exists }: { role: Role; exists?: boolean }) {
  const admin = role === 'admin'
  const [current, setCurrent] = useState('')
  const [next, setNext] = useState('')
  const [again, setAgain] = useState('')
  const id = `p-${role}`
  const put = (pass: string) =>
    api.savePassword(role, current, pass).then(() => {
      setCurrent('')
      setNext('')
      setAgain('')
    })
  return (
    <Part
      title={admin ? 'Admin password' : 'View-only login'}
      help="passwords"
      action={admin ? 'Change password' : exists ? 'Change password' : 'Create login'}
      ready={!!current && !!next}
      save={async () => {
        if (next !== again) throw new Error('The two new passwords are not the same.')
        await put(next)
      }}
      extra={(run) =>
        !admin &&
        exists && (
          <button type="button" className="btn btn-outline-secondary" disabled={!current} title="Type your admin password first" onClick={() => run(() => put(''))}>
            Remove login
          </button>
        )
      }
    >
      {!admin && <div className="kx-sub">{exists ? 'People can sign in as View only with this password.' : 'Lets operators see values and settings without changing them.'}</div>}
      <Field label="Your admin password" id={`${id}-c`}>
        <input id={`${id}-c`} type="password" autoComplete="current-password" className="form-control" value={current} onChange={(e) => setCurrent(e.target.value)} />
      </Field>
      <div className="op-two">
        <Field label="New password" id={`${id}-n`}>
          <input id={`${id}-n`} type="password" autoComplete="new-password" className="form-control" value={next} onChange={(e) => setNext(e.target.value)} />
        </Field>
        <Field label="Again" id={`${id}-a`}>
          <input id={`${id}-a`} type="password" autoComplete="new-password" className="form-control" value={again} onChange={(e) => setAgain(e.target.value)} />
        </Field>
      </div>
    </Part>
  )
}
