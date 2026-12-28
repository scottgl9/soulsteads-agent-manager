"""Host-owned Messaging grant review and exact approved application."""
import hashlib,json,os
from pathlib import Path
import shlex,shutil,socket,subprocess,sys,tempfile
manager=Path(os.environ.get('MANAGER_BIN','target/debug/soulsteads-agent-manager')).resolve()
messaging=Path(os.environ.get('MESSAGING_BIN','../soulsteads-agent-messaging/target/debug/soulsteads-messaging')).resolve()
os.umask(0o077)
with tempfile.TemporaryDirectory(prefix='manager-grant-review-') as d:
 root=Path(d).resolve();env=dict(os.environ,HOME=str(root),PATH=str(root/'bin')+':/usr/bin:/bin');(root/'bin').mkdir()
 source=Path(__file__).resolve().parents[2]/'soulsteads-agent-messaging/tests/fixtures/workspace-quickstart-codex.py'
 shutil.copy(source,root/'bin/codex');(root/'bin/codex').chmod(0o700)
 with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
 workspace=root/"Workspace 'quoted' \\ files";subprocess.run([messaging,'workspace','setup','--prepare','--directory',workspace,'--backend','codex','--port',str(port)],env=env,check=True,capture_output=True)
 settings=workspace/'workspace.json';original=settings.read_bytes();policy=root/'node.toml';policy.write_text("id='local'\n# preserve this comment\n")
 (root/'fleet.toml').write_text("[[machine]]\nid='local'\nlocal="+json.dumps(str(policy))+"\n");(root/'key').write_text('a'*64+'\n')
 def run(*args,ok=True):
  result=subprocess.run([str(manager),*map(str,args)],env=env,text=True,capture_output=True,timeout=30)
  if ok: assert result.returncode==0,result.stderr
  return result
 def preview(edit=True):
  args=['grant-messaging-settings','local',policy,settings]+(['--edit'] if edit else [])
  result=run(*args);assert 'No files changed' in result.stdout and 'Message cooldown' in result.stdout
  command=shlex.split(result.stdout.splitlines()[-1]);assert command[0]==str(manager);return command[1:]
 command=preview();assert settings.read_bytes()==original and policy.read_text()=="id='local'\n# preserve this comment\n"
 alternate=root/'other.toml';alternate.write_bytes(policy.read_bytes())
 wrong_policy=command.copy();wrong_policy[wrong_policy.index(str(policy))]=str(alternate)
 assert run(*wrong_policy,ok=False).returncode!=0 and alternate.read_bytes()==policy.read_bytes()
 alias=root/'workspace-alias.json';alias.symlink_to(settings)
 wrong_target=command.copy();wrong_target[wrong_target.index(str(settings))]=str(alias)
 assert run(*wrong_target,ok=False).returncode!=0
 settings.write_bytes(original+b'\n');assert run(*command,ok=False).returncode!=0 and '[product_config' not in policy.read_text()
 settings.write_bytes(original);command=preview()
 changed=command.copy();changed.remove('--edit');assert run(*changed,ok=False).returncode!=0
 policy.write_text(policy.read_text()+'# host changed policy\n');assert run(*command,ok=False).returncode!=0
 command=preview();result=run(*command);assert 'applied' in result.stdout and 'verified' in result.stdout
 assert '# preserve this comment' in policy.read_text() and settings.read_bytes()==original
 assert run(*command,ok=False).returncode!=0
 inspect=json.loads(run('product-settings',root,'local','messaging','inspect').stdout);assert inspect['editable'] is True
 field=next(x for x in inspect['snapshot']['fields'] if x['id'].endswith(':rateLimitSeconds'));old=field['value']['value'];new=old+1 if old<field['constraint']['max'] else old-1
 changes=root/'changes.json';changes.write_text(json.dumps([{'field':field['id'],'value':{'kind':'integer','value':new}}]))
 review=json.loads(run('product-settings',root,'local','messaging','preview',inspect['revision'],changes).stdout)
 assert json.loads(run('product-settings',root,'local','messaging','apply',review['review'],changes).stdout)['type']=='applied'
 readback=json.loads(run('product-settings',root,'local','messaging','inspect').stdout)
 assert next(x for x in readback['snapshot']['fields'] if x['id']==field['id'])['value']['value']==new
 print('PASS reviewed host Messaging grant, stale and permission refusal, reviewed edit and readback')
