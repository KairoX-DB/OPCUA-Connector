import { IconCheck } from '@tabler/icons-react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useState, type ReactNode } from 'react'
import { useSearchParams } from 'react-router'
import { api, type Role, type Settings as S } from '../api.ts'
import { Help } from '../components/Help.tsx'
import { Field, PageHeader, Problem } from '../components/ui.tsx'
import type { HelpTopic } from '../help/topics.tsx'
import { useIsAdmin, useRefresh, useSettings } from '../hooks.ts'
import Backup from './Backup.tsx'

const TABS = [
  { id: 'kairox', label: 'KairoX server' },
  { id: 'names', label: 'Names' },
  { id: 'logins', label: 'Logins', admin: true },
  { id: 'backup', label: 'Backup', admin: true },
]

export default function Settings() {
  const [params, setParams] = useSearchParams()
  const { data, error } = useSettings()
  const admin = useIsAdmin()
  const tabs = TABS.filter((t) => admin || !t.admin)
  const tab = tabs.find((t) => t.id === params.get('tab'))?.id ?? 'kairox'
  return (
    <>
      <PageHeader title="Settings" sub={admin ? undefined : 'Your login can look but not change anything.'} />
      <nav className="kx-seg big align-self-start" aria-label="Settings">
        {tabs.map((t) => (
          <button key={t.id} type="button" className={t.id === tab ? 'on' : ''} aria-current={t.id === tab ? 'page' : undefined} onClick={() => setParams({ tab: t.id })}>
            {t.label}
          </button>
        ))}
      </nav>
      <Problem error={error} />
      {data && (
        <div className="kx-page-scroll">
          <div className={tab === 'logins' || tab === 'backup' ? 'op-settings' : 'op-single'}>
            {tab === 'kairox' && <Kairox s={data} admin={admin} />}
            {tab === 'names' && <Names s={data} admin={admin} />}
            {tab === 'backup' && <Backup />}
            {tab === 'logins' && (
              <>
                <Password role="admin" />
                <Password role="viewer" exists={data.viewer} />
              </>
            )}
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

/** Where the readings go: found on the network, or an address with a pasted key. */
export function Kairox({ s, admin }: { s: S; admin: boolean }) {
  const [byKey, setByKey] = useState(!!s.kairox?.has_key)
  const tabs = admin && (
    <div className="kx-seg" role="group" aria-label="How to connect">
      <button type="button" className={byKey ? '' : 'on'} aria-pressed={!byKey} onClick={() => setByKey(false)}>
        Find and connect
      </button>
      <button type="button" className={byKey ? 'on' : ''} aria-pressed={byKey} onClick={() => setByKey(true)}>
        Paste an API key
      </button>
    </div>
  )
  return byKey || !admin ? <KairoxKey s={s} admin={admin} tabs={tabs} /> : <KairoxFind s={s} tabs={tabs} />
}

/** Find KairoX on the network and ask it for access. */
function KairoxFind({ s, tabs }: { s: S; tabs: ReactNode }) {
  const refresh = useRefresh()
  const client = useQueryClient()
  const [url, setUrl] = useState('')
  const found = useQuery({ queryKey: ['find-kairox'], queryFn: api.findKairox, staleTime: Infinity, refetchOnWindowFocus: false })
  const asked = useQuery({
    queryKey: ['asked-kairox'],
    queryFn: api.askedKairox,
    refetchInterval: (q) => (q.state.data?.state === 'waiting' ? 2000 : false),
  })
  const ask = useMutation({
    mutationFn: (a: { url: string; pem?: string }) => api.askKairox(a.url, a.pem ?? null),
    onSuccess: (a) => client.setQueryData(['asked-kairox'], a),
  })
  const stop = useMutation({ mutationFn: api.stopAsking, onSuccess: () => client.setQueryData(['asked-kairox'], null) })
  const a = asked.data
  const connected = a?.state === 'connected'
  useEffect(() => {
    if (connected) refresh()
  }, [connected, refresh])
  const connect = (u: string) => ask.mutate({ url: u })
  return (
    <section className="kx-panel kx-glass" aria-labelledby="kx-find-title">
      <div className="kx-help-label mb-0">
        <h2 id="kx-find-title" className="kx-panel-title">
          KairoX server
        </h2>
        <Help topic="kairoxFind" />
      </div>
      {tabs}
      {s.kairox && (
        <span className="op-state">
          <IconCheck size={16} color="var(--kx-ok)" /> Connected to <span className="op-mono">{s.kairox.url}</span>
        </span>
      )}
      {a?.state === 'waiting' && (
        <div className="op-trust" role="status">
          <div>
            Now accept this connector in KairoX, under <strong>Security, API keys</strong>. Check that it shows the same code:
          </div>
          <div className="op-code">{a.code}</div>
          <div className="d-flex gap-2">
            {a.web_ui && (
              <a className="btn btn-primary" href={`${a.url}/security/keys`} target="_blank" rel="noreferrer">
                Open KairoX
              </a>
            )}
            <button type="button" className="btn btn-outline-secondary" onClick={() => stop.mutate()}>
              Cancel
            </button>
          </div>
          <div className="kx-sub">Waiting for {a.url} until {new Date(a.expires_ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}. You can leave this page.</div>
        </div>
      )}
      {a?.state === 'certificate' && (
        <div className="op-trust">
          <div>
            {a.url} uses its own certificate. Compare the fingerprint with the one in KairoX, under <strong>Settings, HTTPS</strong>:
          </div>
          <div className="op-mono text-break">{a.fingerprint}</div>
          <div className="d-flex gap-2">
            <button type="button" className="btn btn-primary" disabled={ask.isPending} onClick={() => ask.mutate({ url: a.url, pem: a.pem })}>
              Trust and connect
            </button>
            <button type="button" className="btn btn-outline-secondary" onClick={() => stop.mutate()}>
              Cancel
            </button>
          </div>
        </div>
      )}
      <Problem error={ask.error}>{!ask.error && a?.state === 'failed' ? a.problem : undefined}</Problem>
      {a?.state !== 'waiting' && a?.state !== 'certificate' && (
        <>
          <div className="op-list" aria-busy={found.isFetching}>
            {found.data?.map((k) => (
              <div key={k.url} className="op-kairox">
                <div className="me-auto">
                  <strong>{k.name}</strong>
                  <div className="kx-sub">
                    {k.url} · KairoX {k.version}
                    {k.cluster && ` · cluster ${k.cluster}`}
                  </div>
                </div>
                {k.url === s.kairox?.url ? (
                  <span className="op-state">
                    <IconCheck size={16} color="var(--kx-ok)" /> Connected
                  </span>
                ) : (
                  <button type="button" className="btn btn-primary" aria-label={`Connect to ${k.name}`} disabled={ask.isPending} onClick={() => connect(k.url)}>
                    Connect
                  </button>
                )}
              </div>
            ))}
            {found.isFetching && <div className="kx-sub">Looking for KairoX on the network…</div>}
            {!found.isFetching && !found.data?.length && <div className="kx-sub">No KairoX found on this network. If it is on another network, type its address.</div>}
          </div>
          <Problem error={found.error} />
          <form
            onSubmit={(e) => {
              e.preventDefault()
              connect(url.trim())
            }}
          >
            <Field label="Or type the address" id="kx-ask">
              <div className="d-flex gap-2">
                <input id="kx-ask" className="form-control" placeholder="172.16.0.10:8080" value={url} onChange={(e) => setUrl(e.target.value)} />
                <button type="submit" className="btn btn-outline-secondary" disabled={!url.trim() || ask.isPending}>
                  {ask.isPending ? 'Asking…' : 'Connect'}
                </button>
              </div>
            </Field>
          </form>
          <button type="button" className="btn btn-link p-0 align-self-start" disabled={found.isFetching} onClick={() => void found.refetch()}>
            Search again
          </button>
        </>
      )}
    </section>
  )
}

function KairoxKey({ s, admin, tabs }: { s: S; admin: boolean; tabs: ReactNode }) {
  const [url, setUrl] = useState(s.kairox?.url ?? '')
  const [key, setKey] = useState('')
  const [ca, setCa] = useState(s.kairox?.ca_pem ?? '')
  const [showCa, setShowCa] = useState(!!s.kairox?.ca_pem)
  return (
    <Part title="KairoX server" help="kairox" action="Test and save" admin={admin} ready={!!url.trim()} save={() => api.saveKairox({ url: url.trim(), key: key.trim(), ca_pem: ca.trim() || null }).then(() => setKey(''))}>
      {tabs}
      <Field label="Address" id="kx-url">
        <input id="kx-url" className="form-control" placeholder="https://172.16.0.10:8080" value={url} onChange={(e) => setUrl(e.target.value)} />
      </Field>
      <Field label="API key" id="kx-key" hint={`Leave it empty if KairoX works without logins. Otherwise the key must be allowed to write ${s.prefix}.*`}>
        <input id="kx-key" type="password" autoComplete="off" className="form-control" placeholder={s.kairox?.has_key ? 'saved, leave empty to keep it' : 'paste the key'} value={key} onChange={(e) => setKey(e.target.value)} />
      </Field>
      {showCa ? (
        <Field label="Certificate of KairoX (PEM, optional)" id="kx-ca" hint="Only if KairoX uses HTTPS with its own certificate. Find and connect can fetch it for you.">
          <textarea id="kx-ca" className="form-control op-mono" rows={3} placeholder="-----BEGIN CERTIFICATE-----" value={ca} onChange={(e) => setCa(e.target.value)} />
        </Field>
      ) : (
        url.trim().toLowerCase().startsWith('https:') && (
          <button type="button" className="btn btn-link p-0 align-self-start" onClick={() => setShowCa(true)}>
            KairoX uses its own certificate
          </button>
        )
      )}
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
