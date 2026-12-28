#!/usr/bin/env python3
"""Loopback SSH with real pinned Messaging binaries and a simulated service manager.

A fixture-only build selects the shim at compile time. It starts disposable
Messaging processes and never connects to the owner's systemd user manager.
"""
import hashlib, json, os, pathlib, pwd, secrets, shlex, shutil, signal, socket, subprocess, sys, tarfile, tempfile, time

manager = pathlib.Path(os.environ['MANAGER_BIN']).resolve(strict=True)
archives = {version:pathlib.Path(os.environ[var]).resolve(strict=True) for version,var in [('v0.6.0','MESSAGING_OLD_ARCHIVE'),('v0.7.0','MESSAGING_ARCHIVE')]}
base = pathlib.Path(tempfile.mkdtemp(prefix='activation-', dir=os.environ['TMPDIR'])).resolve(); os.chmod(base,0o700)
env = {'HOME':str(base), 'TMPDIR':str(base), 'PATH':'/usr/bin:/bin', 'LANG':'C.UTF-8'}
children=[]
browser_tmp=None
stage='setup'
def run(*args, check=True, input=None, timeout=100):
    return subprocess.run([str(a) for a in args], input=input, text=True, capture_output=True, check=check, timeout=timeout, env=env)
def write(name, data, mode=0o600):
    path=base/name; path.write_text(data); os.chmod(path, mode); return path
def free_port():
    with socket.socket() as s: s.bind(('127.0.0.1',0)); return s.getsockname()[1]
def stop(p):
    if p.poll() is None:
        p.terminate()
        try: p.wait(timeout=5)
        except subprocess.TimeoutExpired: p.kill(); p.wait(timeout=5)
def digest(path):
    h=hashlib.sha256()
    with open(path,'rb') as f:
        for chunk in iter(lambda:f.read(1024*1024),b''): h.update(chunk)
    return h.hexdigest()
try:
    expected={'v0.6.0':'5d44d578e8a7e9d7df444749c94c2f3786ec3d930b4858b56baf719a671edf2d','v0.7.0':'700fc449de731091f72675c21985e68a0847ce11c74e040301b8b49a72d42275'}
    for version,archive in archives.items(): assert digest(archive)==expected[version]
    root=base/'installs'; root.mkdir(mode=0o700)
    for version,archive in archives.items():
        dest=root/f'soulsteads-agent-messaging-{version}'; dest.mkdir(mode=0o700)
        with tarfile.open(archive,'r:gz') as tar:
            member=tar.getmember('soulsteads-agent-messaging-linux-x86_64/soulsteads-messaging'); assert member.isfile()
            with tar.extractfile(member) as source, (dest/'soulsteads-messaging').open('wb') as target: shutil.copyfileobj(source,target)
        os.chmod(dest/'soulsteads-messaging',0o700)
    current=root/'messaging-current'; current.symlink_to('soulsteads-agent-messaging-v0.6.0/soulsteads-messaging')
    before={v:digest(root/f'soulsteads-agent-messaging-{v}'/'soulsteads-messaging') for v in archives}
    unrelated=write('preserved-state','synthetic user state\n'); before_state=digest(unrelated)
    bin_dir=base/'bin'; bin_dir.mkdir(mode=0o700)
    shutil.copy(pathlib.Path(__file__).resolve().parents[2]/'soulsteads-agent-messaging/tests/fixtures/workspace-quickstart-codex.py',bin_dir/'codex'); os.chmod(bin_dir/'codex',0o700)
    env['PATH']=str(bin_dir)+':/usr/bin:/bin'
    workspace=base/'workspace'; port=free_port()
    run(root/'soulsteads-agent-messaging-v0.7.0'/'soulsteads-messaging','workspace','setup','--prepare','--directory',workspace,'--backend','codex','--port',port)
    unit='fixture-messaging.service'; shim=base/'systemctl-shim'
    shim.write_text('''#!/usr/bin/python3
import json, os, pathlib, signal, subprocess, sys, time, uuid
base=pathlib.Path(BASE)
root=base/'installs'; unit='fixture-messaging.service'; state=base/'service-state.json'
try: data=json.loads(state.read_text())
except (OSError, ValueError): data={}
pid=data.get('pid',0)
def alive(pid):
    try:
        return pid>0 and pathlib.Path('/proc/%d/stat'%pid).read_text().split(') ')[1][0] != 'Z'
    except (OSError, IndexError): return False
running=alive(pid)
args=sys.argv[1:]
if 'show' in args:
    print('Id='+unit); print('LoadState=loaded'); print('Type=simple'); print('ActiveState='+('active' if running else 'inactive')); print('SubState='+('running' if running else 'dead'))
    print('MainPID='+str(pid if running else 0)); print('InvocationID='+(data.get('invocation','') if running else '')); print('NRestarts=0'); print('UnitFileState=disabled'); print('ActiveEnterTimestampMonotonic=0')
    binary=str(root/'messaging-current'); path='/bin/false' if (base/'wrong-exec').exists() else binary
    print('ExecStart={ path='+path+' ; argv[]='+path+' --serve ; ignore_errors=no ; start_time=[n/a] ; stop_time=[n/a] ; pid=0 ; code=(null) ; status=0/0 }')
elif 'start' in args:
    if (base/'fail-start').exists(): sys.exit(1)
    if not running:
        env={'HOME':str(base),'TMPDIR':str(base),'PATH':str(base/'bin')+':/usr/bin:/bin','LANG':'C.UTF-8'}
        p=subprocess.Popen([str(root/'messaging-current'),'--serve','--config',str(base/'workspace'/'workspace.json')],stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,start_new_session=True,env=env)
        state.write_text(json.dumps({'pid':p.pid,'invocation':uuid.uuid4().hex})); os.chmod(state,0o600)
        time.sleep(.5)
        if p.poll() is not None: sys.exit(1)
elif 'stop' in args:
    if running:
        os.kill(pid,signal.SIGTERM)
        for _ in range(100):
            if not alive(pid): break
            time.sleep(.03)
        if alive(pid): sys.exit(1)
    state.write_text('{}'); os.chmod(state,0o600)
else: sys.exit(1)
'''.replace('BASE',repr(str(base)))); os.chmod(shim,0o700)
    stage='fixture-only build'
    build_env=dict(os.environ, MANAGER_ACTIVATION_FIXTURE_SYSTEMCTL=str(shim))
    subprocess.run(['cargo','build','--features','activation-fixture'],check=True,timeout=300,env=build_env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    # Never run the fixture with a production binary: that would reach the
    # owner's actual systemctl instead of the isolated shim.
    assert run(manager,'activation-fixture-path').stdout.strip() == str(shim)
    for name in ('host','wrong','client'): run('/usr/bin/ssh-keygen','-q','-t','ed25519','-N','','-f',base/name)
    policy=base/'node.toml'
    helper=write('helper',f'''#!/usr/bin/python3
import json, os, subprocess, sys
raw=sys.stdin.buffer.read()
env={{'HOME':{str(base)!r},'TMPDIR':{str(base)!r},'PATH':'/usr/bin:/bin','LANG':'C.UTF-8'}}
p=subprocess.run([{str(manager)!r},'node',{str(policy)!r}],input=raw,stdout=subprocess.PIPE,stderr=subprocess.PIPE,env=env)
try: request=json.loads(raw)
except ValueError: request={{}}
if os.path.exists({str(base/'drop-confirm')!r}) and request.get('request',{{}}).get('operation')=='confirm': sys.exit(1)
sys.stdout.buffer.write(p.stdout); sys.stderr.buffer.write(p.stderr); sys.exit(p.returncode)
''',0o700)
    plan=run(manager,'remote-node-plan','remote','--helper',helper,'--policy',policy).stdout
    run('/bin/sh','-c',next(line for line in plan.splitlines() if line.startswith('(umask ')))
    auth=next(line for line in plan.splitlines() if line.startswith('restrict,command=')); authorized=write('authorized_keys',auth.replace('SSH_PUBLIC_KEY',(base/'client.pub').read_text().strip()))
    def policy_text(granted):
        return "id='remote'\n[[resource]]\nid='messaging'\nkind='messaging'\nunit='fixture-messaging.service'\ncontrol=true\n" + (f"[messaging_activation]\nroot='{root}'\nunit='{unit}'\nactivate=true\n" if granted else '')
    policy.write_text(policy_text(False)); os.chmod(policy,0o600)
    ssh_port=free_port(); user=pwd.getpwuid(os.getuid()).pw_name
    hostkey=' '.join((base/'host.pub').read_text().split()[:2]); wrongkey=' '.join((base/'wrong.pub').read_text().split()[:2])
    known=write('known_hosts',f'[127.0.0.1]:{ssh_port} {hostkey}\n')
    config=write('ssh_config',f"Host fixture\n  HostName 127.0.0.1\n  Port {ssh_port}\n  User {user}\n  IdentityFile {base/'client'}\n  UserKnownHostsFile {known}\n")
    write('fleet.toml',"[[machine]]\nid='remote'\nssh='fixture'\n")
    key=secrets.token_hex(32); write('key',key); write('owner-setup-required','')
    sshd_config=write('sshd_config',f'''Port {ssh_port}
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
    run('/usr/sbin/sshd','-t','-f',sshd_config)
    sshd=subprocess.Popen(['/usr/sbin/sshd','-D','-e','-f',str(sshd_config)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE); children.append(sshd)
    for _ in range(100):
        if sshd.poll() is not None: raise RuntimeError('isolated SSH fixture did not start')
        try:
            with socket.create_connection(('127.0.0.1',ssh_port),timeout=.1): break
        except OSError: time.sleep(.05)
    else: raise RuntimeError('isolated SSH fixture did not listen')
    def cli(*args,check=True): return run(manager,'messaging-activation',base,'remote',*args,check=check)
    def request(value): return json.loads(run('/usr/bin/ssh','-F',config,'fixture',input=json.dumps(value)).stdout)
    def stop_service():
        inventory=request({'op':'inventory','node':'remote'}); item=next(r for r in inventory['resources'] if r['id']=='messaging')
        assert 'stop' in item['actions']; assert request({'op':'act','node':'remote','id':'messaging','action':'stop','revision':item['revision']})['outcome']=='verified'
    stage='grant and stale review refusals'
    assert cli('status',check=False).returncode
    policy.write_text(policy_text(True)); known.write_text(f'[127.0.0.1]:{ssh_port} {wrongkey}\n'); assert cli('status',check=False).returncode
    known.write_text(f'[127.0.0.1]:{ssh_port} {hostkey}\n')
    write('wrong-exec','wrong\n'); assert cli('status',check=False).returncode; (base/'wrong-exec').unlink()
    candidate=root/'soulsteads-agent-messaging-v0.7.0'/'soulsteads-messaging'
    with candidate.open('r+b') as f: original=f.read(1); f.seek(0); f.write(bytes([original[0]^1]))
    assert cli('preview','v0.7.0',check=False).returncode
    with candidate.open('r+b') as f: f.write(original)
    assert json.loads(cli('status').stdout)['current']=='v0.6.0'
    review=json.loads(cli('preview','v0.7.0').stdout); assert review['current']=='v0.6.0' and review['service_state']=='inactive'
    assert cli('confirm','v0.7.0',review['revision'],'--confirm-release','v0.6.0',check=False).returncode
    policy.write_text(policy_text(True)+'# changed after review\n'); assert cli('confirm','v0.7.0',review['revision'],'--confirm-release','v0.7.0',check=False).returncode
    stage='activation and failed start recovery'
    review=json.loads(cli('preview','v0.7.0').stdout)
    assert json.loads(cli('confirm','v0.7.0',review['revision'],'--confirm-release','v0.7.0').stdout)['type']=='activated'
    assert cli('confirm','v0.7.0',review['revision'],'--confirm-release','v0.7.0',check=False).returncode
    stop_service(); review=json.loads(cli('preview','v0.6.0').stdout); write('fail-start','fail\n')
    failed=cli('confirm','v0.6.0',review['revision'],'--confirm-release','v0.6.0',check=False); assert failed.returncode and 'unconfirmed' in failed.stderr
    state=json.loads(cli('status').stdout); assert state['current']=='v0.6.0' and state['service_state']=='inactive'
    (base/'fail-start').unlink(); review=json.loads(cli('preview','v0.7.0').stdout)
    assert json.loads(cli('confirm','v0.7.0',review['revision'],'--confirm-release','v0.7.0').stdout)['type']=='activated'
    stop_service(); review=json.loads(cli('preview','v0.6.0').stdout)
    assert json.loads(cli('confirm','v0.6.0',review['revision'],'--confirm-release','v0.6.0').stdout)['type']=='activated'
    stage='lost reply and readback'
    stop_service(); review=json.loads(cli('preview','v0.7.0').stdout); write('drop-confirm','drop\n')
    lost=cli('confirm','v0.7.0',review['revision'],'--confirm-release','v0.7.0',check=False); assert lost.returncode and 'unconfirmed' in lost.stderr
    (base/'drop-confirm').unlink(); state=json.loads(cli('status').stdout); assert state['current']=='v0.7.0' and state['service_state']=='active'
    audit=json.loads(run(manager,'messaging-activation-audit',base).stdout); assert any(e['outcome']=='unconfirmed' for e in audit) and any(e['outcome']=='activated' for e in audit)
    assert all(digest(root/f'soulsteads-agent-messaging-{v}'/'soulsteads-messaging')==before[v] for v in archives) and digest(unrelated)==before_state
    stop_service()
    print('CLI: restricted loopback SSH, no grant, host-key and stale-review refusal, activation, failed start, recovery, return, lost reply and readback passed with simulated service manager and real pinned processes.')
    if os.environ.get('CHROMIUM'):
        stage='browser review and activation'
        console=subprocess.Popen([str(manager),'serve',str(base),'--port','0'],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True); children.append(console)
        origin=console.stdout.readline().strip(); assert origin.startswith('http://127.0.0.1:')
        # Chromium's Unix socket path has a short platform limit.
        browser_tmp=tempfile.mkdtemp(prefix='ma-',dir='/tmp')
        browser_env=dict(env,TMPDIR=browser_tmp,NODE_PATH=os.environ['NODE_PATH'],CHROMIUM=os.environ['CHROMIUM'],CHROMIUM_NO_SANDBOX=os.environ.get('CHROMIUM_NO_SANDBOX','0'))
        node=shutil.which('node') or '/home/linuxbrew/.linuxbrew/bin/node'
        for index,(width,target,mode) in enumerate(((390,'v0.6.0','ok'),(1280,'v0.7.0','ok'),(390,'v0.6.0','fail'))):
            if mode=='fail': write('fail-start','fail\n')
            browser=subprocess.run([node,str(pathlib.Path(__file__).with_suffix('.cjs')),origin,'yes' if index == 0 else 'no',str(width),target,mode],input=key+'\n',text=True,capture_output=True,timeout=150,env=browser_env)
            if browser.returncode:
                sys.stderr.write(browser.stderr[-800:])
                raise RuntimeError('browser fixture failed')
            print(browser.stdout.strip())
            if mode=='fail': (base/'fail-start').unlink()
            else: stop_service()
except Exception as error:
    print(f'Activation fixture failed during {stage} ({type(error).__name__}).',file=sys.stderr)
    sys.exit(1)
finally:
    try:
        pid=json.loads((base/'service-state.json').read_text()).get('pid',0)
        executable=pathlib.Path(f'/proc/{pid}/exe').resolve(strict=True)
        if pid and executable.is_relative_to(base/'installs'):
            os.kill(pid,signal.SIGTERM)
            for _ in range(100):
                try:
                    if pathlib.Path(f'/proc/{pid}/stat').read_text().split(') ')[1][0]=='Z': break
                except (OSError, IndexError): break
                time.sleep(.03)
            else:
                if pathlib.Path(f'/proc/{pid}/exe').resolve(strict=True).is_relative_to(base/'installs'):
                    os.kill(pid,signal.SIGKILL)
    except (OSError, ValueError, json.JSONDecodeError): pass
    for child in reversed(children): stop(child)
    if browser_tmp: shutil.rmtree(browser_tmp)
    shutil.rmtree(base)
