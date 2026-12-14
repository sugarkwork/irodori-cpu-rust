import argparse,base64,hashlib,json,pathlib,subprocess,time,wave
p=argparse.ArgumentParser()
p.add_argument("model")
p.add_argument("--voice-file")
p.add_argument("--precision",default="int8")
p.add_argument("--threads",type=int,default=4)
p.add_argument("--out",required=True)
a=p.parse_args()
out=pathlib.Path(a.out);out.mkdir()
exe=pathlib.Path('target-static/release/irodori-cpu-rust.exe').resolve()
cmd=[str(exe),'worker',a.model,'--threads',str(a.threads),'--precision',a.precision]
if a.voice_file:cmd+=['--voice-file',a.voice_file]
with (out/'stderr.log').open('w',encoding='utf8') as log:
 start=time.perf_counter()
 proc=subprocess.Popen(cmd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=log,text=True,encoding='utf8')
 def recv():
  line=proc.stdout.readline()
  if not line:raise RuntimeError(f'worker exited: {proc.poll()!r}')
  return json.loads(line)
 def send(msg):
  proc.stdin.write(json.dumps(msg,ensure_ascii=False)+'\n');proc.stdin.flush()
 try:
  cfg=recv()
  assert cfg['type']=='ready' and cfg['model']['backend']=='CPU' and cfg['model']['tags'],cfg
  started=time.perf_counter()-start
  print('READY',round(started,3),cfg['model'],flush=True)
  send({'id':'bad','type':'synthesize','text':'テスト。','steps':999})
  err=recv()
  assert err['type']=='error' and err['id']=='bad',err
  send({'id':'info','type':'info'})
  assert recv()['id']=='info'
  results=[]
  for name,text in [('plain','ここだけの話だよ。'),('whisper','<whisper>ここだけの話だよ。</whisper>'),('order','[stern, commanding]<emphasis>明日の朝</emphasis>に来い。')]:
   t=time.perf_counter()
   send({'type':'synthesize','id':name,'text':text,'steps':4,'seed':314159,'voice':'fixed' if a.voice_file else 'none'})
   chunks=[];first=None
   while True:
    event=recv()
    assert event['id']==name,event
    if event['type']=='chunk':
     if first is None:first=time.perf_counter()-t
     assert event['seq']==len(chunks)
     chunks.append(base64.b64decode(event['pcm'],validate=True));continue
    assert event['type']=='end' and event['stop']=='complete' and event['seed']==314159,event
    break
   audio=b''.join(chunks);assert len(audio)==2*event['samples'] and first and audio.strip(b'\x00')
   rate=cfg['model']['sample_rate']
   assert rate==48000
   with wave.open(str(out/(name+'.wav')),'wb') as w:
    w.setparams((1,2,rate,0,'NONE','not compressed'));w.writeframes(audio)
   row=dict(name=name,first_pcm_s=round(first,4),audio_s=len(audio)/2/rate,sha=hashlib.sha256(audio).hexdigest(),**event)
   print(json.dumps(row),flush=True);results.append(row)
  assert results[0]['sha']!=results[1]['sha']
  (out/'results.json').write_text(json.dumps({'ready_s':started,'ready':cfg,'results':results,'bad_request_rejected':True},ensure_ascii=False,indent=2),encoding='utf8')
 finally:
  proc.stdin.close()
  try:proc.wait(timeout=8)
  except subprocess.TimeoutExpired:proc.kill();proc.wait()
 assert proc.returncode==0,proc.returncode
