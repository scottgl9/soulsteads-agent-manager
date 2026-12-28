#!/usr/bin/env python3
"""Fresh local launcher exchange and existing manual enrollment boundaries."""
import html, http.client, json, os, pathlib, re, secrets, socket, subprocess, sys, tempfile, time, urllib.parse
binary = pathlib.Path(sys.argv[1]).resolve()
os.umask(0o077)
with tempfile.TemporaryDirectory() as tmp:
 root = pathlib.Path(tmp)
 (root/'key').write_text(secrets.token_hex(32)+'\n')
 (root/'owner-enrollment-required').touch()
 (root/'node.toml').write_text("id='local'\n")
 (root/'fleet.toml').write_text("[[machine]]\nid='local'\nlocal='"+str(root/'node.toml')+"'\n")
 with socket.socket() as sock:
  sock.bind(('127.0.0.1', 0)); port = sock.getsockname()[1]
 subprocess.run([str(binary),'account-local-setup',str(root),'--port',str(port)],check=True)
 launcher=(root/'open-setup.html').read_text()
 m=re.search(r'name=["\']ticket["\'][^>]*value=["\']([^"\']+)',launcher)
 if not m: m=re.search(r'value=["\']([^"\']+)["\'][^>]*name=["\']ticket["\']',launcher)
 assert m, 'ticket form missing'
 ticket=html.unescape(m.group(1)); assert len(ticket)>=32
 server=subprocess.Popen([str(binary),'serve',str(root),'--port',str(port)],stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
 def req(method,path,body=None,headers=None):
  c=http.client.HTTPConnection('127.0.0.1',port,timeout=5);c.request(method,path,body,headers or {});r=c.getresponse();data=r.read();out=(r.status,dict(r.getheaders()),data);c.close();return out
 try:
  for i in range(100):
   try: status,_,_=req('GET','/api/owner');break
   except OSError:time.sleep(.05)
  else:raise RuntimeError('server did not start')
  assert status==200
  form=urllib.parse.urlencode({'ticket':ticket}); heads={'Origin':'null','Content-Type':'application/x-www-form-urlencoded'}
  for path,h in [('/setup/open?x=1',heads),('/setup/open',{'Origin':'http://evil.invalid','Content-Type':'application/x-www-form-urlencoded'}),('/setup/open',{'Origin':'null','Content-Type':'application/json'})]:
   assert req('POST',path,form,h)[0] == 403
  status,headers,page=req('POST','/setup/open',form,heads)
  assert status==200 and b'Create your account' in page and ticket.encode() not in page
  m=re.search(rb'id="grant" value="([a-f0-9]{64})"',page);assert m
  assert req('POST','/setup/open',form,heads)[0] != 200
  data=json.dumps({'username':'localowner','password':'a long private password'});h={'Origin':f'http://127.0.0.1:{port}','Content-Type':'application/json','Authorization':'Bearer '+m.group(1).decode()}
  assert req('POST','/api/owner/setup',data,h)[0] == 200
  assert req('POST','/api/owner/setup',data,h)[0] != 200
  login=json.dumps({'username':'localowner','password':'a long private password'});h={'Origin':f'http://127.0.0.1:{port}','Content-Type':'application/json'}
  assert req('POST','/api/owner/login',login,h)[0] == 200
  print('PASS fresh launcher, hostile requests, single-use exchange, account creation and login')
 finally:
  server.terminate();server.wait(timeout=10)
