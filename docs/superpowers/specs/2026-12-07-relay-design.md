# Reaching your Mayas through a relay — design

Date: 2026-12-07
Status: approved design, not built
Builds on: `2026-10-14-secure-protocol-design.md` (Noise end to end, "Ready
for a relay"), `2026-11-01-device-group-design.md` (one trusted group;
this is its step 2)

## Intent

The user keeps the main Maya at home and wants the phone and the laptop
to reach it while out: on mobile data, on a hotspot, on any Wi-Fi. A VPN
is not an option: Mullvad stays on on every device, and Android runs one
VPN at a time. Port forwarding at home is not wanted either.

So the main and the devices all dial **out** to a small relay in the
cloud, which joins their connections. The relay must be one that "only I
can access": it cannot read or forge anything (the Noise protocol already
runs end to end between two Mayas), and it lets in only devices of the
group it serves.

Other people clone this repository, so anyone must be able to host their
own relay from written instructions. The user chose AWS Lightsail.

Success: with Mullvad on and the phone on mobile data, the phone mirrors
the main's board, replies and approves as at home; the laptop, away from
home, is an assistant of the main as at home; a stranger cannot reach
the main through the relay or use the relay at all.

## Goals

- A `maya-relay` server, built and released from this repository, that
  serves several accounts, each with its own group.
- A main joins the relay once with an account login; from then on the
  group's devices use it with no typing on them.
- A device tries the LAN first and the relay second, on every connect.
- Removing a device from the group shuts it out of the relay too.
- Make main keeps working while away: the new main becomes reachable.
- `docs/relay.md` and `relay/deploy/install.sh` take someone from an AWS
  account to a working relay on Lightsail.

## Non-goals

- The laptop viewing and controlling the main's board (step 3 of the
  device group roadmap): its own design, after this one.
- Pairing a new device through the relay: pair on the LAN as today.
- A sign-up page or web admin on the relay.
- Any host other than Lightsail in the guide (the binary runs anywhere).

## Anti-goals

- **The relay never sees inside a connection.** It copies sealed frames.
  It holds each account's password hash and the group copy's public keys,
  with each member's name, hostname, last LAN address and last-seen time,
  and which key is the main;
  it sees the account password once, at Join, and never stores it. No
  Maya secret, and no account password, is kept on any Maya.
- **No shared secret on devices.** Devices get into the relay by proving
  their own key, never by a password copied to each of them.
- **A stranger gets nowhere.** Without a key in an account's group, a
  connection never reaches a main.

## Approaches

How a device's connection reaches the main through the relay:

1. **One spliced socket per connection (chosen).** The main holds a
   control socket to the relay; for each device the relay asks the main
   to open a data socket, then joins the two and copies messages. The
   main takes the data socket as an accepted connection, so `server.rs`,
   Noise, pairing checks and the group code stay as they are.
2. **Every device multiplexed over the main's one socket.** Fewer
   sockets, but `server.rs` would need a virtual-connection layer, and a
   stuck stream could stall the others.
3. **The relay as a Maya peer that re-encrypts.** Rejected: the relay
   could read and forge everything.

Who may use the relay:

- **The user chose accounts, each holding one group.** Several people can
  share one relay, each with their own login and group, and none can see
  another's traffic. Rejected: a relay password stored on every device
  (a shared secret, against the group's rule), and a relay open to anyone
  that leaves the main to turn strangers away.

Where to run it:

- **The user chose Lightsail, the smallest plan with public IPv4 (about
  $5 a month).** Rejected: API Gateway WebSocket with Lambda and DynamoDB
  (nearly free, but a 2-hour connection cap, a 10-minute idle cap and a
  128 KB message cap would leak into Maya); EC2 `t4g.nano` (dearer than
  Lightsail once the public IPv4 and disk are added); the $3.50 IPv6-only
  Lightsail plan (home networks and Mullvad would both need IPv6).

## Design

### 1. Accounts, and how the relay joins a group

**On the relay.** An account has a name, an argon2 password hash, the
account's copy of the group: `GroupCopy` (version, members' public keys
with each member's name, hostname, last LAN address and last-seen time,
tombstones) from `core/src/net/group.rs`, and the **main**: the key of
the Maya that is the main. No Maya secret. The relay sees
the account password once, in the `login` of a Join, and never stores it.

The operator manages accounts on the server:

```
maya-relay account add <name>       # asks for the password twice
maya-relay account password <name>
maya-relay account remove <name>
maya-relay account list
```

**Joining.** On the main, Settings › Devices shows a **Relay** row:
address (`relay.example.com`), account, password, **Join**. The main:

1. opens TLS to the relay;
2. sends `login` with the account and password;
3. proves its key with a Noise XN handshake against the relay (the relay
   learns the main's static key; TLS authenticates the relay);
4. sends its group copy. A Maya's copy leaves itself out
   (`NetworkConfig.assistants` is every member but itself), so the relay
   takes every copy with the sender's own key added as a member.

The relay checks the password, then stores the group under the account,
replacing any group it held, and records the joiner's key as the main.
It stores the group only if the account still has the password hash it
checked: an operator may change the password, or remove and add the
account again, while the login runs. Else the login is refused.
The password is not stored on the main.
Joining again (a new login after a reset) works the same way.

**Keeping it in step.** Every later connection proves a key the same way
and states its group version. The relay lets it in only if the key is a
live member of the account's group (not a tombstone). The main sends
`group` once on every new control socket, then whenever its version
changes; devices do not send it. (Equal versions can hold different
members: the relay may have taken a device's removal while the main
paired someone.) The relay applies the rules every Maya
applies: a copy from the main's control socket replaces its copy, and a
copy from any other member would contribute its removals only
(`group::merge_copy`), never the main's: only the main removes the main. A device removed on any Maya reaches the main
through the group sync, and the relay through the main: it is shut out
once the main sends the newer copy, and no member but the main can add
one. The relay's own removals stay on the main's copy, except for a key
the main paired again after the copy the relay last took from it (the
relay keeps that copy's version as `main_copy`; a new main starts
without one). So a device the main pairs again gets back in.

**Only the main.** Only the main's key may send `reachable` (so only it
holds a control socket and has its copy taken whole), `main` and
`forget`. Any other member is refused with "not the main". A stolen
phone can still remove members, as on any Maya, but it cannot drop the
group or take the main's place.

**Telling the devices.** `NetworkConfig` gains `relay: Option<RelayInfo
{ address, account }>`, and the group sync carries it (a new field on
`GroupCopy`, `serde(default)`). Setting or clearing it raises the group
version, so it reaches every device as any change does. Older Mayas
ignore the field and keep working on the LAN.

**Leaving.** **Stop using the relay** on the main sends `forget` (the
relay deletes the account's group and its main; the account and its
password stay) and clears `relay`, which reaches every device. The main
ends the connections that came through the relay itself, whether or not
the relay was told, and refuses a relayed socket still in its handshake
(each carries the relay generation it came under). Joining another relay
sends `forget` to the old one. The save that leaves a relay also puts it
in `network.relay_forget_pending`, before any call to it; it comes out
only once the relay is told. Until then it is asked again when the main
starts and at each relay action, but never while the group uses that
relay again: taking a group on it (from the main, or by Make main) drops
the debt in the same save. A Join of a relay the group does not use yet
puts that relay in the list before the Join goes out (no Join when that
cannot be saved): a reply lost after the relay stored the group still
leaves a record. The save that adopts the relay takes it out, and so does
a failure that proves the relay stored nothing (the group never left
whole, or a refusal other than "could not save"); any other failure keeps
it. **New key** sends `forget` with the old key to
each of those relays, then to each relay in `network.relay_main_held`,
then, on a main, to the group's relay; when one cannot be told, the key
stays. A main that stops being one while its group keeps a relay (Main
turned off, Make main, joining another main) puts that relay in
`relay_main_held` in the same save: the relay may still hold its key as
the main. It comes out when the relay takes the hand-over, when this Maya
is the main there again, or when New key has it forget (where "not the
main" counts too: the key holds no main's rights there). Nothing retries
it, since the group may still be in use there. A refusal with "not a member" counts as
forgotten. If New key then fails on this Maya, the relay is no longer
used here: at once in the running main, whether or not that can be saved,
and the error says when it could not be saved (a restart then tries the
relay again, which shows "Login no longer valid"). Join, Stop, New key and Make main run one at a time. Relays
are compared by account and canonical address (host in lower case, no
trailing dot, no `:443`), so joining `relay.example.com` again as
`Relay.example.com:443` is joining again, not a switch.

### 2. A connection through the relay

**The main stays reachable.** While a Maya is the main and its group has
a relay, it holds a **control socket**: TLS, prove its key, `reachable`.
The relay answers `reachable` with `ok {version}` before anything else.
The main shows **Connected**, and starts its backoff again, only on that
`ok`. A refusal ends the socket before that, so a refused main backs off.
The relay keeps one reachable Maya per key per account; a newer control
socket for the same key replaces the older.

**Make main.** Once the new main has taken the role, the old main sends
`main {key}` with the new main's key on a socket of its own. The relay
records that key as the main, answers `ok`, and closes the old main's
control socket. The new main opens its control socket; one it opens
before the hand-over lands is refused with "not the main", and it tries
again with its backoff. The hand-over is best effort: if the old main
cannot reach the relay, the promotion still stands, and the new main
shows "This Maya isn't the main on the relay. Join the relay again from
Settings → Devices." Joining again makes it the main. The Relay row
then shows the join form again, with **Join again** beside **Stop using
the relay**. The join tries the relay at once, not after the backoff.

**A device connects:**

1. **LAN first:** `main_host:port` as today, with a 3-second limit when a
   relay is set (today's limit otherwise). With a relay set, the Noise
   handshake runs inside the same 3 seconds: the main must prove its key
   on the LAN. Another device at the main's address (on another network)
   that fails or stalls the handshake sends the device to the relay.
   Without a relay, nothing changes: a wrong key still shows "The main
   Maya's key has changed."
2. **Then the relay:** TLS, prove its key, `connect <main_key>` with the
   main key it pinned.
3. The relay sends `incoming <id> <device key>` on that main's control
   socket (the key the device proved, so the main can cap per key). The
   main opens a **data socket**: TLS, prove its key, `accept <id>`. The
   relay joins the two and from then on copies each WebSocket message,
   unchanged, until either side closes; it closes the other side then.
4. Inside, the device and the main run the protocol 2 handshake and
   frames exactly as on the LAN. The main hands the data socket to the
   same code the LAN listener uses.

An `incoming` the main does not answer within 10 seconds is refused to
the device. Every reconnect starts at step 1, so a device back home
returns to the LAN on its next connect; nothing switches mid-connection.

**The main's per-address limits.** The server limits handshakes per IP
(`core/src/net/server.rs:540`). Through the relay every device arrives
from one address, so relay connections skip the per-address limits and
are capped per key instead; the relay has already checked the key.

**Keepalive.** The control socket pings every 30 s; the relay drops a
main silent for 90 s; the main reconnects with the client's backoff.
Every 30 s, whether or not a main is connected, the relay also reads its
accounts file again if it changed, so `maya-relay account remove` closes
all the account's sockets within 30 s.

**What the user sees:**

- On a device: "Connected to Mac via relay" (instead of "Connected to
  Mac").
- On the main's Relay row: **Connected**, **Can't reach
  relay.example.com**, or **Login no longer valid** (the account or its
  group is gone on the relay: join again). For
  **Login no longer valid** and for "not the main", the row shows the
  join form again (address and account filled in), with **Join again**
  beside **Stop using the relay**.
- On a device whose main is not on the relay: "Mac isn't connected to
  the relay right now." It keeps retrying with the existing backoff.

### 3. The relay server

**Crate `relay/`**, binary `maya-relay`, a workspace member. It uses
`core`'s `net::secure` to prove keys and `net::group` for the group, so
the two sides cannot disagree on either. Blocking threads with
`tungstenite`, like `core/src/net`: no async runtime.

**Where it listens.** Plain WebSocket on `127.0.0.1:4128` (`--listen` to
change). Caddy on the same machine holds ports 443 and 80, gets and
renews the certificate, and proxies WebSocket traffic to the relay. Only
Caddy faces the internet.

**The relay's messages,** before the splice: JSON text frames carrying
`relay: 1`:

| From | Message | Meaning |
|---|---|---|
| Maya | `login {account, password}` | Join only |
| Maya | `hello {account, version}` | Every other connection |
| both | Noise XN messages (binary) | Prove the Maya's key |
| Maya | `group {copy}` | A newer group copy |
| main | `reachable` | This socket is the control socket (answered with `ok`) |
| device | `connect {key}` | Join me to the Maya with this key |
| relay | `incoming {id, key}` | On the control socket |
| main | `accept {id}` | This socket is the data socket for `id` |
| main | `main {key}` | The main is now the member with this key |
| main | `forget` | Delete the account's group |
| relay | `ok {version}` / `refused {reason}` | The answer to each step (`version`: the relay's group version) |

After `accept`, the relay sends nothing of its own on either socket.

**Storage.** `/var/lib/maya-relay/accounts.json`, mode 0600, written to a
temporary file, synced, renamed, and then the directory synced (on Unix).
A change that cannot be saved is undone in memory too, so the relay never
acts on what is not on the disk. When only the directory sync fails, the
file has changed: the relay keeps the change in memory and acts on it, but
answers the request as not saved. The relay
and `maya-relay account` read, change and write the file under a lock
(`accounts.json.lock`), so neither writes over the other's change. Live
sockets are in memory only.

**Limits:**

- 10 s to finish `login`/`hello` and the key proof, with messages of at
  most `PRE_AUTH_FRAME` (64 KB) until then;
- after the key proof, messages up to `MAX_FRAME`, as Maya allows (only
  group members get this far);
- 32 sockets per account, 256 in all;
- 5 wrong passwords for an account, from any address, lock its `login`
  for 15 minutes. Devices never use the password, so the lockout cannot
  keep the user out of their Mayas.

**Logs** to stdout (journald): account, short key fingerprint, event,
reason for a refusal. Never message contents.

**Versions.** A Maya and a relay with different `relay:` versions refuse
each other: "Update the relay" or "Update Maya", never half-working.

### 4. What changes in Maya

**Core (`core/src/net`),** shared by the desktop app, the phone and the
CLI:

- `tungstenite::stream::MaybeTlsStream<TcpStream>` (plain TCP or TLS)
  replaces `TcpStream` under `WebSocket<…>` in `client.rs` and
  `server.rs`; a helper reaches the TCP socket underneath for the read
  and write timeouts the code relies on. TLS is `rustls` with the `ring`
  provider and the `webpki-roots` certificate list, both already in the
  tree through `ureq`. Not `rustls-platform-verifier`: on Android it needs
  JNI set-up the phone does not do, and a relay's certificate comes from
  Let's Encrypt, which `webpki-roots` trusts.
- `relay_link.rs`: Join, the control socket and its `incoming` →
  accepted connection, dialling through the relay, sending `group`.
- The server takes connections from the LAN listener and from the relay
  link; relay connections are marked (section 2's limits).
- The client tries the LAN, then the relay, and tells `ClientNotify`
  which path it used.
- `NetworkConfig.relay` and the `GroupCopy` field (section 1).

**Desktop, Settings › Devices:** on the main, the Relay row (form,
**Join**, status, **Stop using the relay**); on any other Maya, a
read-only row: "Through relay.example.com when away". Tauri commands
`network_relay_join` and `network_relay_forget`.

**Phone:** the read-only Relay row and "via relay" on the link line.

**CLI:** through core, no change of its own.

**Release:** a `feat`: bump the minor version from `main`'s at the time,
with a Release Notes section.

### 5. Deploying it, and the guide

**Release assets.** The Linux musl job that builds `maya-cli`
(`.github/workflows/build.yml:69`) also builds `maya-relay`; releases
carry `maya-relay-linux-x86_64` and `maya-relay-linux-aarch64`. Static
binaries: a 512 MB instance cannot compile the workspace.

**`relay/deploy/`:**

- `install.sh`: run as root on Ubuntu 24.04. Arguments: the address (or
  none, for `<public-ip>.sslip.io`) and an optional release version
  (default: the latest). Downloads the binary, creates the `maya-relay`
  system user and `/var/lib/maya-relay`, installs Caddy from Caddy's apt
  repository, writes the Caddyfile (only when there is none, it is the
  caddy package's own or the script's; else it prints the site to add)
  and the systemd unit, starts both.
  Running it again updates in place and keeps the accounts.
- `maya-relay.service` and `Caddyfile`, the templates it writes.

**`docs/relay.md`,** for someone new to Lightsail, each step with the
console clicks and the `aws lightsail` command:

1. Create an instance: Ubuntu 24.04, the plan with public IPv4, a region
   near you.
2. Attach a static IP (free while attached).
3. Open TCP 80 and 443 in the instance firewall (22 stays).
4. Optional: a DNS A record for your name at the static IP.
5. Browser SSH: download `install.sh` from the release, read it, run it.
6. `sudo maya-relay account add <name>`.
7. Maya: Settings › Devices › Relay › Join.

Then: updating, logs (`journalctl -u maya-relay`), cost, and deleting
everything. The README links to it.

## Error handling

- The relay is unreachable: devices stay on the LAN path's errors plus
  "Can't reach relay.example.com"; the main's Relay row says so and the
  control socket retries with backoff.
- Wrong password at Join: "The relay refused the login." After the
  lockout: "Too many wrong passwords; try again in 15 minutes."
- A key not in the account's group: refused with "This device isn't in
  the relay's group." On the main, Join again fixes a relay whose group
  is stale beyond repair.
- The certificate does not verify: refused, never bypassed; the message
  names the address.
- The relay restarts: every socket drops; mains and devices reconnect
  with their backoff; accounts and groups survive in the file.

## Testing

- **`relay` crate:** the account store (atomic write, argon2 check), the
  login lockout, the group rules (only a newer copy from a live member;
  a tombstoned key refused), and routing (connect → incoming → accept →
  copy) against an in-process relay on localhost.
- **Core, end to end:** an in-process relay, a main and a client whose
  LAN address is dead: the client falls back to the relay, Noise runs
  inside, a command goes and comes back. A removed member is refused;
  Make main hands the relay over and moves the control socket; the
  per-key cap holds.
- **Tamper:** a relay that flips one byte is caught by Noise
  (`core/src/net/tamper_tests.rs`).
- **TLS `Link`:** against a local rustls server with a test certificate.
- **`install.sh`:** in the Multipass VM (`scripts/linux-vm.sh`) up to the
  services running; the real certificate is a hand check.
- **Hand check (recorded in memory):** the user's Lightsail relay; the
  phone on mobile data with Mullvad on; the laptop on a hotspot; Make
  main while away; removing a device while away.

## Calls made (not discussed with the user)

- Accounts are created by the operator on the server; there is no
  sign-up.
- The LAN attempt has a 3-second limit when a relay is set.
- The relay's port (4128) and its limits (10 s, 32 and 256 sockets, 5
  wrong passwords for 15 minutes).
- `forget` deletes the account's group but keeps the account.
- The relay records the main's key: the joiner, then whoever the main
  hands over to with `main {key}`. Only the main may be reachable, have
  its group copy taken whole (removals only from the others, and never
  of the main), hand over or `forget`.
- TLS trusts `webpki-roots`, not the OS store (see section 4).
