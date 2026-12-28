#!/usr/bin/env python3
"""Disposable localhost OpenSSH forced-command integration; no host service or personal key.
Set MANAGER_BIN, MESSAGING_ARCHIVE and optionally NODE_PATH/CHROMIUM for browser review.
"""
import json, os, pathlib, pwd, secrets, shlex, shutil, socket, subprocess, tempfile, time

manager = pathlib.Path(os.environ['MANAGER_BIN']).resolve(strict=True)
archive = pathlib.Path(os.environ['MESSAGING_ARCHIVE']).resolve(strict=True)
user = pwd.getpwuid(os.getuid()).pw_name
base = pathlib.Path(tempfile.mkdtemp(prefix='manager-remote-', dir=os.environ.get('TMPDIR'))).resolve()
os.chmod(base, 0o700)
env = {'HOME': str(base), 'PATH': '/usr/bin:/bin', 'TMPDIR': str(base)}
children = []
def run(*args, check=True, input=None):
    return subprocess.run([str(x) for x in args], env=env, text=True, capture_output=True, timeout=80, check=check, input=input)
def write(name, text):
    p = base / name
    p.write_text(text)
    os.chmod(p, 0o600)
    return p
def port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]
def stop(p):
    if p.poll() is None:
        p.terminate()
        try: p.wait(timeout=5)
        except subprocess.TimeoutExpired: p.kill(); p.wait(timeout=5)
try:
    for name in ['host', 'client']:
        run('/usr/bin/ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', base / name)
    pub = (base / 'client.pub').read_text().strip()
    policy = base / "node policy.toml"
    plan = run(manager, 'remote-node-plan', 'remote', '--helper', manager, '--policy', policy).stdout
    create = next(line for line in plan.splitlines() if line.startswith('(umask '))
    run('/bin/sh', '-c', create)
    assert policy.read_text() == 'id = "remote"\n'
    assert run('/bin/sh', '-c', create, check=False).returncode != 0
    authorization = next(line for line in plan.splitlines() if line.startswith('restrict,command='))
    write('authorized_keys', authorization.replace('SSH_PUBLIC_KEY', pub))
    stage = base / 'stage'; stage.mkdir(mode=0o700)
    staged = json.loads(run(manager, 'stage-native-artifact', 'messaging', archive, stage).stdout)
    staged_archive = pathlib.Path(staged['staged_path'])
    assert staged['inspection']['sha256'] == '700fc449de731091f72675c21985e68a0847ce11c74e040301b8b49a72d42275'
    assert run(manager, 'stage-native-artifact', 'messaging', archive, stage, check=False).returncode != 0
    installed = base / 'installed'; installed.mkdir(mode=0o700)
    installed_web = base / 'installed-web'; installed_web.mkdir(mode=0o700)
    def policy_text(root, install=True):
        return ("id='remote'\n"
                "[remote_install.messaging]\ninspect=true\ninstall=" + str(install).lower() +
                f"\narchive='{staged_archive}'\nroot='{root}'\n")
    policy.write_text(policy_text(installed, False))
    os.chmod(policy, 0o600)
    ssh_port = port()
    hostpub = (base / 'host.pub').read_text().split()
    write('known_hosts', f"[127.0.0.1]:{ssh_port} {hostpub[0]} {hostpub[1]}\n")
    write('ssh_config', f"Host fixture\n  HostName 127.0.0.1\n  Port {ssh_port}\n  User {user}\n  IdentityFile {base / 'client'}\n  UserKnownHostsFile {base / 'known_hosts'}\n")
    write('fleet.toml', "[[machine]]\nid='remote'\nssh='fixture'\n")
    key = secrets.token_hex(32); write('key', key); write('owner-setup-required', '')
    config = write('sshd_config', f"""Port {ssh_port}
ListenAddress 127.0.0.1
HostKey {base / 'host'}
PidFile {base / 'sshd.pid'}
AuthorizedKeysFile {base / 'authorized_keys'}
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
PermitTTY no
AllowTcpForwarding no
X11Forwarding no
AllowUsers {user}
StrictModes yes
LogLevel ERROR
""")
    run('/usr/sbin/sshd', '-t', '-f', config)
    sshd = subprocess.Popen(['/usr/sbin/sshd','-D','-e','-f',str(config)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    children.append(sshd)
    for _ in range(100):
        if sshd.poll() is not None: raise RuntimeError('isolated sshd exited: ' + sshd.stderr.read().decode())
        try:
            with socket.create_connection(('127.0.0.1',ssh_port),timeout=.1): break
        except OSError: time.sleep(.05)
    else: raise RuntimeError('isolated sshd did not listen')
    policy.write_text("id='remote'\n")
    empty = run('/usr/bin/ssh', '-F', base / 'ssh_config', '-T', 'fixture', 'soulsteads-manager-node', input='{"op":"inventory","node":"remote"}\n', check=False)
    if empty.returncode: raise RuntimeError('empty inventory failed: ' + empty.stderr)
    assert json.loads(empty.stdout)['resources'] == []
    # Product settings use an independently granted file over the same restricted helper.
    router = write('router.yaml', '# retained\nbind: 127.0.0.1\nport: 8080\nroutes: []\naliases: {}\nrefresh_seconds: 60\nsecret: synthetic-secret\n')
    changes = write('changes.json', json.dumps([{'field':'refresh_seconds','value':{'kind':'integer','value':90}}]))
    def enroll_router():
        preview = run(manager, 'grant-product-settings', 'router', 'remote', policy, router, '--edit').stdout
        assert 'No files changed' in preview and 'Route health poll interval' in preview
        command = shlex.split(preview.splitlines()[-1]); assert command[0] == str(manager)
        assert 'verified' in run(*command).stdout
    enroll_router()
    def settings(*operation, check=True):
        return run(manager, 'product-settings', base, 'remote', 'router', *operation, check=check)
    observed = settings('inspect').stdout
    assert 'synthetic-secret' not in observed and str(router) not in observed
    revision = json.loads(observed)['revision']
    reviewed = json.loads(settings('preview', revision, changes).stdout)['review']
    router.write_text(router.read_text() + '# external\n')
    assert settings('apply', reviewed, changes, check=False).returncode != 0
    revision = json.loads(settings('inspect').stdout)['revision']
    reviewed = json.loads(settings('preview', revision, changes).stdout)['review']
    settings_audit = base / 'product-settings-audit.jsonl'
    settings_audit.unlink()
    settings_audit.symlink_to(base / 'missing-audit')
    assert settings('apply', reviewed, changes, check=False).returncode != 0
    assert 'refresh_seconds: 60' in router.read_text()
    settings_audit.unlink()
    assert json.loads(settings('apply', reviewed, changes).stdout)['type'] == 'applied'
    assert 'refresh_seconds: 90' in router.read_text() and 'synthetic-secret' in router.read_text()
    assert settings('apply', reviewed, changes, check=False).returncode != 0
    assert any(e['outcome'] == 'applied' for e in json.loads(run(manager, 'product-settings-audit', base).stdout))
    print('Restricted SSH product settings review, stale refusal, audit and apply passed.')
    storage_plan = json.loads(settings('storage', 'sqlite', '--json').stdout)
    stored = json.loads(settings('storage', 'sqlite', '--json', '--confirm', storage_plan['confirmation']).stdout)
    assert stored['backend'] == 'sqlite' and stored['revision'] == 1
    router.write_text(router.read_text().replace('refresh_seconds: 90', 'refresh_seconds: 100'))
    assert json.loads(settings('storage', 'status', '--json').stdout)['local_changed']
    stale = json.loads(settings('storage', 'sync', '--json').stdout)
    router.write_text(router.read_text().replace('refresh_seconds: 100', 'refresh_seconds: 110'))
    assert settings('storage', 'sync', '--json', '--confirm', stale['confirmation'], check=False).returncode != 0
    sync = json.loads(settings('storage', 'sync', '--json').stdout)
    assert not json.loads(settings('storage', 'sync', '--json', '--confirm', sync['confirmation']).stdout)['local_changed']
    router.write_text(router.read_text().replace('refresh_seconds: 110', 'refresh_seconds: 90'))
    print('Restricted SSH SQLite status, reviewed sync and stale refusal passed.')
    policy.write_text(policy_text(installed, False))
    def cli(product, *operation, check=True):
        return run(manager, 'remote-install', base, 'remote', product, *operation, check=check)
    status = json.loads(cli('messaging','status').stdout)
    assert status['status']['outcome'] == 'archive_verified' and not status['status']['install_granted']
    assert cli('messaging','preview',check=False).returncode != 0
    policy.write_text(policy_text(installed, True))
    preview = json.loads(cli('messaging','preview').stdout)
    assert preview['archive_sha256'] == staged['inspection']['sha256']
    revision = preview['revision']; assert preview['install_directory'] == str(installed / 'soulsteads-agent-messaging-v0.7.0')
    audit_path = base / 'remote-install-audit.jsonl'
    audit_path.symlink_to(base / 'missing-audit')
    assert cli('messaging','confirm',revision,'--confirm-release','v0.7.0',check=False).returncode != 0
    assert not list(installed.iterdir())
    audit_path.unlink()
    policy.write_text(policy_text(installed, True) + '\n# changed after review\n')
    assert cli('messaging','confirm',revision,'--confirm-release','v0.7.0',check=False).returncode != 0
    assert not list(installed.iterdir())
    preview = json.loads(cli('messaging','preview').stdout); revision = preview['revision']
    assert cli('messaging','confirm',revision,'--confirm-release','v9.9.9',check=False).returncode != 0
    assert json.loads(cli('messaging','confirm',revision,'--confirm-release','v0.7.0').stdout)['type'] == 'installed'
    assert json.loads(cli('messaging','reconcile',revision).stdout)['type'] == 'reconciled'
    assert cli('messaging','confirm',revision,'--confirm-release','v0.7.0',check=False).returncode != 0
    assert (installed / 'soulsteads-agent-messaging-v0.7.0' / 'install-receipt.json').is_file()
    assert json.loads(cli('router','status').stdout)['status']['outcome'] == 'not_enrolled'
    audit = json.loads(run(manager, 'remote-install-audit', base).stdout)
    assert any(e['source'] == 'cli' and e['outcome'] == 'installed' and e['revision'] == revision for e in audit)
    assert any(e['source'] == 'cli' and e['outcome'] == 'unconfirmed' for e in audit)
    print('Restricted SSH CLI staging, grant, stale review, confirmation, audit and receipt passed.')
    if os.environ.get('WORKBOARD_ARCHIVE'):
        board_stage = base / 'board-stage'; board_stage.mkdir(mode=0o700)
        board_root = base / 'board-installed'; board_root.mkdir(mode=0o700)
        board = json.loads(run(manager, 'stage-native-artifact', 'workboard', os.environ['WORKBOARD_ARCHIVE'], board_stage).stdout)
        assert board['inspection']['sha256'] == '24df7ab7f52292b6a3bcff2b7483242bde33898a4f176368b05e63d3fe688a01'
        policy.write_text("id='remote'\n[workboard_ssh_install]\ninspect=true\ninstall=true\n" + f"archive='{board['staged_path']}'\nroot='{board_root}'\n")
        reviewed = json.loads(cli('workboard', 'preview').stdout)
        assert json.loads(cli('workboard', 'confirm', reviewed['revision'], '--confirm-release', 'v0.5.0').stdout)['type'] == 'installed'
        assert (board_root / 'soulsteads-agent-workboard-v0.5.0' / 'install-receipt.json').is_file()
        print('Pinned Workboard legacy SSH installation and receipt passed.')
    if os.environ.get('CHROMIUM') and os.environ.get('NODE_PATH'):
        policy.write_text(policy_text(installed_web, True))
        enroll_router()
        manager_port = port()
        console = subprocess.Popen([str(manager),'serve',str(base),'--port',str(manager_port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        children.append(console)
        origin = console.stdout.readline().strip()
        assert origin == f'http://127.0.0.1:{manager_port}'
        node = shutil.which('node') or '/home/linuxbrew/.linuxbrew/bin/node'
        browser_tmp = tempfile.mkdtemp(prefix='mb-', dir='/tmp')
        try:
            browser_env = dict(env, TMPDIR=browser_tmp, NODE_PATH=os.environ['NODE_PATH'], CHROMIUM=os.environ['CHROMIUM'], CHROMIUM_NO_SANDBOX=os.environ.get('CHROMIUM_NO_SANDBOX','0'), TEST_PG_PROFILE=os.environ.get('TEST_PG_PROFILE',''))
            result = subprocess.run([node, str(pathlib.Path(__file__).with_name('remote-install-browser.cjs')), origin, str(installed_web / 'soulsteads-agent-messaging-v0.7.0')], input=key+'\n', env=browser_env, text=True, capture_output=True, timeout=90)
        finally:
            shutil.rmtree(browser_tmp)
        if result.returncode: raise RuntimeError(result.stdout + result.stderr)
        print(result.stdout.strip())
        assert (installed_web / 'soulsteads-agent-messaging-v0.7.0' / 'install-receipt.json').is_file()
        audit = json.loads(run(manager, 'remote-install-audit', base).stdout)
        assert any(e['source'] == 'browser' and e['outcome'] == 'installed' for e in audit)
        stop(console)
        installed_vault = base / 'installed-vault'; installed_vault.mkdir(mode=0o700)
        policy.write_text(policy_text(installed_vault, True))
        hostkey = ' '.join(hostpub[:2])
        write('fleet.toml', "[[machine]]\nid='remote'\nssh='fixture'\n[machine.vault_ssh]\nhost='127.0.0.1'\n" + f"port={ssh_port}\nuser='{user}'\nhost_key='{hostkey}'\n")
        manager_port = port()
        console = subprocess.Popen([str(manager),'serve',str(base),'--port',str(manager_port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        children.append(console)
        origin = console.stdout.readline().strip()
        assert origin == f'http://127.0.0.1:{manager_port}'
        browser_tmp = tempfile.mkdtemp(prefix='mb-', dir='/tmp')
        try:
            browser_env = dict(env, TMPDIR=browser_tmp, NODE_PATH=os.environ['NODE_PATH'], CHROMIUM=os.environ['CHROMIUM'], CHROMIUM_NO_SANDBOX=os.environ.get('CHROMIUM_NO_SANDBOX','0'), TEST_PG_PROFILE=os.environ.get('TEST_PG_PROFILE',''))
            result = subprocess.run([node, str(pathlib.Path(__file__).with_name('remote-vault-install.cjs')), origin, str(base / 'client')], env=browser_env, text=True, capture_output=True, timeout=120)
        finally:
            shutil.rmtree(browser_tmp)
        if result.returncode: raise RuntimeError(result.stdout + result.stderr)
        print(result.stdout.strip())
        assert (installed_vault / 'soulsteads-agent-messaging-v0.7.0' / 'install-receipt.json').is_file()
        assert not list(base.glob('.vault-ssh-*'))
finally:
    for child in reversed(children): stop(child)
    shutil.rmtree(base)
