import os,pathlib,secrets,socket,subprocess,sys,tempfile,time
os.umask(0o077)
bin=pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'target/debug/soulsteads-agent-manager').resolve()
with tempfile.TemporaryDirectory() as d:
 root=pathlib.Path(d);(root/'key').write_text(secrets.token_hex(32));(root/'owner-enrollment-required').touch();(root/'node.toml').write_text("id='local'\n");(root/'fleet.toml').write_text("[[machine]]\nid='local'\nlocal='"+str(root/'node.toml')+"'\n")
 with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
 subprocess.run([bin,'account-local-setup',root,'--port',str(port)],check=True)
 p=subprocess.Popen([bin,'serve',root,'--port',str(port)],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
 try:
  for _ in range(100):
   try:
    with socket.create_connection(('127.0.0.1',port),timeout=.2):break
   except OSError:time.sleep(.05)
  subprocess.run(['node',pathlib.Path(__file__).with_suffix('.cjs'),root],check=True,timeout=45)
 finally:p.terminate();p.wait()
