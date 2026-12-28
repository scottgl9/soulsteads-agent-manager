"""Check Manager app port and one-use launcher selection without a desktop."""
import os
from pathlib import Path
import secrets,shutil,socket,subprocess,sys,tempfile
binary=Path(sys.argv[1] if len(sys.argv)>1 else 'target/debug/soulsteads-agent-manager').resolve()
os.umask(0o077)
with tempfile.TemporaryDirectory(prefix='manager-app-') as d:
 home=Path(d).resolve();root=home/'.soulsteads/manager';root.mkdir(parents=True);bin=home/'bin';bin.mkdir()
 exe=bin/'soulsteads-agent-manager';shutil.copyfile(binary,exe);exe.chmod(0o700)
 user_bin=home/'.soulsteads/bin';user_bin.mkdir()
 desktop=user_bin/'soulsteads-manager-desktop';desktop.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n');desktop.chmod(0o700)
 with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
 (root/'key').write_text(secrets.token_hex(32));(root/'owner-enrollment-required').touch()
 (root/'node.toml').write_text("id='local'\n[[resource]]\nid='console'\nkind='manager'\nport="+str(port)+"\n")
 (root/'fleet.toml').write_text("[[machine]]\nid='local'\nlocal='"+str(root/'node.toml')+"'\n")
 env=dict(os.environ,HOME=str(home),DISPLAY=':99',XDG_CONFIG_HOME=str(home/'.config'))
 subprocess.run([exe,'account-local-setup',root,'--port',str(port)],check=True,env=env)
 def run(*args):return subprocess.run([exe,'app',*args],env=env,capture_output=True,text=True,timeout=10)
 result=run();assert result.returncode==0 and result.stdout.splitlines()==['--port',str(port),'--open-setup',str(root/'open-setup.html')],result.stderr
 other=port+1 if port<65535 else port-1
 result=run('--port',str(other));assert result.returncode==0 and result.stdout.splitlines()==['--port',str(other)]
 assert run('--port',str(other),'--open-setup',str(root/'open-setup.html')).returncode!=0
 legacy=home/'.config/soulsteads/desktop/manager.port';legacy.parent.mkdir(parents=True);legacy.write_text('invalid legacy preference\n')
 assert run().stdout.splitlines()==['--port',str(port),'--open-setup',str(root/'open-setup.html')]
 preference=root/'desktop.port';preference.write_text(str(other)+'\n')
 result=run();assert result.returncode==0 and result.stdout.splitlines()==['--port',str(other)]
 assert run('--open-setup',str(root/'open-setup.html')).returncode!=0
 preference.write_text(str(port));assert run().stdout.splitlines()==['--port',str(port),'--open-setup',str(root/'open-setup.html')]
 preference.write_text(str(other))
 result=run('--port',str(port));assert result.returncode==0 and result.stdout.splitlines()==['--port',str(port),'--open-setup',str(root/'open-setup.html')]
 preference.write_text('not-a-port');assert run().returncode!=0
 assert run('--port',str(port)).returncode==0
 print('PASS Manager custom port, automatic matching launcher, and mismatch refusal')
