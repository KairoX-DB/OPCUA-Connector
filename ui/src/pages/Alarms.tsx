import { useQuery } from '@tanstack/react-query'
import { Link } from 'react-router'
import { api, type Connection, type OpenAlarm } from '../api.ts'
import { Empty, PageHeader, Problem, ServerSelect, WithServer } from '../components/ui.tsx'
import { alarmState, count } from '../format.ts'
import { useStatus } from '../hooks.ts'

export default function Alarms() {
  return (
    <WithServer title="Open alarms" help="alarms">
      {(s) => <List key={s.conn.id} conn={s.conn} pick={<ServerSelect {...s} />} />}
    </WithServer>
  )
}

function List({ conn, pick }: { conn: Connection; pick: React.ReactNode }) {
  const status = useStatus()
  const off = conn.alarms.record === 'off'
  const list = useQuery({ queryKey: ['alarms', conn.id], queryFn: () => api.alarms(conn.id), refetchInterval: 2000, enabled: !off })
  const st = status.data?.connections.find((c) => c.id === conn.id)
  const a = st?.alarms
  const d = list.data
  return (
    <>
      <PageHeader title="Open alarms" help="alarms" sub={!off && d && `${count(d.total)} on ${conn.name}, ${count(st?.alarms_received ?? 0)} steps and events received`}>
        {pick}
      </PageHeader>
      <section className="kx-panel kx-glass flex-fill">
        <Problem error={list.error} />
        {off && (
          <Empty title="Alarms of this server are not recorded">
            <div>
              Turn it on under <Link to={`/servers?id=${conn.id}`}>Servers</Link>, Edit, Alarms and events.
            </div>
          </Empty>
        )}
        {!off && a?.problem && <Problem>{a.problem}</Problem>}
        {!off && a?.state === 'waiting' && <Problem>Not connected to this server now. These alarms were open when it was last seen.</Problem>}
        {!off && a?.no_refresh && <Problem>This server can’t list its current alarms. Alarms that end while the connector is away stay open here and in KairoX.</Problem>}
        {!off && d?.total === 0 && <Empty title="No open alarms" />}
        {!off && !!d?.total && (
          <div className="kx-table-wrap">
            <table className="table op-table m-0">
              <thead>
                <tr>
                  <th style={{ width: 90 }}>Severity</th>
                  <th style={{ width: '24%' }}>Alarm</th>
                  <th>Message</th>
                  <th style={{ width: 230 }}>State</th>
                  <th style={{ width: 215 }}>Active since</th>
                </tr>
              </thead>
              <tbody>
                {d.alarms.map((x) => (
                  <Row key={`${x.alarm} ${x.branch}`} a={x} />
                ))}
              </tbody>
            </table>
          </div>
        )}
        {!!d && d.total > d.alarms.length && <div className="kx-sub">The {count(d.alarms.length)} most severe are shown.</div>}
      </section>
    </>
  )
}

function Row({ a }: { a: OpenAlarm }) {
  const time = (us: number | null) => (us ? new Date(us / 1000).toLocaleString() : 'not known')
  return (
    <tr>
      <td className="kx-num">{a.severity}</td>
      <td className="text-truncate" title={a.alarm}>
        <strong>{a.source}</strong>
        <div className="kx-sub text-truncate">{a.name || a.type}</div>
      </td>
      <td className="text-truncate" title={a.message}>
        {a.message}
      </td>
      <td>{alarmState(a.state)}</td>
      <td title={`Last step: ${time(a.time)}`}>{a.state.active === false ? 'not active' : time(a.active_since)}</td>
    </tr>
  )
}
