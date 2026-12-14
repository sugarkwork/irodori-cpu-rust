"""Compare Windows Irodori worker modes with fixed Japanese text, voice and seed."""
import argparse
import base64
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path
import queue
import statistics
import subprocess
import threading
import time
import wave

MIB=2**20
PHRASE="\u3053\u3053\u3060\u3051\u306e\u8a71\u3060\u3088\u3002"
CASES={"plain":PHRASE,"whisper":f"<whisper>{PHRASE}</whisper>",
       "order":"[stern, commanding]<emphasis>\u5317\u306e\u9580</emphasis>\u306b\u96c6\u307e\u308c\u3002"}
PIN="4f490910588f6ca63165a397c822f7435d438830bbcbb68b36682c96b163d507"

class Counters(ctypes.Structure):
    _fields_=[("cb",wintypes.DWORD),("faults",wintypes.DWORD)]+[(n,ctypes.c_size_t)
        for n in ("peak","rss","poolpeak","pool","nppeak","np","page","pagepeak","private")]

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("--model",type=Path,required=True)
    p.add_argument("--voice",type=Path,required=True)
    p.add_argument("--repeats",type=int,default=3,choices=range(1,11))
    p.add_argument("--long",action="store_true",help="Use complete multi-clause sentences")
    p.add_argument("cmd",nargs=argparse.REMAINDER)
    a=p.parse_args()
    if a.long:
        story="夜明けには北門を開けます。橋の向こうで待っていてください。迎えに行くのは私です。"
        CASES.update(plain=story,whisper=f"<whisper>{story}</whisper>",
                     order="[stern, commanding]<emphasis>全員、北門に集合。</emphasis>橋を渡るのは合図を出してからだ。")
    cmd=a.cmd
    if cmd and cmd[0]=="--":cmd=cmd[1:]
    if not cmd:p.error("add -- executable worker ... after options")
    with a.model.open("rb") as f:
        assert hashlib.file_digest(f,"sha256").hexdigest()==PIN,"unexpected benchmark model"
    assert a.voice.is_file() and str(a.model.resolve()) in cmd
    a.out.mkdir()
    q=queue.Queue()
    stop=threading.Event()
    peak=[0,0,0]; child=[]
    k32=ctypes.WinDLL("kernel32",use_last_error=True)
    k32.OpenProcess.argtypes=[wintypes.DWORD,wintypes.BOOL,wintypes.DWORD]
    k32.OpenProcess.restype=wintypes.HANDLE
    k32.CloseHandle.argtypes=[wintypes.HANDLE]
    k32.CloseHandle.restype=wintypes.BOOL
    get=ctypes.windll.psapi.GetProcessMemoryInfo
    get.argtypes=[wintypes.HANDLE,ctypes.POINTER(Counters),wintypes.DWORD]
    get.restype=wintypes.BOOL
    def memory(proc):
        m=Counters();m.cb=ctypes.sizeof(m)
        while not stop.is_set():
            rss=private=0
            for h in (int(proc._handle),*child):
                if get(h,ctypes.byref(m),m.cb):
                    rss+=m.rss
                    private+=m.private
                    if h==int(proc._handle):peak[0]=max(peak[0],m.peak)
            peak[1]=max(peak[1],private)
            peak[2]=max(peak[2],rss)
            stop.wait(.015)
    def reader(f):
        for line in f:
            t=time.perf_counter()
            try:q.put((t,json.loads(line)))
            except ValueError:q.put((t,{"type":"non-json","line":line[:100]}))
        q.put((time.perf_counter(),{"type":"closed"}))
    rows=[]
    with (a.out/"stderr.log").open("wb") as err:
        start=time.perf_counter()
        proc=subprocess.Popen(cmd,stdin=subprocess.PIPE,stdout=subprocess.PIPE,
                              stderr=err,creationflags=subprocess.CREATE_NO_WINDOW)
        watch=threading.Thread(target=memory,args=(proc,),daemon=True);watch.start()
        rx=threading.Thread(target=reader,args=(proc.stdout,),daemon=True);rx.start()
        def send(msg):
            proc.stdin.write(json.dumps(msg,ensure_ascii=False).encode("utf-8")+b"\n")
            proc.stdin.flush()
        try:
            t,ready=q.get(timeout=180)
            assert ready["type"]=="ready",ready
            ready_s=t-start
            child_pid=ready.get("backend_pid") or ready["model"].get("backend_pid")
            if child_pid:
                assert isinstance(child_pid,int) and 0<child_pid!=proc.pid
                handle=k32.OpenProcess(0x1000,False,child_pid)
                assert handle,"backend process unavailable for RAM sampling"
                child.append(handle)
            assert ready["model"]["sample_rate"]==48000,ready
            order_names=["plain"]+[x for i in range(a.repeats) for x in
                  [("plain","whisper","order"),("order","plain","whisper"),("whisper","order","plain")][i%3]]
            for i,name in enumerate(order_names):
                mid=f"{i:02d}-{name}";chunks=[];first=None
                begin=time.perf_counter()
                send({"type":"synthesize","id":mid,"text":CASES[name],"voice":"fixed",
                      "language":"ja","steps":4,"seed":314159})
                while True:
                    t,event=q.get(timeout=120)
                    assert event.get("id")==mid,event
                    if event["type"]=="progress":continue
                    if event["type"]=="chunk":
                        assert event["seq"]==len(chunks),event.get("seq")
                        chunks.append(base64.b64decode(event["pcm"],validate=True))
                        if first is None:first=t
                    else:
                        assert event["type"]=="end" and event["stop"]=="complete",event
                        assert event["seed"]==314159,event
                        break
                pcm=b"".join(chunks)
                assert first and len(pcm)==2*event["samples"] and pcm.strip(b"\0")
                with wave.open(str(a.out/(mid+".wav")),"wb") as w:
                    w.setparams((1,2,48000,0,"NONE","not compressed"));w.writeframes(pcm)
                rows.append(dict(id=mid,case=name,text=CASES[name],first_pcm_s=first-begin,end_s=t-begin,
                        audio_s=len(pcm)/96000,terminal=event,pcm_sha256=hashlib.sha256(pcm).hexdigest()))
                print(name,round(first-begin,4),round(t-begin,4),flush=True)
            assert len({r["pcm_sha256"] for r in rows if r["case"] in ("plain","whisper")})>=2
        finally:
            stop.set();watch.join(timeout=2)
            for h in child:k32.CloseHandle(h)
            proc.stdin.close()
            try:proc.wait(timeout=15)
            except subprocess.TimeoutExpired:proc.kill();proc.wait(timeout=10)
            rx.join(timeout=2)
    assert proc.returncode==0,proc.returncode
    (a.out/"results.jsonl").write_text("".join(json.dumps(r,ensure_ascii=False)+"\n" for r in rows),encoding="utf-8")
    out=dict(ready_s=ready_s,ready=ready,first_cold_s=rows[0]["first_pcm_s"],
             first_warm_p50_s=statistics.median(r["first_pcm_s"] for r in rows[1:]),
             end_warm_p50_s=statistics.median(r["end_s"] for r in rows[1:]),
             window_peak_mib=peak[2]/MIB,private_peak_mib=peak[1]/MIB,
             wrapper_only_os_peak_rss_mib=peak[0]/MIB,
             memory_scope=("wrapper + backend RSS sampled after ready" if child else "worker process"),
             input_model_sha256=PIN)
    (a.out/"summary.json").write_text(json.dumps(out,indent=2),encoding="utf-8")
    print(json.dumps(out),flush=True)

if __name__=="__main__": main()
