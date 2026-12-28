#!/usr/bin/env python3
"""Disposable SSH Messaging settings and storage-recovery integration; no user service."""
import json, os, pathlib, pwd, secrets, shutil, socket, subprocess, tempfile, time, uuid

manager=pathlib.Path(os.environ['MANAGER_BIN']).resolve(strict=True)
base=pathlib.Path(tempfile.mkdtemp(prefix='manager-messaging-',dir=os.environ['TMPDIR'])).resolve(); os.chmod(base,0o700)
env={'HOME':str(base),'TMPDIR':str(base),'PATH':'/usr/bin:/bin','LANG':'C.UTF-8'}
children=[]
def run(*args,check=True,input=None): return subprocess.run([str(a) for a in args],input=input,text=True,capture_output=True,check=check,timeout=60,env=env)
def write(name,text):
    p=base/name; p.write_text(text); os.chmod(p,0o600); return p
def port():
    with socket.socket() as s: s.bind(('127.0.0.1',0)); return s.getsockname()[1]
def stop(p):
    if p.poll() is None:
        p.terminate()
        try:p.wait(timeout=5)
        except subprocess.TimeoutExpired:p.kill();p.wait(timeout=5)
try:
    for name in ('host','client'): run('/usr/bin/ssh-keygen','-q','-t','ed25519','-N','','-f',base/name)
    policy=base/'node.toml'; plan=run(manager,'remote-node-plan','remote','--helper',manager,'--policy',policy).stdout
    run('/bin/sh','-c',next(line for line in plan.splitlines() if line.startswith('(umask ')))
    authorization=next(line for line in plan.splitlines() if line.startswith('restrict,command='))
    authorized=write('authorized_keys',authorization.replace('SSH_PUBLIC_KEY',(base/'client.pub').read_text().strip()))
    source={'stateDir':'/synthetic/private-state','agents':[{'id':'dev','config':{'rateLimitSeconds':5,'telegram':{'token':'synthetic-private-token'},'acp':{'command':'synthetic-private-command'}}},{'id':'ops','config':{'botName':'opsbot','trigger':'!ops'}}]}
    config=write('messaging.json',json.dumps(source)+'\n')
    gateway=write('gateway.json','{"routes":{},"agents":{},"decision_model":null}\n')
    policy.write_text("id='remote'\n[product_config.messaging]\n"+f"path='{config}'\ninspect=true\nedit=true\n"+"[product_config.gateway]\n"+f"path='{gateway}'\ninspect=true\nedit=true\n")
    ssh_port=port(); user=pwd.getpwuid(os.getuid()).pw_name; hostkey=' '.join((base/'host.pub').read_text().split()[:2])
    write('known_hosts',f'[127.0.0.1]:{ssh_port} {hostkey}\n')
    write('ssh_config',f"Host fixture\n  HostName 127.0.0.1\n  Port {ssh_port}\n  User {user}\n  IdentityFile {base/'client'}\n  UserKnownHostsFile {base/'known_hosts'}\n")
    write('fleet.toml',"[[machine]]\nid='remote'\nssh='fixture'\n")
    key=secrets.token_hex(32);write('key',key);write('owner-setup-required','')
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
        if sshd.poll() is not None:raise RuntimeError('fixture SSH host exited')
        try:
            with socket.create_connection(('127.0.0.1',ssh_port),timeout=.1):break
        except OSError:time.sleep(.05)
    else:raise RuntimeError('fixture SSH host unavailable')
    def cli(*args,check=True):return run(manager,'product-settings',base,'remote','messaging',*args,check=check)
    raw=cli('inspect').stdout
    assert 'synthetic-private' not in raw and '/synthetic/private-state' not in raw
    revision=json.loads(raw)['revision']; changes=write('changes.json',json.dumps([{'field':'dev:rateLimitSeconds','value':{'kind':'integer','value':9}}]))
    reviewed=json.loads(cli('preview',revision,changes).stdout); cli('apply',reviewed['review'],changes)
    updated=json.loads(config.read_text()); assert updated['agents'][0]['config']['telegram']['token']=='synthetic-private-token'
    denied=write('denied.json',json.dumps([{'field':'dev:telegram.token','value':{'kind':'text','value':'not-permitted'}}]))
    assert cli('preview',json.loads(cli('inspect').stdout)['revision'],denied,check=False).returncode
    baseline=json.loads(config.read_text())
    profile=os.environ.get('TEST_PG_PROFILE'); scope='fixture-'+uuid.uuid4().hex
    args=('postgres','--profile',profile,'--scope',scope) if profile else ('sqlite',)
    saved=json.loads(cli('storage',*args,'--json').stdout)
    status=json.loads(cli('storage',*args,'--json','--confirm',saved['confirmation']).stdout)
    assert status['backend']==('postgresql' if profile else 'sqlite')
    changed=json.loads(config.read_text()); changed['agents']=[changed['agents'][0]]; config.write_text(json.dumps(changed)+'\n')
    status=json.loads(cli('storage','status','--json').stdout)
    assert status['reset_required'] is True and 'ops:' not in json.dumps(status)
    assert cli('storage','sync','--json',check=False).returncode
    reset=json.loads(cli('storage','sqlite','--json').stdout)
    assert reset['action']=='reset' and 'ops:' not in json.dumps(reset) and 'synthetic-private' not in json.dumps(reset)
    status=json.loads(cli('storage','sqlite','--json','--confirm',reset['confirmation']).stdout)
    assert status['backend']=='sqlite' and not status.get('reset_required',False)
    if profile:
        # A second independent instance with the original fields joins the unchanged shared copy.
        other=base/'other';other.mkdir(mode=0o700)
        other_config=other/'messaging.json';other_config.write_text(json.dumps(baseline)+'\n');os.chmod(other_config,0o600)
        other_policy=other/'node.toml';other_policy.write_text("id='local'\n[product_config.messaging]\n"+f"path='{other_config}'\ninspect=true\nedit=true\n");os.chmod(other_policy,0o600)
        other_fleet=other/'fleet.toml';other_fleet.write_text("[[machine]]\nid='local'\nlocal="+json.dumps(str(other_policy))+"\n");os.chmod(other_fleet,0o600)
        def second(*args): return json.loads(run(manager,'product-settings',other,'local','messaging',*args).stdout)
        joined=second('storage','postgres','--profile',profile,'--scope',scope,'--json')
        assert joined['action']=='join' and joined['stored_changes']==[]
        assert second('storage','postgres','--profile',profile,'--scope',scope,'--json','--confirm',joined['confirmation'])['backend']=='postgresql'
    changed['agents'].append({'id':'qa','config':{'botName':'{env:VERY_PRIVATE_REFERENCE}'}}); config.write_text(json.dumps(changed)+'\n')
    assert json.loads(cli('storage','status','--json').stdout)['reset_required'] is True
    console=subprocess.Popen([str(manager),'serve',str(base),'--port','0'],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True);children.append(console)
    origin=console.stdout.readline().strip();assert origin.startswith('http://127.0.0.1:')
    browser_env=dict(env,NODE_PATH=os.environ['NODE_PATH'],CHROMIUM=os.environ['CHROMIUM'],CHROMIUM_NO_SANDBOX=os.environ.get('CHROMIUM_NO_SANDBOX','0'),TMPDIR='/tmp')
    node=shutil.which('node') or '/home/linuxbrew/.linuxbrew/bin/node'
    browser=subprocess.run([node,str(pathlib.Path(__file__).with_name('messaging-settings-live.cjs')),origin],input=key+'\n',env=browser_env,capture_output=True,text=True,timeout=100)
    if browser.returncode:raise RuntimeError(browser.stdout+browser.stderr)
    after=json.loads(config.read_text());assert after['agents'][0]['config']['rateLimitSeconds']==18
    assert after['agents'][0]['config']['telegram']['token']=='synthetic-private-token' and after['agents'][0]['config']['acp']['command']=='synthetic-private-command'
    assert after['agents'][1]['config']['botName']=='{env:VERY_PRIVATE_REFERENCE}'
    print('Restricted SSH Messaging: private-field omission, safe edits and changed-field recovery passed.')
    if profile:print('PostgreSQL shared copy remained joinable from an independent instance after local reset.')
    print(browser.stdout.strip())
finally:
    for child in reversed(children):stop(child)
    shutil.rmtree(base)
