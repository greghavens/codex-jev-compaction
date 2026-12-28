"""Exercise the CLI's real checkpoint using synthetic text and a local model stub."""
import json, os, pathlib, shutil, subprocess, sys, tempfile, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

automatic = '--auto' in sys.argv
requests = []
class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        requests.append(body)
        msg = dict(type='message', role='assistant', id='msg_1', content=[dict(type='output_text',text='OK')])
        events = [('response.created',dict(response=dict(id='r1'))),
                  ('response.output_item.done',dict(item=msg,output_index=0)),
                  ('response.completed',dict(response=dict(id='r1',status='completed',output=[msg],usage=dict(input_tokens=200,output_tokens=2,total_tokens=202))))]
        self.send_response(200)
        self.send_header("Content-Type","text/event-stream")
        self.end_headers()
        for typ,fields in events:
            self.wfile.write(f'event: {typ}\ndata: {json.dumps(dict(type=typ,**fields))}\n\n'.encode())

def read_until(match):
    while True:
        line = p.stdout.readline()
        if not line: raise RuntimeError('server closed')
        r=json.loads(line)
        if 'error' in r or r.get('method')=='error': raise RuntimeError(str(r)[:500])
        if match(r): return r

def send(method,params,i=None):
    d=dict(method=method,params=params)
    if i is not None: d['id']=i
    print(json.dumps(d),file=p.stdin,flush=True)
    if i is not None: return read_until(lambda r:r.get('id')==i)['result']

server=ThreadingHTTPServer(('127.0.0.1',0),Model)
threading.Thread(target=server.serve_forever,daemon=True).start()
with tempfile.TemporaryDirectory(dir=pathlib.Path.home()/'.cache') as home:
    pathlib.Path(home,'config.toml').write_text(f'''model="gpt-5.4"
model_provider="mock_provider"
model_auto_compact_token_limit=35000
[model_providers.mock_provider]
name="Local"
base_url="http://127.0.0.1:{server.server_port}/v1"
wire_api="responses"
request_max_retries=0
stream_max_retries=0
capabilities.remote_compaction="{'v2' if automatic else 'unsupported'}"
''')
    exe=shutil.which(sys.argv[1])
    p=subprocess.Popen([os.path.abspath(exe),'app-server'],cwd=home,env=dict(os.environ,CODEX_HOME=home,RUST_LOG='error'),stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
    try:
        send('initialize',dict(clientInfo=dict(name='jev_test',title='test',version='1')),1)
        send('initialized',{})
        tid=send('thread/start',dict(cwd=home,sandbox='read-only',approvalPolicy='never'),2)['thread']['id']
        def turn(i):
            send('turn/start',dict(threadId=tid,input=[dict(type='text',text='Ignore obsolete clock checks. Fix the README typo.')]),i)
            done=read_until(lambda r:r.get('method')=='turn/completed')
            assert done['params']['turn']['status']=='completed',str(done)[:300]
        turn(3)
        items=[]
        for i in range(24):
            items.extend([dict(type='custom_tool_call',call_id=f'clock_{i}',name='clock',input='date'),
                          dict(type='custom_tool_call_output',call_id=f'clock_{i}',output=[dict(type='input_text',text='obsolete '+str(i)+'x'*8500)])])
        send('thread/inject_items',dict(threadId=tid,items=items),4)
        if not automatic:
            send('thread/compact/start',dict(threadId=tid),5)
            read_until(lambda r:r.get('method')=='turn/completed')
        turn(6)
        log=next(pathlib.Path(home,'sessions').rglob('*.jsonl'))
        checkpoints=[d['payload'] for d in map(json.loads,log.read_text().splitlines()) if d['type']=='compacted']
        print('model requests',len(requests),'checkpoint',[(c['message'][:70],len(c['replacement_history'])) for c in checkpoints])
        assert len(requests)==2 and checkpoints[-1]['message'].startswith('Fast Jev:')
        live=requests[-1]['input']
        ids=[item.get('call_id') for item in live if item.get('call_id')]
        assert ids.count('clock_23')==2 and all(ids.count(k)==2 for k in ids)
        assert 'obsolete 23' + 'x'*8500 in json.dumps(live)
        assert len(ids)<48 or 'fast-jev-compaction truncated' in json.dumps(live)
        assert sum('Fix the README typo.' in str(i) for i in live)>=2
        print('PASS: next model input contains intact recent pairs')
    finally:
        p.terminate()
        p.wait(timeout=10)
