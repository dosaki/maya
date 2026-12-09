# Reach your Mayas away from home

On your home network, your devices find the main Maya by themselves. Away
from home, they cannot. A **relay** fixes this: a small server on the
internet that your main and your devices all connect out to, and that joins
their connections.

The relay is yours: you run it, on your own AWS Lightsail account, and
nobody else's Maya uses it. This guide takes you from an AWS account to a
working relay. You do not need to know Lightsail. It takes about 20
minutes.

What the relay can and cannot do:

- It **cannot read anything**. Your Mayas encrypt every message between
  themselves (Noise, end to end); the relay only copies sealed bytes. It
  keeps your account's password hash and a copy of your group: each
  Maya's public key, name, hostname, last address on your home network
  and when it was last seen, and which Maya is the main. It sees your account's password once, when
  your main joins, and does not keep it. It holds no private key, no
  session text and no password of any Maya.
- It **can drop or delay** traffic, or go down. Then your devices work on
  the home network as before and do not reach the main from away.

## Before you start

- An AWS account, and a way to sign in to the AWS console.
- A Maya that has relay support (the release that carries this guide, or a later one) on the main computer and on each device.
- Optional: the AWS command line (`aws`), signed in. Every step below shows
  the console clicks, and the same step as an `aws lightsail` command. Use
  whichever you like. The commands use the region `eu-west-2` and the
  names `maya-relay` and `maya-relay-ip`; change them as you wish.

### What it costs

The smallest Lightsail plan that has a public IPv4 address was about **5
US dollars a month** when this was written. (A cheaper IPv6-only plan
exists, but many home networks and VPNs cannot reach IPv6, so do not use
it.) The static IP is free while it is attached to the instance. Check
today's price before you start:

    aws lightsail get-bundles --region eu-west-2 \
      --query 'bundles[?contains(supportedPlatforms, `LINUX_UNIX`) && !contains(bundleId, `ipv6`)] | sort_by(@, &price)[:3].[bundleId, price, ramSizeInGb]' \
      --output table

The first row is the plan to use. Its `bundleId` goes into step 1 (the
console shows the same plans, with the price, in its plan list).

## Step 1. Create the instance

An instance is the server.

**Console:** open [lightsail.aws.amazon.com](https://lightsail.aws.amazon.com),
choose **Create instance**. Pick a region near you. Under **Pick your
instance image**, choose **Linux/Unix**, then **OS Only**, then **Ubuntu
24.04 LTS**. Under **Choose your instance plan**, choose the cheapest plan
that is not marked "IPv6 only". Name it `maya-relay` and choose **Create
instance**.

**Command line:**

    aws lightsail create-instances --region eu-west-2 \
      --instance-names maya-relay \
      --availability-zone eu-west-2a \
      --blueprint-id ubuntu_24_04 \
      --bundle-id <bundleId from the table above>

## Step 2. Attach a static IP

A new instance gets an address that changes when it stops and starts. A
static IP stays. It is free while it is attached.

**Console:** open the instance, choose the **Networking** tab, then
**Create static IP**, leave it on `maya-relay`, name it `maya-relay-ip`
and choose **Create**. Write down the address it shows.

**Command line:**

    aws lightsail allocate-static-ip --region eu-west-2 --static-ip-name maya-relay-ip
    aws lightsail attach-static-ip --region eu-west-2 --static-ip-name maya-relay-ip --instance-name maya-relay
    aws lightsail get-static-ip --region eu-west-2 --static-ip-name maya-relay-ip --query staticIp.ipAddress --output text

## Step 3. Open the web ports

The relay's HTTPS door is port 443, and the certificate needs port 80. Port
22 (SSH) is open already; leave it.

**Console:** on the **Networking** tab, under **IPv4 Firewall**, choose
**Add rule**: Application **HTTP**, then again **Add rule**: Application
**HTTPS**. Choose **Create** for each.

**Command line:**

    aws lightsail open-instance-public-ports --region eu-west-2 --instance-name maya-relay \
      --port-info fromPort=80,toPort=80,protocol=TCP
    aws lightsail open-instance-public-ports --region eu-west-2 --instance-name maya-relay \
      --port-info fromPort=443,toPort=443,protocol=TCP

## Step 4. Choose the relay's address

Your devices need a name for the relay, and the name needs an HTTPS
certificate. Choose one:

- **No domain (the easy way).** Use the static IP written with dashes and
  `.sslip.io`. For `203.0.113.10` that is `203-0-113-10.sslip.io`. It is a
  free service that points such a name at the address inside it. You can
  also give `install.sh` no address, and it builds this name from the
  server's own public address.
- **Your own domain.** At your domain's DNS provider, add an **A record**
  for a name such as `relay.example.com` that points at the static IP.
  Wait until it works (`nslookup relay.example.com` shows the static IP)
  before you go on.

Write down the address you chose.

## Step 5. Install the relay

**Console:** open the instance and choose **Connect using SSH**. A
terminal opens in your browser.

**Command line (instead):**

    aws lightsail get-instance-access-details --region eu-west-2 --instance-name maya-relay --protocol ssh

shows how to sign in from your own terminal. The browser terminal is
easier.

In that terminal, download the install script from the latest release and
**read it before you run it**. It runs as root and installs software:

    curl -fsSLO https://github.com/dosaki/maya/releases/latest/download/maya-relay-install.sh
    less maya-relay-install.sh

(Press `q` to leave `less`.) Then run it with your address:

    sudo sh maya-relay-install.sh relay.example.com

With the sslip.io name, either give it, or give none:

    sudo sh maya-relay-install.sh 203-0-113-10.sslip.io
    sudo sh maya-relay-install.sh

The script installs the relay and [Caddy](https://caddyserver.com) (which
gets the HTTPS certificate by itself and passes connections to the relay),
creates a `maya-relay` system user and starts both. Its last lines say what
to do next. To install a given release, add `--version X.Y.Z`.

On a server that already runs Caddy for other sites, the script leaves
your `/etc/caddy/Caddyfile` as it is. It prints the relay's site block
instead: add it to the file, then run `sudo systemctl reload caddy`. The
script writes the Caddyfile itself only when there is none, when it is
the one Caddy comes with, or when the script wrote it before.

## Step 6. Create your account

Still in the browser terminal:

    sudo -u maya-relay maya-relay account add <name>

It asks for a password twice. Use 12 characters or more. The account is
your login to the relay; Maya asks for it once, in step 7. Other commands:

    sudo -u maya-relay maya-relay account list
    sudo -u maya-relay maya-relay account password <name>
    sudo -u maya-relay maya-relay account remove <name>

(Run them as `maya-relay` with `sudo -u`, so that the file stays readable
to the relay.) After five wrong passwords an account is locked for 15
minutes; `account password` gives it a new password and unlocks it at
once. Other people can share your relay: give each their own
account. Each account has its own group, and nobody sees another's
devices or traffic.

## Step 7. Join the relay from Maya

On the **main** Maya, on your home network: open **Settings › Devices**.
In the **Relay** row, enter the address from step 4, the account name and
the password from step 6, and choose **Join**.

Maya does not keep the password. From then on the main stays connected to
the relay, and your devices learn the relay's address on their own. In
Settings › Devices, a device now shows "Through relay.example.com when
away", and on a device, the link line reads "Connected to \<main's name\>
via relay" when it is not at home. Each time, a device tries the home
network first and the relay second. At home, the main must prove who it
is within 3 seconds. If another device answers at the main's address
(on another network, say), Maya uses the relay instead.

The main's Relay row says **Connected** only once the relay accepts it
as the main.

## Things to know

- **Pair new devices at home.** Pairing a new device still happens on the
  local network, as before. Once paired, it works through the relay.
- **Removing a device** in Settings › Devices shuts it out of the relay too.
- **Only the main runs the relay.** The relay knows which Maya is the
  main: the one that joined. Only the main adds devices on the relay,
  stays reachable through it, hands the main role on, or stops using it.
  Your other devices can remove devices there, but never the main. A
  stolen phone cannot drop your group from the relay.
- **New key** on the main first tells the relay to drop the group, so the
  old key gets in there no more. If the relay cannot be reached, the key
  stays as it was: try again, or stop using the relay first. Then join the
  relay again with the new key. If New key fails on this Maya after the
  relay dropped the group, Maya stops using the relay and says so: join it
  again once the problem is fixed. If Maya cannot save even that, it
  stops using the relay until it restarts, and the error says so. A Maya that was the relay's main and
  stopped (Main turned off, or Make main before the relay heard of it)
  also tells that relay to drop its old key first, and New key waits until
  that relay can be told.
- **Stop using the relay** ends the connections that came through it at
  once, even when the relay cannot be told. Joining another relay asks the
  old one to forget the group too. A relay that cannot be told is asked
  again when the main starts and at the next relay action, and New key
  waits until that relay can be told.
- **Make main** works away from home too. The old main tells the relay
  which Maya is the main now, and the new main connects to the relay by
  itself. If the old main could not reach the relay then, the new main
  says "This Maya isn't the main on the relay." Join the relay again from
  the new main's Settings › Devices: the Relay row shows the address and
  account, so type the password and choose **Join again**.
- **Login no longer valid.** If the account was removed, or its group is
  gone from the relay, the main's Relay row says "Login no longer valid".
  Choose **Join again** there, with the account's password. You do not
  need to stop using the relay first.
- **Idle connections.** A stranger who finds your relay can open many idle
  connections and slow down logins: the relay lets 64 connections be in
  the middle of logging in at once. If logins stall, restart it:
  `sudo systemctl restart maya-relay`. After too many wrong passwords, an
  account is locked for a while.
- If the relay is down, Maya says it "can't reach" it, and tries again by
  itself.

## Updating

Run the install script again, from the newest release:

    curl -fsSLO https://github.com/dosaki/maya/releases/latest/download/maya-relay-install.sh
    sudo sh maya-relay-install.sh relay.example.com

It replaces the program and its settings and restarts the relay. Your
accounts stay. Use the same address as before. To keep the relay at the
same version as your Mayas, add `--version X.Y.Z` (the Mayas' version).

## Logs

    sudo journalctl -u maya-relay -f      # the relay, live (Ctrl+C to stop)
    sudo journalctl -u caddy              # the HTTPS front, and its certificate

Check both run: `systemctl is-active maya-relay caddy` prints `active` twice.

## Deleting everything

This stops the bill and removes the relay and its accounts. In Maya, use
**Stop using the relay** on the main's Relay row first if you want the main to stop trying.

**Console:** on the instance's **Networking** tab, choose **Detach** on the
static IP, then delete the static IP; then open the instance's menu and
choose **Delete instance**. Remove the DNS record if you made one.

**Command line:**

    aws lightsail delete-instance --region eu-west-2 --instance-name maya-relay
    aws lightsail release-static-ip --region eu-west-2 --static-ip-name maya-relay-ip

A static IP that is not attached to an instance costs money, so release it.
