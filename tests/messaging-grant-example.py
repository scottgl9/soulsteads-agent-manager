#!/usr/bin/env python3
"""Real prepared Workspace, private local/SSH grants, and browser onboarding."""
import hashlib, json, os, pathlib, pwd, secrets, select, shlex, shutil, socket, subprocess, sys, tempfile, time, tomllib

manager=pathlib.Path(os.environ['MANAGER_BIN']).resolve(strict=True)
messaging=pathlib.Path(os.environ['MESSAGING_BIN']).resolve(strict=True)
base=pathlib.Path(tempfile.mkdtemp(prefix='messaging-grant-',dir=os.environ['TMPDIR'])).resolve(); os.chmod(base,0o700)
browser_tmp=tempfile.mkdtemp(prefix='mg-',dir='/tmp')
env={'HOME':str(base),'TMPDIR':str(base),'PATH':'/usr/bin:/bin','LANG':'C.UTF-8'}
children=[]; stage='setup'
def run(*args,check=True,input=None): return subprocess.run([str(a) for a in args],input=input,text=True,capture_output=True,check=check,timeout=60,env=env)
def write(name,text):
 p=base/name; p.write_text(text); p.chmod(0o600); return p
def port():
 with socket.socket() as s:s.bind(('127.0.0.1',0));return s.getsockname()[1]
def stop(p):
 if p.poll() is None:
  p.terminate()
  try:p.wait(timeout=5)
  except subprocess.TimeoutExpired:p.kill();p.wait(timeout=5)
def digest(p): return hashlib.sha256(p.read_bytes()).hexdigest()
try:
 bindir=base/'bin';bindir.mkdir(mode=0o700)
 shutil.copy(pathlib.Path(__file__).resolve().parents[2]/'soulsteads-agent-messaging/tests/fixtures/workspace-quickstart-codex.py',bindir/'codex');(bindir/'codex').chmod(0o700)
 env['PATH']=str(bindir)+':/usr/bin:/bin'
 workspace=base/'Workspace "quoted" \\ files'
 run(messaging,'workspace','setup','--prepare','--directory',workspace,'--backend','codex','--port',port())
 config=workspace/'workspace.json'; initial=json.loads(config.read_text()); initial['synthetic_private']='DO_NOT_SHOW_PRIVATE'; config.write_text(json.dumps(initial)+'\n');config.chmod(0o600)
 local=write('local.toml',"id='local'\n"); remote=base/'remote.toml'
 for name in ('host','client'): run('/usr/bin/ssh-keygen','-q','-t','ed25519','-N','','-f',base/name)
 plan=run(manager,'remote-node-plan','remote','--helper',manager,'--policy',remote).stdout
 run('/bin/sh','-c',next(line for line in plan.splitlines() if line.startswith('(umask ')))
 auth=next(line for line in plan.splitlines() if line.startswith('restrict,command=')); authorized=write('authorized_keys',auth.replace('SSH_PUBLIC_KEY',(base/'client.pub').read_text().strip()))
 ssh_port=port(); user=pwd.getpwuid(os.getuid()).pw_name; hostkey=' '.join((base/'host.pub').read_text().split()[:2])
 known=write('known_hosts',f'[127.0.0.1]:{ssh_port} {hostkey}\n')
 write('ssh_config',f"Host fixture\n HostName 127.0.0.1\n Port {ssh_port}\n User {user}\n IdentityFile {base/'client'}\n UserKnownHostsFile {known}\n")
 write('fleet.toml',f"[[machine]]\nid='local'\nlocal={json.dumps(str(local))}\n[[machine]]\nid='remote'\nssh='fixture'\n")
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
 sshd=subprocess.Popen(['/usr/sbin/sshd','-D','-e','-f',str(sshd_config)],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE);children.append(sshd)
 for _ in range(100):
  if sshd.poll() is not None:raise RuntimeError('loopback SSH host exited')
  try:
   with socket.create_connection(('127.0.0.1',ssh_port),timeout=.1):break
  except OSError:time.sleep(.05)
 else:raise RuntimeError('loopback SSH host unavailable')
 def inspect(node,check=True):return run(manager,'product-settings',base,node,'messaging','inspect',check=check)
 def example(node,policy):
  result=run(manager,'check-policy',node,policy,'--messaging-settings-example',config).stdout
  assert 'DO_NOT_SHOW_PRIVATE' not in result and 'local · Message cooldown' in result
  snippet=result.split('Read-only example; no files were changed:\n',1)[1].split('\n\n',1)[0]
  grant=tomllib.loads(snippet)['product_config']['messaging']
  assert grant=={'path':str(config),'inspect':True,'edit':False}
  return snippet+'\n'
 def grant(policy, edit=False):
  result=run(manager,'grant-messaging-settings',policy.stem,policy,config,*(['--edit'] if edit else []))
  assert 'No files changed' in result.stdout and 'Message cooldown' in result.stdout
  command=shlex.split(result.stdout.splitlines()[-1]); assert command[0]==str(manager)
  assert 'applied' in run(*command).stdout
 stage='missing grant and non-writing example'
 before=digest(config); policy_before={p:digest(p) for p in (local,remote)}
 assert inspect('local',False).returncode and inspect('remote',False).returncode
 examples={local:example('local',local),remote:example('remote',remote)}
 assert digest(config)==before and all(digest(p)==policy_before[p] for p in (local,remote))
 console=subprocess.Popen([str(manager),'serve',str(base),'--port','0'],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True);children.append(console)
 origin=console.stdout.readline().strip();assert origin.startswith('http://127.0.0.1:')
 browser_env=dict(env,TMPDIR=browser_tmp,NODE_PATH=os.environ['NODE_PATH'],CHROMIUM=os.environ['CHROMIUM'],CHROMIUM_NO_SANDBOX=os.environ.get('CHROMIUM_NO_SANDBOX','0'))
 node=shutil.which('node') or '/home/linuxbrew/.linuxbrew/bin/node'
 for index,width in enumerate((390,1280)):
  stage=f'browser {width} missing grant'
  for p in (local,remote):p.write_text(f"id='{p.stem}'\n")
  browser=subprocess.Popen([node,str(pathlib.Path(__file__).with_suffix('.cjs')),origin,'yes' if index==0 else 'no',str(width)],env=browser_env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,bufsize=1);children.append(browser)
  browser.stdin.write(key+'\n');browser.stdin.flush()
  def step(expected,send=None):
   if send:browser.stdin.write(send+'\n');browser.stdin.flush()
   ready,_,_=select.select([browser.stdout],[],[],60)
   if not ready or browser.stdout.readline().strip()!=expected:raise RuntimeError('browser did not reach expected stage')
  step('MISSING')
  stage=f'browser {width} read-only recovery'
  for p in (local,remote):
   p.write_text(f"id='{p.stem}'\n");grant(p);run(manager,'check-policy',p.stem,p)
  step('RECOVERED','ready');browser.stdin.close();assert browser.wait(timeout=10)==0
  print(f'Browser {width}px: local and SSH missing-grant guidance and read-only recovery passed.')
 stage='reviewed edit and stale refusal'
 for p in (local,remote):
  p.write_text(f"id='{p.stem}'\n");grant(p,edit=True)
 def cli(node,*args,check=True):return run(manager,'product-settings',base,node,'messaging',*args,check=check)
 observed=json.loads(inspect('remote').stdout); field=next(f for f in observed['snapshot']['fields'] if f['id'].endswith(':rateLimitSeconds'))
 old=field['value']['value']; new=old+1 if old<field['constraint']['max'] else old-1
 changes=write('changes.json',json.dumps([{'field':field['id'],'value':{'kind':'integer','value':new}}]))
 preview=json.loads(cli('remote','preview',observed['revision'],changes).stdout)
 config.write_text(config.read_text()+'\n'); after_external=digest(config)
 assert cli('remote','apply',preview['review'],changes,check=False).returncode and digest(config)==after_external
 observed=json.loads(inspect('remote').stdout);preview=json.loads(cli('remote','preview',observed['revision'],changes).stdout)
 assert json.loads(cli('remote','apply',preview['review'],changes).stdout)['type']=='applied'
 final=json.loads(inspect('local').stdout); assert next(f for f in final['snapshot']['fields'] if f['id']==field['id'])['value']['value']==new
 assert json.loads(config.read_text())['synthetic_private']=='DO_NOT_SHOW_PRIVATE'
 print('Real Workspace CLI: local and SSH missing grant, private read-only example, stale refusal, fresh reviewed edit and readback passed.')
except Exception as error:
 print(f'Messaging grant fixture failed during {stage} ({type(error).__name__}).',file=sys.stderr);sys.exit(1)
finally:
 for child in reversed(children):stop(child)
 shutil.rmtree(browser_tmp);shutil.rmtree(base)
