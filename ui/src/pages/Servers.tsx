import { IconCertificate, IconDownload, IconPencil, IconPlayerPause, IconPlayerPlay, IconPlus, IconTrash } from '@tabler/icons-react'
import { useMutation, useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { Link, useSearchParams } from 'react-router'
import { api, type Connection, type ConnStatus, type Group } from '../api.ts'
import { Help } from '../components/Help.tsx'
import { CertDetails, Confirm, Dialog, Empty, PageHeader, Problem, StateBadge } from '../components/ui.tsx'
import { ago, count, speed, tagText } from '../format.ts'
import { useIsAdmin, useRefresh, useSettings, useStatus, useStored } from '../hooks.ts'
import ServerDialog, { modeName } from './ServerDialog.tsx'

export default function Servers() {
  const settings = useSettings()
  const status = useStatus()
  const admin = useIsAdmin()
  const [params, setParams] = useSearchParams()
  const [dialog, setDialog] = useState<Connection | 'new' | null>(null)
  const [own, setOwn] = useState(false)
  const all = settings.data?.connections ?? []
  const conn = all.find((c) => c.id === params.get('id')) ?? all[0]
  const stat = (id: string) => status.data?.connections.find((c) => c.id === id)
  return (
    <>
      <PageHeader title="OPC UA servers" help="servers">
        <button type="button" className="btn btn-outline-secondary" onClick={() => setOwn(true)}>
          <IconCertificate size={18} /> This connector’s certificate
        </button>
        {admin && (
          <button type="button" className="btn btn-primary" onClick={() => setDialog('new')}>
            <IconPlus size={18} /> Add server
          </button>
        )}
      </PageHeader>
      <Problem error={settings.error} />
      {settings.data && !conn && (
        <section className="kx-panel kx-glass flex-fill">
          <Empty title="No OPC UA server yet">
            <div>Add a PLC, DCS or gateway. You need its address and, for most servers, a user that may read.</div>
            {admin && (
              <button type="button" className="btn btn-primary" onClick={() => setDialog('new')}>
                <IconPlus size={18} /> Add server
              </button>
            )}
          </Empty>
        </section>
      )}
      {conn && (
        <div className="kx-asset-split">
          <section className="kx-panel kx-glass">
            <div className="op-scroll">
              {all.map((c) => (
                <button key={c.id} type="button" className={`op-server kx-chip${c.id === conn.id ? ' on' : ''}`} onClick={() => setParams({ id: c.id })}>
                  <div className="d-flex align-items-center gap-2">
                    <strong className="text-truncate me-auto">{c.name}</strong>
                    <StateBadge c={stat(c.id)} />
                  </div>
                  <div className="kx-sub text-truncate">{c.url}</div>
                </button>
              ))}
            </div>
          </section>
          <Details key={conn.id} conn={conn} stat={stat(conn.id)} groups={settings.data?.groups ?? []} admin={admin} onEdit={() => setDialog(conn)} />
        </div>
      )}
      {dialog && (
        <ServerDialog
          conn={dialog === 'new' ? null : dialog}
          onClose={() => setDialog(null)}
          onSaved={(id) => {
            setDialog(null)
            setParams({ id })
          }}
        />
      )}
      {own && <OwnCertificate onClose={() => setOwn(false)} />}
    </>
  )
}

function OwnCertificate({ onClose }: { onClose: () => void }) {
  const cert = useQuery({ queryKey: ['own-certificate'], queryFn: api.ownCertificate })
  return (
    <Dialog
      title={
        <span className="kx-help-label mb-0">
          This connector’s certificate <Help topic="ownCertificate" />
        </span>
      }
      onClose={onClose}
      foot={
        <a className="btn btn-primary" href="/api/own-certificate" download>
          <IconDownload size={18} /> Download
        </a>
      }
    >
      <p>If a server rejects the connector, add this certificate to the server’s trusted clients.</p>
      {cert.data && <CertDetails cert={cert.data} />}
      <Problem error={cert.error} />
    </Dialog>
  )
}

function Details({ conn, stat, groups, admin, onEdit }: { conn: Connection; stat?: ConnStatus; groups: Group[]; admin: boolean; onEdit: () => void }) {
  const refresh = useRefresh()
  const [, setServer] = useStored('kairox-opcua-server', '')
  const [removing, setRemoving] = useState(false)
  const act = useMutation({ mutationFn: (f: () => Promise<unknown>) => f(), onSettled: refresh })
  const remove = useMutation({
    mutationFn: () => api.removeConnection(conn.id),
    onSuccess: () => {
      setRemoving(false)
      refresh()
    },
  })
  const st = stat?.status
  const real = Object.entries(st?.real_speed_ms ?? {}).filter(([asked, got]) => got > Number(asked))
  const login = { anonymous: 'Anonymous', user: `User ${conn.login.kind === 'user' ? conn.login.username : ''}`, certificate: 'Certificate' }[conn.login.kind]
  return (
    <section className="kx-panel kx-glass">
      <div className="d-flex align-items-center gap-2 flex-wrap">
        <h2 className="kx-panel-title">{conn.name}</h2>
        <StateBadge c={stat} />
        <span className="me-auto" />
        {admin && (
          <>
            <button type="button" className="btn btn-outline-secondary btn-sm" disabled={act.isPending} onClick={() => act.mutate(() => api.setEnabled(conn.id, !conn.enabled))}>
              {conn.enabled ? <IconPlayerPause size={16} /> : <IconPlayerPlay size={16} />} {conn.enabled ? 'Pause' : 'Start'}
            </button>
            <button type="button" className="btn btn-outline-secondary btn-sm" onClick={onEdit}>
              <IconPencil size={16} /> Edit
            </button>
            <button type="button" className="btn btn-outline-secondary btn-sm" onClick={() => setRemoving(true)}>
              <IconTrash size={16} /> Remove
            </button>
          </>
        )}
      </div>
      <div className="op-scroll">
        <Problem error={act.error} />
        {st?.problem && <Problem>{st.problem}</Problem>}
        {st?.state === 'needs_trust' && st.cert && (
          <div className="op-trust">
            <div className="kx-help-label">
              <strong>Certificate the server shows now</strong>
              <Help topic="certificate" />
            </div>
            <CertDetails cert={st.cert} />
            {admin && (
              <button type="button" className="btn btn-primary align-self-start" disabled={act.isPending} onClick={() => act.mutate(() => api.trust(conn.id, st.cert!.fingerprint))}>
                Trust this certificate
              </button>
            )}
          </div>
        )}
        {stat && Math.abs(stat.clock_skew_ms) > 5000 && (
          <Problem>
            The clock of this server is {ago(Math.abs(stat.clock_skew_ms))} {stat.clock_skew_ms > 0 ? 'ahead of' : 'behind'} this connector. Readings are stored with the
            server’s time, so set its clock right.
          </Problem>
        )}
        {stat?.alarms?.problem && <Problem>Alarms: {stat.alarms.problem}</Problem>}
        {real.map(([asked, got]) => (
          <Problem key={asked}>
            This server reads no faster than {speed(got)}, so the group at {speed(Number(asked))} gets a value every {speed(got)}.
          </Problem>
        ))}
        <dl className="op-facts">
          <dt>Address</dt>
          <dd>{conn.url}</dd>
          <dt>Security</dt>
          <dd>{conn.policy === 'None' ? 'None, not protected' : `${modeName(conn.mode)}, ${conn.policy}`}</dd>
          <dt>Login</dt>
          <dd>{login}</dd>
          <dt>Recording</dt>
          <dd>
            <Link to="/recorded" onClick={() => setServer(conn.id)}>
              {count(stat?.recording ?? 0)} variables
            </Link>
            {!!stat?.problems && `, ${count(stat.problems)} with a problem`}
          </dd>
          <dt>Alarms</dt>
          <dd>
            {conn.alarms.record === 'off' ? (
              'Not recorded'
            ) : (
              <>
                <Link to="/alarms" onClick={() => setServer(conn.id)}>
                  {count(stat?.alarms?.open ?? 0)} open
                </Link>
                {conn.alarms.record === 'all' && ', other events are recorded too'}
                {conn.alarms.min_severity > 1 && `, from severity ${conn.alarms.min_severity}`}
              </>
            )}
          </dd>
          {st && (
            <>
              <dt>Since</dt>
              <dd>{new Date(st.since_ms).toLocaleString()}</dd>
            </>
          )}
          <dt>Names</dt>
          <dd className="op-mono">{conn.pattern}</dd>
          <dt>Tags</dt>
          <dd>{tagText(conn.tags) || 'only node_id'}</dd>
        </dl>
        <div className="kx-help-label">
          <strong>Watched folders</strong>
          <Help topic="watch" />
        </div>
        {conn.folders.length === 0 && <div className="kx-sub">No folder is watched for new variables.</div>}
        {conn.folders.map((f) => (
          <div key={f.node} className="op-folder kx-chip">
            <div className="flex-fill">
              <strong>{f.path.join(' / ') || 'Whole server'}</strong>
              <div className="kx-sub">
                {f.endings.length ? `Only ${f.endings.join(', ')}` : 'All variables'}, group {groups.find((g) => g.id === f.group)?.name ?? f.group},{' '}
                {f.auto_add ? 'new ones are recorded at once' : 'new ones wait for your yes'}
                {Object.keys(f.tags).length > 0 && `, tags ${tagText(f.tags)}`}
              </div>
            </div>
            {admin && (
              <button
                type="button"
                className="btn btn-outline-secondary btn-sm"
                title="What is recorded already stays recorded"
                onClick={() => act.mutate(() => api.removeFolder(conn.id, f.node))}
              >
                Stop watching
              </button>
            )}
          </div>
        ))}
      </div>
      {removing && (
        <Confirm title={`Remove ${conn.name}?`} action="Remove server" busy={remove.isPending} error={remove.error} onClose={() => setRemoving(false)} onYes={() => remove.mutate()}>
          <p>
            Recording of its {count(stat?.variables ?? 0)} variables stops, and the list is deleted here. Readings already in KairoX stay there. Export the list first if you may need
            it again.
          </p>
        </Confirm>
      )}
    </section>
  )
}
