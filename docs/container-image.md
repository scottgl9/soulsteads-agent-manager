# Run Agent Manager in a container

From the repository root, build the Linux image with Docker or Podman and
check it using disposable, network-isolated state.

```sh
engine=docker  # or podman
image=localhost/soulsteads-agent-manager:local
"$engine" build -t "$image" .
sh scripts/smoke-container.sh "$engine" "$image"
volume=soulsteads-agent-manager-data
"$engine" volume create "$volume"
```

The default command displays help. The image runs as UID/GID 10001 and
uses a private home under `/data`. Use a dedicated local volume. Avoid host
home directories, credentials in build contexts and engine sockets.

## Start the local console

Use a dedicated Linux host with a free loopback port 7810. Host networking
lets the console bind directly to IPv4 loopback. It also lets Manager reach
other host-local services. Do not use this arrangement on an untrusted machine.

```sh
"$engine" run --rm --network none --read-only --tmpfs /tmp -v "$volume:/data" \
  --entrypoint bash "$image" /usr/local/share/soulsteads-manager/install.sh \
  --binary /usr/local/bin/soulsteads-agent-manager --prepare --require-setup-code
"$engine" run -d --name local-manager --network host --read-only --tmpfs /tmp \
  --cap-drop ALL --security-opt no-new-privileges -v "$volume:/data" "$image" \
  serve /data/home/.soulsteads/manager --port 7810
"$engine" exec -it local-manager soulsteads-agent-manager account-enrollment /data/home/.soulsteads/manager
```

Enter the one-time code in a private browser at <http://127.0.0.1:7810/>.
Create the owner account and check **Machines → local → console**. Keep the
terminal and code private. On subsequent runs use the same volume and
`serve` command. Skip preparation and sign in with the existing account.
To replace the container, stop and remove only `local-manager`.

This runs Manager in the foreground without systemd. The initial inventory
belongs to the container. Enrolling another host still requires its own
approved policy. [Container inventory](containers.md) is a separate,
explicit permission on a managed machine.
