import { IconArrowRight, IconCheck, IconPlus } from '@tabler/icons-react'
import { useState } from 'react'
import { Link, useNavigate, useSearchParams } from 'react-router'
import { PageHeader, Problem, Steps } from '../components/ui.tsx'
import { useSettings } from '../hooks.ts'
import ServerDialog from './ServerDialog.tsx'
import { Kairox } from './Settings.tsx'

/** Steps 3 and 4 of the first setup: KairoX, then the first OPC UA server. */
export default function Setup() {
  const { data, error } = useSettings()
  const [params, setParams] = useSearchParams()
  const navigate = useNavigate()
  const [adding, setAdding] = useState(false)
  const server = params.get('step') === 'server'
  if (!data) return <Problem error={error} />
  const servers = data.connections
  return (
    <>
      <PageHeader title="First setup" sub="You can leave this page and finish later." />
      <div className="kx-page-scroll">
        <div className="op-single mx-auto d-flex flex-column gap-3">
          <Steps at={server ? 3 : 2} />
          {!server && (
            <>
              <Kairox s={data} admin />
              <div className="d-flex justify-content-end">
                <button type="button" className={data.kairox ? 'btn btn-primary' : 'btn btn-outline-secondary'} onClick={() => setParams({ step: 'server' })}>
                  {data.kairox ? 'Next' : 'Do this later'} <IconArrowRight size={17} />
                </button>
              </div>
            </>
          )}
          {server && (
            <>
              <section className="kx-panel kx-glass" aria-labelledby="setup-server">
                <h2 id="setup-server" className="kx-panel-title">
                  Your first OPC UA server
                </h2>
                {servers.map((c) => (
                  <span key={c.id} className="op-state">
                    <IconCheck size={16} color="var(--kx-ok)" /> {c.name} <span className="op-mono">{c.url}</span>
                  </span>
                ))}
                {!servers.length && <div>Add a PLC, DCS or gateway. You need its address and, for most servers, a user that may read.</div>}
                <button type="button" className={`btn align-self-start ${servers.length ? 'btn-outline-secondary' : 'btn-primary'}`} onClick={() => setAdding(true)}>
                  <IconPlus size={18} /> {servers.length ? 'Add another' : 'Add server'}
                </button>
              </section>
              <div className="d-flex justify-content-between">
                <button type="button" className="btn btn-outline-secondary" onClick={() => setParams({})}>
                  Back
                </button>
                {servers.length ? (
                  <Link to="/pick" className="btn btn-primary">
                    Pick variables <IconArrowRight size={17} />
                  </Link>
                ) : (
                  <Link to="/" className="btn btn-outline-secondary">
                    Do this later
                  </Link>
                )}
              </div>
            </>
          )}
        </div>
      </div>
      {adding && <ServerDialog conn={null} onClose={() => setAdding(false)} onSaved={() => void navigate('/pick')} />}
    </>
  )
}
