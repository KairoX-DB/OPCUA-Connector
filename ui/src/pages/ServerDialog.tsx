import { IconSearch, IconShieldCheck, IconShieldOff } from '@tabler/icons-react'
import { useMutation } from '@tanstack/react-query'
import { useState } from 'react'
import { api, type Connection, type Discovered, type Endpoint, type Login } from '../api.ts'
import { Help } from '../components/Help.tsx'
import Select from '../components/Select.tsx'
import { CertDetails, Dialog, Field, Problem } from '../components/ui.tsx'
import { parseTags, tagText } from '../format.ts'
import { useRefresh, useSettings } from '../hooks.ts'

export const modeName = (m: string) => ({ None: 'Not protected', Sign: 'Sign', SignAndEncrypt: 'Sign and encrypt' })[m] ?? m
const LOGIN = { anonymous: 'Anonymous', user: 'User and password', certificate: 'Certificate' }

/** Strongest first: what this connector can use, not outdated, then the server's own order. */
const best = (all: Endpoint[]) =>
  [...all].sort((a, b) => Number(b.supported) - Number(a.supported) || Number(a.outdated) - Number(b.outdated) || rank(b) - rank(a) || b.level - a.level)
const rank = (e: Endpoint) => ['None', 'Sign', 'SignAndEncrypt'].indexOf(e.mode)

/** Add or change a server: address, then security, certificate and login, as in UaExpert. */
export default function ServerDialog({ conn, onClose, onSaved }: { conn: Connection | null; onClose: () => void; onSaved: (id: string) => void }) {
  const refresh = useRefresh()
  const settings = useSettings()
  const [url, setUrl] = useState(conn?.url ?? '')
  const [found, setFound] = useState<Discovered | null>(null)
  const [pick, setPick] = useState<{ policy: string; mode: string } | null>(null)
  const [login, setLogin] = useState<Login>(conn?.login ?? { kind: 'anonymous' })
  const [trust, setTrust] = useState(false)
  const [name, setName] = useState(conn?.name ?? '')
  const [pattern, setPattern] = useState(conn?.pattern ?? '{prefix}.{connection}.{path}')
  const [tags, setTags] = useState(tagText(conn?.tags ?? {}))
  const [alarms, setAlarms] = useState<Connection['alarms']>(conn?.alarms ?? { record: 'off', min_severity: 1 })

  const search = useMutation({ mutationFn: () => api.find(url) })
  const discover = useMutation({
    mutationFn: (u: string) => api.discover(u),
    onSuccess: (d) => {
      d.endpoints = best(d.endpoints)
      const old = d.endpoints.find((e) => e.policy === conn?.policy && e.mode === conn?.mode)
      const e = old ?? d.endpoints[0]
      setFound(d)
      setUrl(d.url)
      if (e) choose(e)
      setTrust(!!d.cert && d.cert.fingerprint === conn?.trusted)
    },
  })
  const choose = (e: Endpoint) => {
    setPick({ policy: e.policy, mode: e.mode })
    if (e.logins.length && !e.logins.includes(login.kind)) switchLogin(e.logins.includes('anonymous') ? 'anonymous' : e.logins[0])
  }
  const switchLogin = (kind: Login['kind']) =>
    setLogin(
      conn?.login.kind === kind
        ? conn.login
        : kind === 'user'
          ? { kind, username: '', password: '' }
          : kind === 'certificate'
            ? { kind, cert_pem: '', key_pem: '' }
            : { kind: 'anonymous' },
    )
  const ep = found?.endpoints.find((e) => e.policy === pick?.policy && e.mode === pick?.mode)
  const needsTrust = !!found?.cert && ep?.policy !== 'None'
  const save = useMutation({
    mutationFn: () => {
      const t = parseTags(tags)
      if (t.problem) throw new Error(t.problem)
      return api.saveConnection({
        ...(conn ? { ...conn } : {}),
        name: name.trim(),
        url,
        policy: pick!.policy,
        mode: pick!.mode,
        login,
        trusted: needsTrust ? found!.cert!.fingerprint : (conn?.trusted ?? null),
        pattern,
        tags: t.tags,
        alarms: { ...alarms, min_severity: alarms.min_severity || 1 },
      })
    },
    onSuccess: (r) => {
      refresh()
      onSaved(r.id)
    },
  })
  const keeps = !!conn && conn.login.kind === login.kind
  const ready = !!ep && ep.supported && (!needsTrust || trust) && !!name.trim()
  const example = pattern
    .replace('{prefix}', settings.data?.prefix ?? 'opcua')
    .replace('{connection}', name.trim() || 'dcs1')
    .replace('{path}', 'Area1.FIC101.PV')
    .replace('{name}', 'PV')

  return (
    <Dialog
      wide
      title={conn ? `Change ${conn.name}` : 'Add an OPC UA server'}
      onClose={onClose}
      foot={
        <>
          <button type="button" className="btn btn-outline-secondary" onClick={onClose}>
            Cancel
          </button>
          {found && (
            <button type="button" className="btn btn-primary" disabled={!ready || save.isPending} onClick={() => save.mutate()}>
              {save.isPending ? 'Saving…' : conn ? 'Save' : 'Add server'}
            </button>
          )}
        </>
      }
    >
      <form
        onSubmit={(e) => {
          e.preventDefault()
          discover.mutate(url)
        }}
      >
        <Field label="Address" help="address" id="op-url">
          <div className="d-flex gap-2">
            <input id="op-url" className="form-control" placeholder="opc.tcp://192.168.1.20:4840" value={url} onChange={(e) => setUrl(e.target.value)} />
            <button type="button" className="btn btn-outline-secondary" disabled={!url.trim() || search.isPending} onClick={() => search.mutate()}>
              <IconSearch size={17} /> {search.isPending ? 'Looking…' : 'Find servers'}
            </button>
            <button type="submit" className="btn btn-primary" disabled={!url.trim() || discover.isPending}>
              {discover.isPending ? 'Asking the server…' : 'Continue'}
            </button>
          </div>
        </Field>
      </form>
      <Problem error={search.error ?? discover.error} />
      {search.data && !found && (
        <div className="op-list">
          {search.data.length === 0 && <div className="kx-sub">No OPC UA server answered there. Check the address, or type the port as well.</div>}
          {search.data.map((s) => (
            <button key={s.url} type="button" className="op-choice" onClick={() => discover.mutate(s.url)}>
              <strong>{s.name}</strong>
              <span className="kx-sub">{s.url}</span>
            </button>
          ))}
        </div>
      )}
      {found && (
        <>
          <Field label={`Security offered by ${found.server || 'this server'}`} help="security">
            <div className="op-list" role="radiogroup" aria-label="Security">
              {found.endpoints.map((e) => {
                const on = e === ep
                return (
                  <button
                    key={`${e.policy}/${e.mode}`}
                    type="button"
                    role="radio"
                    aria-checked={on}
                    disabled={!e.supported}
                    className={`op-choice row${on ? ' on' : ''}`}
                    onClick={() => choose(e)}
                  >
                    {e.policy === 'None' ? <IconShieldOff size={18} /> : <IconShieldCheck size={18} />}
                    <strong>{modeName(e.mode)}</strong>
                    <span className="kx-sub me-auto">{e.policy === 'None' ? '' : e.policy}</span>
                    {!e.supported && <span className="kx-badge">not supported</span>}
                    {e.outdated && <span className="kx-badge">outdated</span>}
                    {e === found.endpoints[0] && e.supported && <span className="kx-badge">strongest</span>}
                  </button>
                )
              })}
            </div>
          </Field>
          {ep?.policy === 'None' && <Problem>Nothing protects this connection. Use it only for a test on a closed network.</Problem>}
          {needsTrust && found.cert && (
            <div className="op-trust">
              <div className="kx-help-label">
                <strong>Certificate of the server</strong>
                <Help topic="certificate" />
              </div>
              <CertDetails cert={found.cert} />
              <label className="form-check m-0">
                <input type="checkbox" className="form-check-input" checked={trust} onChange={(e) => setTrust(e.target.checked)} />
                <span className="form-check-label">I trust this certificate</span>
              </label>
            </div>
          )}
          <div className="op-two">
            <Field label="Login" help="login">
              <Select aria-label="Login" value={login.kind} onChange={(e) => switchLogin(e.target.value as Login['kind'])}>
                {(ep?.logins ?? []).map((k) => (
                  <option key={k} value={k}>
                    {LOGIN[k]}
                  </option>
                ))}
              </Select>
            </Field>
            <Field label="Short name" help="connName" id="op-name">
              <input id="op-name" className="form-control" placeholder="dcs1" value={name} onChange={(e) => setName(e.target.value)} />
            </Field>
            {login.kind === 'user' && (
              <>
                <Field label="User" id="op-user">
                  <input id="op-user" className="form-control" autoComplete="off" value={login.username} onChange={(e) => setLogin({ ...login, username: e.target.value })} />
                </Field>
                <Field label="Password" id="op-pass">
                  <input
                    id="op-pass"
                    type="password"
                    className="form-control"
                    autoComplete="new-password"
                    placeholder={keeps ? 'unchanged' : ''}
                    value={login.password}
                    onChange={(e) => setLogin({ ...login, password: e.target.value })}
                  />
                </Field>
              </>
            )}
            {login.kind === 'certificate' && (
              <>
                <Field label="User certificate (PEM)" id="op-cert">
                  <textarea id="op-cert" className="form-control op-mono" rows={3} placeholder={keeps ? 'unchanged' : '-----BEGIN CERTIFICATE-----'} value={login.cert_pem} onChange={(e) => setLogin({ ...login, cert_pem: e.target.value })} />
                </Field>
                <Field label="Its private key (PEM)" id="op-key">
                  <textarea id="op-key" className="form-control op-mono" rows={3} placeholder={keeps ? 'unchanged' : '-----BEGIN PRIVATE KEY-----'} value={login.key_pem} onChange={(e) => setLogin({ ...login, key_pem: e.target.value })} />
                </Field>
              </>
            )}
          </div>
          {login.kind === 'user' && ep?.plain_password && <Problem>This server would get the password without encryption. Choose a protected connection if it offers one.</Problem>}
          <div className="op-two">
            <Field label="Name pattern" help="pattern" id="op-pattern" hint={<span className="op-mono">{example}</span>}>
              <input id="op-pattern" className="form-control op-mono" value={pattern} onChange={(e) => setPattern(e.target.value)} />
            </Field>
            <Field label="Tags on everything from here" help="tags" id="op-tags" hint="Optional">
              <input id="op-tags" className="form-control" placeholder="site=kolkata, area=boiler" value={tags} onChange={(e) => setTags(e.target.value)} />
            </Field>
            <Field label="Alarms and events" help="recordAlarms" id="op-alarms">
              <Select id="op-alarms" value={alarms.record} onChange={(e) => setAlarms({ ...alarms, record: e.target.value as Connection['alarms']['record'] })}>
                <option value="off">Don’t record</option>
                <option value="alarms">Record alarms</option>
                <option value="all">Record alarms and all other events</option>
              </Select>
            </Field>
            {alarms.record !== 'off' && (
              <Field label="Lowest severity" help="minSeverity" id="op-severity" hint="1 to 1000. 1 records all">
                <input
                  id="op-severity"
                  type="number"
                  min={1}
                  max={1000}
                  className="form-control"
                  value={alarms.min_severity || ''}
                  onChange={(e) => setAlarms({ ...alarms, min_severity: Math.round(Number(e.target.value)) })}
                />
              </Field>
            )}
          </div>
          <Problem error={save.error} />
        </>
      )}
    </Dialog>
  )
}
