#!/usr/bin/env python3
"""Disposable Workboard + Manager loopback qualification; no user service or personal state."""
import json, os, pathlib, re, secrets, select, shlex, shutil, socket, subprocess, tempfile, time, urllib.request

manager = pathlib.Path(os.environ['MANAGER_BIN']).resolve(strict=True)
workboard = pathlib.Path(os.environ['WORKBOARD_BIN']).resolve(strict=True)
root = pathlib.Path(tempfile.mkdtemp(prefix='manager-workboard-', dir=os.environ['TMPDIR'])).resolve()
os.chmod(root, 0o700)
env = {'HOME': str(root), 'TMPDIR': str(root), 'PATH': '/usr/bin:/bin', 'LANG': 'C.UTF-8'}
children = []
def run(*args, check=True, input=None):
    return subprocess.run([str(a) for a in args], input=input, text=True, capture_output=True, check=check, timeout=30, env=env)
def write(name, text):
    path = root / name; path.write_text(text); os.chmod(path, 0o600); return path
def reserve_port():
    sock = socket.socket(); sock.bind(('127.0.0.1', 0)); return sock
def wait_http(port):
    for _ in range(120):
        try:
            with urllib.request.urlopen(f'http://127.0.0.1:{port}/', timeout=.3) as reply:
                if reply.status == 200: return
        except (OSError, TimeoutError): time.sleep(.05)
    raise RuntimeError('disposable Workboard did not become available')
def stop(process):
    if process.poll() is None:
        process.terminate()
        try: process.wait(timeout=5)
        except subprocess.TimeoutExpired: process.kill(); process.wait(timeout=5)
def launch():
    process = subprocess.Popen([str(workboard), 'web', '--db', str(root/'board.sqlite'), '--web-settings', str(settings)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    children.append(process); return process
def inventory():
    return json.loads(run(manager, 'node', policy, input=json.dumps({'op':'inventory','node':'local'})).stdout)['resources']
try:
    reservations = [reserve_port() for _ in range(3)]
    first, second, third = [sock.getsockname()[1] for sock in reservations]
    settings = write('workboard.json', json.dumps({'schema_version':1, 'product':'workboard', 'listen_port':first})+'\n')
    policy = write('node.toml', "id='local'\n")
    write('fleet.toml', "[[machine]]\nid='local'\nlocal=" + json.dumps(str(policy)) + "\n")
    key = secrets.token_hex(32); write('key', key); write('owner-setup-required', '')
    assert inventory() == []
    reservations[0].close()
    board = launch(); wait_http(first)
    run(manager, 'settings-add-component', root, '--node', 'local', '--id', 'board', '--kind', 'workboard', '--port', first)
    item = inventory()[0]; assert item['listening'] is True and item['actions'] == []
    refused = json.loads(run(manager, 'node', policy, input=json.dumps({'op':'act','node':'local','id':'board','action':'restart','revision':item['revision']})).stdout)
    assert refused['outcome'] == 'refused' and inventory()[0]['listening'] is True
    console = subprocess.Popen([str(manager), 'serve', str(root), '--port', '0'], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    children.append(console); origin = console.stdout.readline().strip(); assert origin.startswith('http://127.0.0.1:')
    browser_env = dict(env, NODE_PATH=os.environ['NODE_PATH'], CHROMIUM=os.environ['CHROMIUM'], CHROMIUM_NO_SANDBOX=os.environ.get('CHROMIUM_NO_SANDBOX','0'), SCREENSHOT_DIR=os.environ.get('SCREENSHOT_DIR',''), TMPDIR='/tmp')
    node = shutil.which('node') or '/home/linuxbrew/.linuxbrew/bin/node'
    browser = subprocess.Popen([node, str(pathlib.Path(__file__).with_name('workboard-live.cjs')), origin, str(second), str(third)], env=browser_env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
    children.append(browser)
    browser.stdin.write(key + '\n'); browser.stdin.flush()
    def browser_step(expected, command=None):
        if command:
            browser.stdin.write(command + '\n'); browser.stdin.flush()
        ready, _, _ = select.select([browser.stdout], [], [], 30)
        if not ready:
            raise RuntimeError('browser fixture timed out')
        line = browser.stdout.readline().strip()
        if line != expected:
            stop(browser)
            raise RuntimeError('browser fixture did not reach ' + expected + ': ' + line + browser.stderr.read())
    browser_step('NO_GRANT')
    preview = run(manager, 'grant-product-settings', 'workboard', 'local', policy, settings, '--edit').stdout
    assert 'No files changed' in preview and 'Loopback web port' in preview
    command = shlex.split(preview.splitlines()[-1]); assert command[0] == str(manager)
    assert 'verified' in run(*command).stdout
    result = json.loads(run(manager, 'product-settings', root, 'local', 'workboard', 'inspect').stdout)
    assert result['snapshot']['fields'][0]['value']['value'] == first
    changes = write('changes.json', json.dumps([{'field':'listen_port','value':{'kind':'integer','value':second}}]))
    reviewed = json.loads(run(manager, 'product-settings', root, 'local', 'workboard', 'preview', result['revision'], changes).stdout)
    assert reviewed['snapshot']['fields'][0]['value']['value'] == second
    run(manager, 'product-settings', root, 'local', 'workboard', 'apply', reviewed['review'], changes)
    assert json.loads(settings.read_text())['listen_port'] == second
    assert inventory()[0]['listening'] is True  # The foreground process has not restarted.
    browser_step('READY', 'enrolled')
    assert json.loads(settings.read_text())['listen_port'] == third
    assert inventory()[0]['listening'] is True  # The running product still uses its original listener.
    stop(board)
    assert inventory()[0]['listening'] is False
    browser_step('OFFLINE', 'offline')
    reservations[2].close()
    board = launch(); wait_http(third)
    assert inventory()[0]['listening'] is False  # The separately enrolled observation remains explicit.
    doc = json.loads(run(manager, 'settings-show', root, 'node:local').stdout)
    updated, count = re.subn(r'(?m)^(port\s*=\s*)'+str(first)+r'\s*$', r'\g<1>'+str(third), doc['text'])
    assert count == 1
    edit = write('policy-update.toml', updated)
    run(manager, 'settings-save', root, 'node:local', edit, '--expected-revision', doc['revision'], '--port', origin.rsplit(':',1)[1])
    item = inventory()[0]; assert item['listening'] is True and item['actions'] == []
    browser_step('ONLINE', 'online')
    browser.stdin.close(); assert browser.wait(timeout=10) == 0
    print('Live Workboard: explicit enrollment, CLI and browser edits, ungranted restart refusal, manual restart, offline observation and re-enrolled port passed.')
    print('Mobile Manager explained the missing grant and displayed TCP unavailable and TCP open after reconnection.')
finally:
    for sock in locals().get('reservations', []): sock.close()
    for child in reversed(children): stop(child)
    shutil.rmtree(root)
