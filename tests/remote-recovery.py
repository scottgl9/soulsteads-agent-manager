#!/usr/bin/env python3
"""Isolated real-SSH installation and recovery; never touches a user service or key."""
import hashlib, json, os, pathlib, pwd, secrets, select, shlex, shutil, socket, subprocess, tarfile, tempfile, time

manager = pathlib.Path(os.environ['MANAGER_BIN']).resolve(strict=True)
messaging = pathlib.Path(os.environ['MESSAGING_ARCHIVE']).resolve(strict=True)
old_release = pathlib.Path(os.environ['MESSAGING_OLD_ARCHIVE']).resolve(strict=True)
workboard = pathlib.Path(os.environ['WORKBOARD_ARCHIVE']).resolve(strict=True)
base = pathlib.Path(tempfile.mkdtemp(prefix='manager-recovery-', dir=os.environ['TMPDIR'])).resolve(); os.chmod(base, 0o700)
env = {'HOME':str(base), 'TMPDIR':str(base), 'PATH':'/usr/bin:/bin', 'LANG':'C.UTF-8'}
children = []
def run(*args, check=True, input=None):
    return subprocess.run([str(a) for a in args], input=input, text=True, capture_output=True, check=check, timeout=85, env=env)
def write(name, text):
    path=base/name; path.write_text(text); os.chmod(path, 0o600); return path
def free_port():
    with socket.socket() as s: s.bind(('127.0.0.1',0)); return s.getsockname()[1]
def stop(process):
    if process.poll() is None:
        process.terminate()
        try: process.wait(timeout=5)
        except subprocess.TimeoutExpired: process.kill(); process.wait(timeout=5)
def start_sshd():
    process=subprocess.Popen(['/usr/sbin/sshd','-D','-e','-f',str(config)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE); children.append(process)
    for _ in range(100):
        if process.poll() is not None: raise RuntimeError('disposable SSH host did not start')
        try:
            with socket.create_connection(('127.0.0.1',ssh_port),timeout=.1): return process
        except OSError: time.sleep(.05)
    raise RuntimeError('disposable SSH host did not listen')
def digest(path): return hashlib.sha256(path.read_bytes()).hexdigest()
try:
    assert digest(old_release) == '5d44d578e8a7e9d7df444749c94c2f3786ec3d930b4858b56baf719a671edf2d'
    for name in ['host','wrong-host','client']:
        run('/usr/bin/ssh-keygen','-q','-t','ed25519','-N','','-f',base/name)
    policy=base/'node.toml'
    plan=run(manager,'remote-node-plan','remote','--helper',manager,'--policy',policy).stdout
    run('/bin/sh','-c',next(line for line in plan.splitlines() if line.startswith('(umask ')))
    public=(base/'client.pub').read_text().strip()
    authorization=next(line for line in plan.splitlines() if line.startswith('restrict,command='))
    accepted=authorization.replace('SSH_PUBLIC_KEY',public)
    authorized=write('authorized_keys',accepted)
    lost_reply=write('lost-reply', '#!/bin/sh\n' + shlex.quote(str(manager)) + ' node ' + shlex.quote(str(policy)) + ' >/dev/null\nexit 1\n')
    os.chmod(lost_reply,0o700)
    dropped='restrict,command="' + str(lost_reply) + '" ' + public + '\n'
    stage=base/'stage'; stage.mkdir(mode=0o700)
    msg=json.loads(run(manager,'stage-native-artifact','messaging',messaging,stage).stdout)
    wb=json.loads(run(manager,'stage-native-artifact','workboard',workboard,stage).stdout)
    install=base/'install'; install.mkdir(mode=0o700)
    older=install/'soulsteads-agent-messaging-v0.6.0'; older.mkdir(mode=0o700)
    with tarfile.open(old_release,'r:gz') as archive:
        member=archive.getmember('soulsteads-agent-messaging-linux-x86_64/soulsteads-messaging')
        assert member.isfile()
        with archive.extractfile(member) as source, (older/'soulsteads-messaging').open('wb') as target: shutil.copyfileobj(source,target)
    os.chmod(older/'soulsteads-messaging',0o700)
    assert '0.6.0' in run(older/'soulsteads-messaging','--version').stdout
    old_hash=digest(older/'soulsteads-messaging')
    state=write('operator-state.json','{"synthetic":"preserve-this-state"}\n'); state_hash=digest(state)
    board_root=base/'board'; board_root.mkdir(mode=0o700)
    def policy_text(msg_root):
        return ("id='remote'\n[remote_install.messaging]\ninspect=true\ninstall=true\n" + f"archive='{msg['staged_path']}'\nroot='{msg_root}'\n" + "[workboard_ssh_install]\ninspect=true\ninstall=true\n" + f"archive='{wb['staged_path']}'\nroot='{board_root}'\n")
    policy.write_text(policy_text(install))
    ssh_port=free_port(); user=pwd.getpwuid(os.getuid()).pw_name
    hostkey=' '.join((base/'host.pub').read_text().split()[:2]); wrongkey=' '.join((base/'wrong-host.pub').read_text().split()[:2])
    known=write('known_hosts',f'[127.0.0.1]:{ssh_port} {hostkey}\n')
    write('ssh_config',f"Host fixture\n  HostName 127.0.0.1\n  Port {ssh_port}\n  User {user}\n  IdentityFile {base/'client'}\n  UserKnownHostsFile {known}\n")
    write('fleet.toml',"[[machine]]\nid='remote'\nssh='fixture'\n")
    key=secrets.token_hex(32); write('key',key); write('owner-setup-required','')
    config=write('sshd_config',f'''Port {ssh_port}
ListenAddress 127.0.0.1
HostKey {base/'host'}
PidFile {base/'sshd.pid'}
AuthorizedKeysFile {authorized}
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
PermitTTY no
AllowTcpForwarding no
X11Forwarding no
AllowUsers {user}
StrictModes yes
LogLevel ERROR
''')
    run('/usr/sbin/sshd','-t','-f',config); sshd=start_sshd()
    def cli(product,*args,check=True): return run(manager,'remote-install',base,'remote',product,*args,check=check)
    known.write_text(f'[127.0.0.1]:{ssh_port} {wrongkey}\n')
    wrong=cli('messaging','status',check=False)
    assert wrong.returncode and 'pinned SSH host key' in wrong.stderr
    assert not (install/'soulsteads-agent-messaging-v0.7.0').exists()
    known.write_text(f'[127.0.0.1]:{ssh_port} {hostkey}\n')
    assert json.loads(cli('messaging','status').stdout)['status']['outcome']=='archive_verified'
    reviewed=json.loads(cli('messaging','preview').stdout); revision=reviewed['revision']
    stop(sshd)
    lost=cli('messaging','confirm',revision,'--confirm-release','v0.7.0',check=False)
    assert lost.returncode and 'unconfirmed' in lost.stderr and 'reconcile' in lost.stderr
    assert not (install/'soulsteads-agent-messaging-v0.7.0').exists()
    sshd=start_sshd()
    assert cli('messaging','reconcile',revision,check=False).returncode
    reviewed=json.loads(cli('messaging','preview').stdout); revision=reviewed['revision']
    assert json.loads(cli('messaging','confirm',revision,'--confirm-release','v0.7.0').stdout)['type']=='installed'
    target=install/'soulsteads-agent-messaging-v0.7.0'/'soulsteads-messaging'; new_hash=digest(target)
    assert cli('messaging','confirm',revision,'--confirm-release','v0.7.0',check=False).returncode
    assert digest(target)==new_hash and digest(older/'soulsteads-messaging')==old_hash and digest(state)==state_hash
    assert json.loads(cli('messaging','reconcile',revision).stdout)['type']=='reconciled'
    assert json.loads(cli('messaging','status').stdout)['status']['outcome']=='receipt_matches'
    reviewed=json.loads(cli('workboard','preview').stdout)
    assert json.loads(cli('workboard','confirm',reviewed['revision'],'--confirm-release','v0.5.0').stdout)['type']=='installed'
    assert cli('workboard','confirm',reviewed['revision'],'--confirm-release','v0.5.0',check=False).returncode
    print('CLI: host-key mismatch, interrupted confirmation, readback, explicit retry, repeated installs and preserved prior version/state passed.')
    console=subprocess.Popen([str(manager),'serve',str(base),'--port','0'],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True);children.append(console)
    origin=console.stdout.readline().strip(); assert origin.startswith('http://127.0.0.1:')
    node=shutil.which('node') or '/home/linuxbrew/.linuxbrew/bin/node'
    for index,width in enumerate((390,1280)):
        stop(sshd)
        if index == 1:
            known.write_text(f'[127.0.0.1]:{ssh_port} {wrongkey}\n')
            sshd=start_sshd()
        destination=base/f'browser-{width}'; destination.mkdir(mode=0o700); policy.write_text(policy_text(destination))
        browser_env=dict(env,NODE_PATH=os.environ['NODE_PATH'],CHROMIUM=os.environ['CHROMIUM'],CHROMIUM_NO_SANDBOX=os.environ.get('CHROMIUM_NO_SANDBOX','0'),SCREENSHOT_DIR=os.environ.get('SCREENSHOT_DIR',''),TMPDIR='/tmp')
        browser=subprocess.Popen([node,str(pathlib.Path(__file__).with_name('remote-recovery.cjs')),origin,'yes' if index==0 else 'no',str(width),'before-dispatch' if index==0 else 'lost-reply'],env=browser_env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,bufsize=1);children.append(browser)
        browser.stdin.write(key+'\n'); browser.stdin.flush()
        def step(expected, command=None):
            if command: browser.stdin.write(command+'\n'); browser.stdin.flush()
            ready,_,_=select.select([browser.stdout],[],[],60)
            if not ready:
                stop(browser)
                raise RuntimeError(f'browser recovery fixture timed out waiting for {expected} at {width}px: ' + browser.stderr.read())
            line=browser.stdout.readline().strip()
            if line != expected:
                stop(browser); raise RuntimeError('browser did not reach '+expected+': '+line+browser.stderr.read())
        step('OFFLINE')
        if index == 0: sshd=start_sshd()
        else: known.write_text(f'[127.0.0.1]:{ssh_port} {hostkey}\n')
        step('REVIEWED','online')
        if index == 0: stop(sshd)
        else: authorized.write_text(dropped)
        step('UNCERTAIN','interrupt')
        if index == 0:
            assert not any(destination.iterdir()); sshd=start_sshd()
        else:
            assert (destination/'soulsteads-agent-messaging-v0.7.0'/'install-receipt.json').is_file()
            authorized.write_text(accepted)
        step('RECOVERED','reconnect')
        browser.stdin.close(); assert browser.wait(timeout=10)==0
        assert (destination/'soulsteads-agent-messaging-v0.7.0'/'install-receipt.json').is_file()
        print(f'Browser {width}px: offline guidance, interrupted confirmation, audit readback and explicit recovery passed.')
finally:
    for child in reversed(children): stop(child)
    shutil.rmtree(base)
