"""Check Manager CLI parsing without touching a user service or desktop."""
import os
from pathlib import Path
import subprocess,sys,tempfile
binary=str(Path(sys.argv[1] if len(sys.argv)>1 else 'target/debug/soulsteads-agent-manager').resolve())
with tempfile.TemporaryDirectory(prefix='manager-cli-') as home:
 env=dict(os.environ,HOME=home);env.pop('DISPLAY',None);env.pop('WAYLAND_DISPLAY',None)
 def run(*args):return subprocess.run([binary,*args],env=env,capture_output=True,text=True,timeout=10)
 assert run('app','--help').returncode==0
 for args in [('app','--port','0'),('app','--port','1234','--port','2345'),('app','--open-setup','relative/open-setup.html'),('app','--unknown'),('service','uninstall'),('service','status','--bogus')]:
  assert run(*args).returncode!=0,args
 print('PASS Manager app/service CLI parsing without service-manager effects')
