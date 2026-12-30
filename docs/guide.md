# OPC UA connector guide

The connector reads values from OPC UA servers (PLCs, DCS, gateways such as Kepware) and
stores them in KairoX.

```
PLC / DCS  <--- OPC UA ---  connector  --- HTTP(S) --->  KairoX
                               |
                          its own page
```

It makes every connection itself. The only port it opens is the one of its page, 8085.

- [Install](#install)
- [Connect to KairoX](#connect-to-kairox)
- [Add an OPC UA server](#add-an-opc-ua-server)
- [Security and certificates](#security-and-certificates)
- [Pick what to record](#pick-what-to-record)
- [Metric names and tags](#metric-names-and-tags)
- [Alarms and events](#alarms-and-events)
- [Live view](#live-view)
- [Speed groups](#speed-groups)
- [Unchanged or missing](#unchanged-or-missing)
- [Change many variables at once](#change-many-variables-at-once)
- [Overview](#overview)
- [Logins for the page](#logins-for-the-page)
- [How big a server](#how-big-a-server)
- [Several connectors](#several-connectors)
- [Export and import settings](#export-and-import-settings)
- [Upgrade, back up, remove](#upgrade-back-up-remove)
- [When something does not work](#when-something-does-not-work)

## Install

You need a Linux server with Docker that can reach both the PLC and KairoX. It can be the
KairoX server, or one closer to the plant. Internet is not needed.

```sh
unzip kairox-opcua-*-linux-amd64.zip
cd kairox-opcua-*-linux-amd64
sudo ./install.sh
```

It asks for a data folder and a port, starts the connector and prints:

```
  Open        https://172.16.0.20:8085
  Setup code  K7QD-M2XA
```

Open that address. The browser warns about the certificate, because the connector made its
own; that is expected. The setup has four steps. In the first two, type the code and choose:

| Field | Example | What it is |
|---|---|---|
| Admin password | | For this page only, not your KairoX password |
| Name of this connector | `boiler-house` | Tells several connectors apart |
| Metric prefix | `acme.kolkata` | Goes in front of every metric name |

Decide the prefix now. You can change it later, but the history stays under the old one.

## Connect to KairoX

This is step 3 of the setup. Later it is under **Settings, KairoX server**. The connector lists
the KairoX servers it finds on the network.

1. Press **Connect** next to yours. The connector shows a code, such as `K7M-2QX`.
2. Press **Open KairoX** and sign in as an administrator. Under **Security, API keys** the
   connector is waiting with the same code.
3. Press **Accept**. The connector gets an API key that may only write `acme.kolkata.*`
   (your prefix, then `.*`) and the alarms of its servers, and starts sending.

If your KairoX works without logins, it is connected as soon as you press **Connect**.

**KairoX is not in the list?** The search stays inside one network and uses UDP port 8093.
From another network, type the address, for example `172.16.0.10:8080`.

**An older KairoX, or requests are turned off?** Choose **Paste an API key**. In KairoX, under
**Security, API keys**, create a key that may **write** `acme.kolkata.*`, and
`event:acme.kolkata.*` if you also record alarms. Copy it, paste it
with the address and press **Test and save**. Leave the key empty if your KairoX works
without logins.

**Is a certificate needed?** Only when KairoX uses HTTPS with a certificate it made itself.
**Find and connect** then shows its fingerprint and you press **Trust and connect**. Nothing
to paste.

The connector sends one reading as a test, so a wrong address or key shows at once.

If KairoX is away later, readings and alarms wait on the connector's disk, up to 10 GB
together, and are sent when it is back.

## Add an OPC UA server

![Security and certificate of a server](images/server.jpg)

1. In step 4 of the setup press **Add server**. Later, open **Servers, Add server**.
2. Type the address, such as `opc.tcp://192.168.1.20:4840`, and press **Continue**. If you
   know only the computer, type its name or IP and press **Find servers**.
3. Keep the security that is selected: it is the strongest the server offers.
4. Compare the certificate's thumbprint with the one on the server and tick
   **I trust this certificate**.
5. Choose the login. Use a user that may only read.
6. Give it a short name, such as `dcs1`. It becomes part of every metric name.

## Security and certificates

**The server's certificate.** The connector talks only to the certificate you trusted. If the
server shows another one, for example after it was installed again, recording stops and the
Servers page shows the new certificate for you to check.

**The connector's certificate.** Many servers want to trust the connector too. If the page
says *The server does not trust this connector yet*:

- accept it on the server, where it usually waits in a folder or list called *Rejected*, or
- press **This connector's certificate, Download** and add the file to the server's trusted
  clients.

**No protection.** *Not protected* sends everything readable over the network. Use it only for
a first test.

## Pick what to record

![Picking variables](images/pick.jpg)

Open **Pick variables**. Tick single variables, a folder, or everything on the server.

**A DCS has far more than you want.** Every loop comes with alarm limits, tuning and
descriptions. Fill in **Only these endings**, for example `PV, SP, OP`:

| On the server | Recorded? |
|---|---|
| `Area1/FIC101/PV` | yes |
| `Area1/FIC101/SP` | yes |
| `Area1/FIC101/HighAlarmLimit` | no |

Then choose the speed group and press **Record**. The names are shown before you do.

**When you come back**, each folder shows what is recorded in it:

| Folder | Meaning |
|---|---|
| Tick, *7 recorded* | everything in it is recorded |
| Dash, *2 recorded* | some of it is recorded; tick it to record the rest |
| Empty | nothing in it is recorded |

Click a recorded variable, such as `FIC101.PV`, to see its metric name, tags, speed group and
last stored value. **Change** and **Stop recording** are there too.

**New variables later.** The connector looks into ticked folders every 10 minutes, and each
time it connects. New variables wait under **Recorded** for your yes, or are recorded at once,
as you chose.

Numbers, true/false and text can be recorded. Lists and structures can't.

## Metric names and tags

Names are made from the folders on the server:

```
acme.kolkata . dcs1 . Area1.Unit2.FIC101.PV
prefix         name   folders
```

Spaces and special characters become `_`. If two variables would get the same name, the second
gets a short code at its end. A name never changes by itself, even if the server moves folders.

Every reading has the tag `node_id`, the variable's id on the server. Add your own tags, such as
`site=kolkata, area=boiler`:

| Where | Applies to |
|---|---|
| Servers, Edit | everything from that server |
| Pick variables, on a folder | everything in that folder, also variables added later |
| Recorded, pencil | one variable |

The closest one wins. **A new name or tag is used from then on.** Older readings keep theirs.

The name pattern of a server can be changed under **Servers, Edit**. `{prefix}.{path}` leaves
the server's short name out.

## Alarms and events

![Open alarms](images/alarms.jpg)

If your server reports alarms (OPC UA Alarms and Conditions), the connector can save every step of
them: raised, acknowledged, cleared and so on, with who did it. You don't pick alarms one by one.

1. In KairoX, install the **Events** add-on.
2. Open **Servers, Edit** and set **Alarms and events** to **Record alarms**.
3. Open **Alarms**. It lists what is open now: alarms that are active or not acknowledged.

![The two settings at the bottom of Servers, Edit](images/alarms-setting.jpg)

| Choice | What is saved |
|---|---|
| Don't record | Nothing. This is how every server starts |
| Record alarms | Alarms and all their steps |
| Record alarms and all other events | Also the rest, such as logins and setpoint changes, if the server sends them |

**Lowest severity** leaves out less urgent ones. OPC UA counts from 1 to 1000, and your control
system decides what the numbers mean. An alarm that is recorded once is followed until it ends.

**Example.** Tank 1 of `dcs1` gets too full:

| Time | Step in KairoX | Who |
|---|---|---|
| 08:00:12 | `raised`, severity 700, limit 80 | |
| 08:02:40 | `acknowledged`, "Valve opened" | asha |
| 08:10:05 | `cleared` | |

In KairoX these are in the stream `acme.kolkata.dcs1`, the prefix and the server's short name.

**The connector never acknowledges an alarm.** Operators do that on their usual screen, and the
connector saves that they did.

**When the connection was lost**, the connector asks the server for all its current alarms and
puts the list right:

| What happened meanwhile | What is saved |
|---|---|
| An alarm was raised and is still open | Its present state |
| An alarm was acknowledged | Its present state |
| An alarm ended | `lost`: it is no longer open, and nobody saw when it ended |
| An alarm came and went | Nothing. The server no longer knows about it |

The same goes for the time the connector itself was off. When only KairoX is away nothing is
missed: the steps wait on disk, up to 1 GB, and are sent later.

`scripts/alarm-test.py` in this repository tests all this against a simulated server.

## Live view

![Live view](images/live.jpg)

Shows current values straight from the server. Nothing is recorded by watching. Press
**Watch** to add variables, or the pulse icon beside a variable on **Pick variables**. Up to 200
at once.

*Device time* is when the PLC measured the value; *server time* is when the OPC UA server passed it on.
*Changes* shows how often the value moves, which helps to choose a speed group: a value that
changes every 40 seconds does not need the 1 second group.

Tick rows and choose a group to start recording them.

## Speed groups

| Group | Checked every | For example |
|---|---|---|
| Critical | 1 s | pressure, flow |
| Normal | 10 s | temperature |
| Slow | 1 min | tank level, running hours |

Change them or add your own on **Speed groups**. *Ignore changes below* leaves out noise: with 0.1,
a temperature that moves between 80.02 and 80.07 is not stored each time.

Some servers can't read as fast as you ask. The Servers page then says how fast they really are.

## Unchanged or missing

With **On change**, a value is stored only when it changes. So that you can always tell a steady
value from missing data, the connector follows the practice of plant historians:

| What happens | What is stored |
|---|---|
| The value stays the same | The same value again every 10 minutes (adjustable) |
| The value changes after a quiet time | The last unchanged moment, then the new value, so a chart shows a step and not a slope |
| The PLC or the network fails | The last value again, marked **bad**, at the moment it was last known |
| It works again | A new good value at once |
| The connector itself was off | On restart, the bad mark at the time it was last running |

So a longer silence than 10 minutes, or a bad mark, always means missing data.

The connector also stores `acme.kolkata.connector.heartbeat` every minute, which shows when it was
running.

**Every check** stores the value at each check, changed or not. It takes much more space.

## Change many variables at once

![Recorded variables](images/recorded.jpg)

On **Recorded**, search or filter, tick the box at the top, and press **All … that match** to go
beyond the page. **Change** sets the group, tags or names of all of them.

For anything bigger, use a file:

1. **Export CSV** and open it in Excel.
2. Change the `metric`, `group`, `enabled` or `tag:` columns. A new column `tag:area` adds the tag
   `area`.
3. **Import CSV**. It shows what will change before you press **Apply**.

```csv
node,metric,group,enabled,tag:area
ns=2;s=FIC101.PV,acme.kolkata.dcs1.Area1.FIC101.PV,critical,true,boiler
```

Variables that are not in the file stay as they are.

## Overview

![Overview](images/overview.jpg)

- **Readings per second** should follow the same line for received and stored.
- **Waiting on disk** grows only while KairoX can't be reached.
- **With a problem** lists the variables that give no value, each with the reason.

## Logins for the page

The admin can change everything. A **view-only** login, made under **Settings, Logins**, sees values and
settings. Five wrong passwords lock that computer out for 15 minutes.

Lost the admin password? On the connector's server:

```sh
sudo docker exec kairox-opcua kairox-opcua reset-password
```

**Your own certificate for the page:** put both files into the data folder, readable by user 10001, add
these lines to `/opt/kairox-opcua/.env`, and run `sudo /opt/kairox-opcua/install.sh` from the unpacked
zip again:

```
KAIROX_OPCUA_TLS_CERT=/data/page.crt
KAIROX_OPCUA_TLS_KEY=/data/page.key
```

## How big a server

Every variable changed every second and was stored every second, with random decimal numbers over
an encrypted connection (Basic256Sha256, Sign and encrypt). Nothing was lost.

| Variables | Stored per second | CPU (of one core) | Memory, highest | From the PLC | To KairoX | Disk writes |
|---|---|---|---|---|---|---|
| 1,000 | 1,000 | 1% | 70 MB | 0.03 MB/s | 0.02 MB/s | 0.1 MB/s |
| 10,000 | 10,000 | 7% | 85 MB | 0.34 MB/s | 0.25 MB/s | 1.1 MB/s |
| 50,000 | 50,000 | 38% | 320 MB | 1.9 MB/s | 1.3 MB/s | 5.4 MB/s |
| 2 connectors with 25,000 each | 50,000 | 19% each | 160 MB each | 0.9 MB/s each | 0.65 MB/s each | 2.7 MB/s each |

Measured for 40 seconds each on a 4-core cloud server that also ran the simulated PLC (opc-plc) and
KairoX. 2 cores and 1 GB of memory are plenty for most plants. The PLC or DCS is usually the
limit, not the connector: many allow only a few connections or a few thousand variables.

## Several connectors

Install one per plant area, close to its PLCs. Give each its own name. They can share a prefix if
their servers have different short names. A connector keeps recording to its disk while the
network to KairoX is down, which is a good reason to have one on each site.

## Export and import settings

Under **Settings, Backup**, **Export settings** downloads one file. Use it to keep a copy, or to
move everything to another connector.

| In the file | Not in the file |
|---|---|
| Name and metric prefix | The logins of this page |
| Speed groups | The KairoX API key |
| OPC UA servers, their tags and folders | Passwords and private keys for OPC UA servers |
| Recorded variables with metric name, tags and group | The connector's own certificate |

**To import**, choose the file. The page first shows what will change, for example
`dcs1: 1,204 variables, 12 new, 3 removed`. Nothing is saved until you press **Replace the
settings**. The file replaces what is here: servers and variables that are not in it are no
longer recorded. Readings already in KairoX stay.

**Example: move to a new computer**

1. On the old connector, export the settings, then stop it, so the same variables are not
   recorded twice.
2. Install the new connector and import the file.
3. Connect it to KairoX.
4. Type the password of each OPC UA server again under **Servers, Edit**, and start it. Servers
   that need a password are paused until then.
5. Accept the new connector's certificate on each OPC UA server.

Imported the wrong file? **Download the settings from before the last import** gives the old ones
back as a file.

To change only some variables, use the CSV file on **Recorded** instead.

## Upgrade, back up, remove

- **Upgrade:** unpack the new zip and run `sudo ./install.sh`. Settings, certificates and waiting
  readings stay.
- **Back up everything, with passwords:** copy the data folder, `/var/lib/kairox-opcua` unless you chose another. It holds
  passwords and keys, so keep the copy safe.
- **Remove:** `sudo /opt/kairox-opcua/install.sh --uninstall`. The data folder stays.

## When something does not work

| You see | Do this |
|---|---|
| The server does not trust this connector yet | Accept the connector's certificate on the server, see [Security and certificates](#security-and-certificates) |
| The server shows a different certificate | Ask whoever runs the server if it was changed, then trust the new one |
| Nothing answers at the address | Check the port and the firewall between the two servers. The usual port is 4840, Kepware uses 49320 |
| KairoX does not accept the API key | Make a new key in KairoX and paste it under **Settings, KairoX server** |
| The API key may not write these metrics | The key must allow writing your prefix, such as `acme.kolkata.*` |
| The API key may not write alarms | The key was made before alarms were recorded. Connect again under **Settings, KairoX server**, or let the key write `event:acme.kolkata.*` |
| KairoX can't save alarms now | Install or update the **Events** add-on in KairoX. The steps wait on disk until then |
| This KairoX can't take alarms yet | Upgrade KairoX |
| This server offers no alarms or events | It has only variables. Ask its supplier for "Alarms and Conditions" |
| The server has no value for it yet | The variable exists, but the PLC never wrote it |
| The clock of this server is ahead | Set the clock of the OPC UA server; readings are stored with its time |

Messages of the connector: `sudo docker logs kairox-opcua`
