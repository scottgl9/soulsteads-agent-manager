"""Host-reviewed grants against disposable Router, Workboard and Skillstore settings."""
import json,os
from pathlib import Path
import shlex,socket,subprocess,sys,tempfile,time,urllib.request
manager=Path(os.environ.get('MANAGER_BIN','target/debug/soulsteads-agent-manager')).resolve()
workspace=Path(__file__).resolve().parents[2]
router=Path(os.environ.get('ROUTER_BIN',workspace/'soulsteads-model-router/target/debug/soulsteads-router')).resolve()
workboard=Path(os.environ.get('WORKBOARD_BIN',workspace/'soulsteads-agent-workboard/target/debug/soulsteads-workboard')).resolve()
skill_src=workspace/'soulsteads-agent-skillstore/src'
os.umask(0o077)
children=[]
def reserve():
 s=socket.socket();s.bind(('127.0.0.1',0));return s
with tempfile.TemporaryDirectory(prefix='manager-product-grants-',dir=os.environ.get('TMPDIR')) as d:
 root=Path(d).resolve();env=dict(os.environ,HOME=str(root),PYTHONPATH=str(skill_src));policy=root/'node.toml';policy.write_text("id='local'\n# owner comment\n")
 (root/'fleet.toml').write_text("[[machine]]\nid='local'\nlocal="+json.dumps(str(policy))+"\n");(root/'key').write_text('a'*64+'\n')
 sockets=[reserve() for _ in range(5)];ports=[s.getsockname()[1] for s in sockets]
 route=root/'router';subprocess.run([router,'setup','init',route,'--port',str(ports[0])],check=True,capture_output=True,env=env)
 registry=root/'registry';subprocess.run([sys.executable,'-m','skillstore','init',registry,'--reviewer','fixture'],check=True,capture_output=True,env=env)
 board_settings=root/'workboard.json';board_settings.write_text(json.dumps({'schema_version':1,'product':'workboard','listen_port':ports[1]})+'\n')
 skill_settings=root/'skillstore.json';skill_settings.write_text(json.dumps({'schema_version':1,'product':'skillstore','listen_port':ports[2]})+'\n')
 for s in sockets:s.close()
 def run(*args,ok=True):
  r=subprocess.run([str(a) for a in args],env=env,text=True,capture_output=True,timeout=40)
  if ok:assert r.returncode==0,(args,r.stderr)
  return r
 def wait(port):
  for _ in range(100):
   try:
    with urllib.request.urlopen(f'http://127.0.0.1:{port}/',timeout=.2) as r:
     if r.status==200:return
   except OSError:time.sleep(.05)
  raise AssertionError('disposable service did not respond')
 def start(cmd,port):
  p=subprocess.Popen([str(x) for x in cmd],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL);children.append(p);wait(port);return p
 def stop(p):p.terminate();p.wait(timeout=10)
 try:
  board_cmd=[workboard,'web','--db',root/'board.sqlite','--web-settings',board_settings]
  skill_cmd=[sys.executable,'-m','skillstore','--store',registry,'serve','--web-settings',skill_settings,'--private-read']
  board=start(board_cmd,ports[1]);skill=start(skill_cmd,ports[2])
  fixtures=[('router',route/'config.yaml','refresh_seconds',90),('workboard',board_settings,'listen_port',ports[3]),('skillstore',skill_settings,'listen_port',ports[4])]
  for product,settings,field,new in fixtures:
   before=policy.read_bytes();saved=settings.read_bytes()
   preview=run(manager,'grant-product-settings',product,'local',policy,settings,'--edit').stdout
   assert 'No files changed' in preview and 'Supported fields:' in preview
   assert policy.read_bytes()==before and settings.read_bytes()==saved
   command=shlex.split(preview.splitlines()[-1]);assert command[0]==str(manager)
   wrong=command.copy();wrong[2]='messaging' if product!='messaging' else 'router'
   assert run(*wrong,ok=False).returncode!=0 and policy.read_bytes()==before
   settings.write_bytes(saved+b'\n');assert run(*command,ok=False).returncode!=0 and policy.read_bytes()==before
   settings.write_bytes(saved);preview=run(manager,'grant-product-settings',product,'local',policy,settings,'--edit').stdout;command=shlex.split(preview.splitlines()[-1])
   assert 'verified' in run(*command).stdout and run(*command,ok=False).returncode!=0
   inspect=json.loads(run(manager,'product-settings',root,'local',product,'inspect').stdout);assert inspect['editable'] is True
   change=root/'changes.json';change.write_text(json.dumps([{'field':field,'value':{'kind':'integer','value':new}}]))
   review=json.loads(run(manager,'product-settings',root,'local',product,'preview',inspect['revision'],change).stdout)
   assert json.loads(run(manager,'product-settings',root,'local',product,'apply',review['review'],change).stdout)['type']=='applied'
   after=json.loads(run(manager,'product-settings',root,'local',product,'inspect').stdout)
   assert next(x for x in after['snapshot']['fields'] if x['id']==field)['value']['value']==new
  assert run(manager,'grant-product-settings','manager','local',policy,board_settings,ok=False).returncode!=0
  assert run(manager,'grant-product-settings','chat-connector','local',policy,board_settings,ok=False).returncode!=0
  assert '# owner comment' in policy.read_text()
  run(router,'--check-config',route/'config.yaml')
  stop(board);stop(skill);board=start(board_cmd,ports[3]);skill=start(skill_cmd,ports[4])
  print('PASS real Router policy and Workboard/Skillstore listeners: reviewed host grants, stale/wrong-product refusal, edited settings and restart/readback')
 finally:
  for p in reversed(children):
   if p.poll() is None:stop(p)
