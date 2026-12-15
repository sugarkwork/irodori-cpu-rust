from pathlib import Path
import argparse, base64, hashlib, json, os, subprocess
arg=argparse.ArgumentParser()
arg.add_argument('exe', type=Path)
arg.add_argument('model', type=Path)
arg.add_argument('voice', type=Path)
a=arg.parse_args()
text="\u5317\u306e\u9580\u3067\u5f85\u3063\u3066\u3044\u3066\u3002\u5148\u306b\u884c\u304f\u306d\u3002"
cases=[(x,t) for x,t in [(.8,text),(1.24,text),(1.28,text),(1.32,text),(2.75,f'<whisper>{text}</whisper>'),(3.85,f'[stern, commanding]{text}')]]
def render(halo):
    e=dict(os.environ, IRODORI_CODEC_PROFILE='1')
    e.pop('IRODORI_CODEC_HALO',None)
    if halo is not None: e['IRODORI_CODEC_HALO']=halo
    requests=[dict(type='synthesize',id=str(i),text=t,seconds=s,language='ja',seed=314159,steps=4,voice='fixed') for i,(s,t) in enumerate(cases)]
    r=subprocess.run([str(a.exe.resolve()),'worker',str(a.model.resolve()),'--threads','4','--precision','int8','--voice-file',str(a.voice.resolve())],input=''.join(json.dumps(x)+'\n' for x in requests).encode(),capture_output=True,env=e,timeout=240,check=True)
    events=[json.loads(x) for x in r.stdout.splitlines()]
    assert events[0]['type']=='ready' and events[0]['model']['tags']
    hashes=[]
    for req in requests:
        own=[e for e in events if e.get('id')==req['id']]
        assert own[-1]['type']=='end' and own[-1]['stop']=='complete',own[-1]
        chunks=sorted((e['seq'],e['pcm']) for e in own if e['type']=='chunk')
        data=b''.join(base64.b64decode(chunk) for _,chunk in chunks)
        assert len(data)==2*own[-1]['samples'] and data.strip(b'\0')
        hashes.append(dict(seconds=req['seconds'],samples=len(data)//2,sha256=hashlib.sha256(data).hexdigest()))
    details=r.stderr.decode(errors='replace')
    assert details.count('stage=suffix_halo') == (0 if halo == '0' else 4)
    return hashes,details.count('stage=suffix_halo')
base,_=render("0")
explicit,explicit_paths=render("1")
default,default_paths=render(None)
assert base==explicit==default,(base,explicit,default)
print(json.dumps(dict(pcm_exact=len(base),explicit_halo_path_hits=explicit_paths,default_halo_path_hits=default_paths,outputs=base),indent=2))
