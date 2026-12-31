# Register Manager with Tailscale or Headscale

Manager uses the host's existing Tailscale client. You can register the host,
choose its hostname and select peers for SSH enrollment. Allowing peers to
reach Manager is a separate choice. Loopback stays available for local setup
and recovery.

## Before you start

Run a current Manager build with the `tailnet` command. Start `tailscaled` on
the same host and give the Manager service user the local operator permissions
needed for the actions you intend to use. The service must be able to read
status and preferences, check peer identities and, for changes, manage the
client. Manager never installs a VPN or escalates privileges.

The default socket is `/var/run/tailscale/tailscaled.sock`. For another Unix
socket, set `SOULSTEADS_TAILSCALE_SOCKET` to its absolute path in both the
installer shell and the running service's environment. Use a client that
exposes the local Unix API. Direct binding needs a network interface with
the assigned address. Userspace networking alone can provide peer status
but cannot host this listener.

## Join and check your hostname

1. Sign in as the named owner on the Manager host. Open **Machines → Tailnet**
   or **Settings → Tailnet**. Make changes within five minutes of signing in.
2. If the client is already connected, check the network, device name and
   addresses. Use **Change hostname** if needed. Renaming, disconnecting or
   signing out affects the entire host and can interrupt remote access.
3. For a new registration choose **Join a network**. Select **Tailscale** or
   **Headscale**. For Headscale, enter the trusted HTTPS origin, such as
   `https://headscale.example.org`, without a path or trailing slash.
4. Keep `auto` for a stable name such as `soulsteads-manager-a1b2c3d4e5f6`,
   or enter a single DNS label such as `manager-office`. Use up to 63 letters,
   digits and internal hyphens. Select **Join network** and follow **Approve
   this device**. Complete any approval with your network administrator.
5. Select **Refresh**. Look for **Running**, the assigned address and the
   actual DNS name. For example, Headscale with MagicDNS and the base domain
   `example.net` could assign `manager-office.example.net`.

Manager checks for conflicts among visible peers. The control server decides
the final DNS name and may keep an administrator-assigned name or add a suffix.
When a device rejoins, Headscale can retain its previous DNS name. Manager shows
the client hostname and the current DNS name separately. Use the assigned name
until the change appears. If it persists, a Headscale administrator can check
the node ID and IP with `headscale nodes list` on the control server, then run
`headscale nodes rename manager-office --identifier ID` with the intended
name and numeric ID. Refresh Manager to confirm the new record. Manager needs
no Headscale administrator credential.

Enable MagicDNS and accept the network's DNS settings on connecting devices
to use that name. The hostname belongs to the Tailscale node. Multiple Manager
processes on a single node share that name and need distinct ports.

## Allow sign-in from your tailnet

Restrict access to the Manager TCP port in your network policy first. During
a fresh interactive [installation](service.md), the installer offers tailnet
access when it detects the daemon socket and a compatible build. The default
is off. With a saved installer you can request binding explicitly.

This option enables direct access to the Manager console; it does not establish
an HTTPS sign-in origin. Passkeys, Google and managed product sign-in require
the configured private HTTPS origin described under [service setup](service.md),
not the Headscale control URL or an assumed device DNS name.

```bash
bash install.sh --bind-tailnet --tailnet-hostname manager-office
```

The bundled `service install` command accepts the same two flags.
Use `--bind-tailnet` alone to preserve an existing device name. A new
registration defaults to a generated name saved in the private Manager
directory. Passing `--tailnet-hostname auto` explicitly applies the generated
name to an existing device too. An explicit rename takes effect even with
`--prepare`, which leaves the service stopped.

Complete owner setup on loopback. If you still need to join, follow the steps
above. For an existing installation or a device joined outside Manager, select
**Bind to tailnet**. Wait for the URL under **Manager access**. Open that URL
from a permitted peer and sign in with your normal Manager account.

- Manager listens on the assigned IP and the usual port, preferring IPv4.
  Supported ranges are `100.64.0.0/10` and `fd7a:115c:a1e0::/48`. It never
  selects a wildcard or LAN address.
- The listener checks the control server, node ID, assigned address and source
  peer through the local daemon. A changed profile or address pauses access.
  Review the new network locally before binding again.
- Existing role grants, verification and host policy still apply. The direct
  listener blocks initial setup, legacy key login and changes to the network
  client. Use **Disable binding** locally to end tailnet access without
  disconnecting the device.
- Direct URLs use HTTP inside the encrypted tailnet. For passkeys, Google
  or managed product sign-in, use the [HTTPS reverse proxy](service.md)
  on the private network with `SOULSTEADS_MANAGER_HTTPS_ORIGIN`. In that
  mode the proxy handles the tailnet address and Manager stays on loopback.

## Enroll a peer for SSH

Select **Use for SSH** beside a known peer. Manager suggests its tailnet
address and machine ID. Check the ID against the remote helper, supply the
Vault key reference and verify the SSH host public key independently before
confirming. A peer listing grants no SSH or service permissions. See
[additional machines](operations.md#additional-machines) for the remote policy.

## Manage the client from a terminal

Run these commands as the owner of the private Manager directory. Use
`status` to inspect the device, addresses, peers and saved binding. To register
a new host with Headscale, run the join command and complete approval from
**Machines → Tailnet**. Omit `--login-server` for Tailscale. The CLI keeps
temporary login links out of logs.

```bash
ROOT="$HOME/.soulsteads/manager"
soulsteads-agent-manager tailnet "$ROOT" status
soulsteads-agent-manager tailnet "$ROOT" join --login-server https://headscale.example.org --hostname manager-office
```

| Action after the directory | Effect |
| --- | --- |
| `rename manager-west` | Request a new device hostname |
| `rename auto` | Restore or generate this installation's unique name |
| `bind` | Select the connected profile or prepare for a join through Manager |
| `unbind` | Remove direct access, even if the daemon is offline |
| `disconnect` or `connect` | Stop or resume networking for the host |
| `logout` | Disable binding and remove the device login |

If status says `configured` but no URL appears, check that the device address
exists on the host, the port is free there and the service can reach the socket.
Use the loopback URL printed at startup while you correct the problem.

For a disposable browser and installer check with a simulated daemon, run
`CHROMIUM=/usr/bin/chromium node tests/tailnet.cjs` with Playwright and a
debug build installed.
