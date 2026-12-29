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

Use a dedicated Linux host and choose a free port. Host networking lets
Manager serve the console at the host's IPv4 loopback address and reach
other host-local services. This setup is intended for a trusted machine.

```sh
port=7810
"$engine" run --rm --network none --read-only --tmpfs /tmp -v "$volume:/data" \
  --entrypoint bash "$image" /usr/local/share/soulsteads-manager/install.sh \
  --binary /usr/local/bin/soulsteads-agent-manager --prepare --require-setup-code --port "$port"
"$engine" run -d --name local-manager --network host --read-only --tmpfs /tmp \
  --cap-drop ALL --security-opt no-new-privileges -v "$volume:/data" "$image" \
  serve /data/home/.soulsteads/manager --port "$port"
"$engine" exec -it local-manager soulsteads-agent-manager account-enrollment /data/home/.soulsteads/manager
```

Open the loopback URL printed by Manager, which is <http://127.0.0.1:7810/>
with the default port above. Enter the one-time code in a private browser.
Create the owner account and check **Machines → local → console**. Keep the
terminal and code private. On subsequent runs use the same volume and
`serve` command. Skip preparation and sign in with the existing account.
To replace the container, stop and remove only `local-manager`.

This runs Manager in the foreground without systemd. The initial inventory
belongs to the container. Enrolling another host still requires its own
approved policy. [Container inventory](containers.md) is a separate,
explicit permission on a managed machine.

The image smoke test starts a separate console inside a network-isolated
container. It checks that the enrollment screen is served and that the
inventory requires authentication.
