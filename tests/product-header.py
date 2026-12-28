#!/usr/bin/env python3
"""Check the real Manager HTML response and unchanged owner/host gates."""
import http.client, os, pathlib, secrets, subprocess, sys, tempfile, urllib.parse

binary=pathlib.Path(os.environ['MANAGER_BIN']).resolve(strict=True)
os.umask(0o077)
with tempfile.TemporaryDirectory(prefix='manager-header-',dir=os.environ['TMPDIR']) as d:
 root=pathlib.Path(d); (root/'key').write_text(secrets.token_hex(32)+'\n'); (root/'owner-setup-required').touch()
 (root/'node.toml').write_text("id='local'\n"); (root/'fleet.toml').write_text(f"[[machine]]\nid='local'\nlocal='{root/'node.toml'}'\n")
 env={'HOME':d,'TMPDIR':d,'PATH':'/usr/bin:/bin','LANG':'C.UTF-8'}
 child=subprocess.Popen([str(binary),'serve',d,'--port','0'],env=env,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True)
 try:
  origin=child.stdout.readline().strip(); url=urllib.parse.urlsplit(origin); assert url.hostname=='127.0.0.1' and url.port
  def get(method,path,headers=None):
   conn=http.client.HTTPConnection(url.hostname,url.port,timeout=5)
   try:
    conn.request(method,path,headers=headers or {}); res=conn.getresponse(); body=res.read(); return res.status,dict((k.lower(),v) for k,v in res.getheaders()),body
   finally:conn.close()
  for method in ('GET','HEAD'):
   status,headers,_=get(method,'/'); assert status==200 and headers.get('x-soulsteads-product')=='manager' and headers['content-type'].startswith('text/html')
  status,headers,_=get('GET','/setup.js'); assert status==200 and 'x-soulsteads-product' not in headers
  status,_,_=get('GET','/api/fleet'); assert status==401
  status,_,_=get('GET','/',{'Host':'wrong.example'}); assert status==403
  print('PASS: real Manager HTML GET/HEAD identify manager; non-document assets and owner/host gates retain their behavior.')
 finally:
  child.terminate()
  try:child.wait(timeout=5)
  except subprocess.TimeoutExpired:child.kill();child.wait(timeout=5)
