# KairoX OPC UA connector

Records data from PLCs, DCS and gateways into [KairoX Historian](https://github.com/KairoX-DB/KairoX)
over OPC UA. It runs as one container next to your plant and has its own web page.

![Picking variables on the connector's page](docs/images/pick.jpg)

- **Works like UaExpert.** Type an address or search for servers, choose the
  security, check and trust the certificate, and tick variables or whole folders.
- **Names itself.** Metric names come from the server's own folders, so a DCS
  with thousands of tags needs no list typed by hand.
- **Live view.** Watch and chart any tag before you record it.
- **Speed groups.** 1 second for what is critical, a minute for what is slow.
- **Alarms too.** Every step of an alarm is saved: raised, acknowledged by whom, cleared.
- **Unchanged is not missing.** A steady value is stored again every 10 minutes, and
  a lost connection leaves a mark, so gaps are visible.
- **Nothing lost when KairoX is away.** Readings wait on disk and are sent later.
- **Read only.** It never writes to your plant.

## Install

You need a Linux server with Docker that reaches the PLC or DCS. It works without internet.

1. Download the zip for your server from
   [Releases](https://github.com/KairoX-DB/OPCUA-Connector/releases) and unpack it.
2. Run `sudo ./install.sh` inside the folder.
3. Open the address it prints and type the setup code.

The [guide](docs/guide.md) shows every step.

## How big a server?

Measured with every variable changing every second, over an encrypted connection:

| Variables | CPU (of one core) | Memory | To KairoX |
|---|---|---|---|
| 1,000 | 1% | 70 MB | 0.02 MB/s |
| 10,000 | 7% | 85 MB | 0.25 MB/s |
| 50,000 | 38% | 320 MB | 1.3 MB/s |

Real plants need less, because only changes are stored. [How it was measured](docs/guide.md#how-big-a-server).

## Develop

Rust and Node 24.

```sh
cd ui && npm ci && npm run build && cd ..   # the page, which is built into the program
cargo run                                   # https://localhost:8085, data in ./data
cargo test
```

`cd ui && npm run dev` serves the page with live reload against a running connector. For a
PLC to test with: `docker run --rm --network host mcr.microsoft.com/iotedge/opc-plc --pn=50000 --aa`. Add `--alm` for
alarms; `scripts/alarm-test.py` tests recording them.

Apache-2.0
