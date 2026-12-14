mod kernels;
mod vulkan;
use std::{env, ffi::{c_char,c_void,CStr,CString}, fs, io::{self,BufRead,BufReader,BufWriter,Write}, path::Path, ptr::NonNull, time::{Instant,SystemTime,UNIX_EPOCH}};
use base64::{Engine as _,engine::general_purpose::STANDARD};
use serde_json::{json,Map,Value};
type R<T> = Result<T,Box<dyn std::error::Error>>;
extern "C" {
    fn iro_error()->*const c_char;
    fn iro_open(path:*const c_char, precision:*const c_char, threads:i32)->*mut c_void;
    fn iro_close(h:*mut c_void);
    fn iro_tags(h:*mut c_void)->i32;
    fn iro_mf(h:*mut c_void)->i32;
    fn iro_steps(h:*mut c_void)->i32;
    fn iro_rate(h:*mut c_void)->i32;
    fn iro_voice(h:*mut c_void,path:*const c_char)->i32;
    fn iro_say(h:*mut c_void,text:*const c_char,options:*const c_char,seed:u64,n:*mut usize,stages:*mut f64)->*const i16;
}
fn native_error() -> String {
    unsafe { CStr::from_ptr(iro_error()).to_string_lossy().into_owned() }
}
struct Engine { core: NonNull<c_void>, sample_rate:u32 }
impl Drop for Engine {fn drop(&mut self){unsafe{iro_close(self.core.as_ptr())}}}
impl Engine {
    fn open(model:&str,precision:&str,threads:i32)->R<Self>{
        let m=CString::new(model)?; let p=CString::new(precision)?;
        let core=NonNull::new(unsafe{iro_open(m.as_ptr(),p.as_ptr(),threads)}).ok_or_else(native_error)?;
        let sample_rate=unsafe{iro_rate(core.as_ptr())} as u32;
        Ok(Self{core,sample_rate})
    }
    fn voice(&mut self,path:&str)->R<()>{
        let p=CString::new(path)?;
        if unsafe{iro_voice(self.core.as_ptr(),p.as_ptr())}==0 {return Err(native_error().into())}
        Ok(())
    }
    fn say(&mut self,text:&str,options:&Value,seed:u64)->R<(Vec<u8>,[f64;3])>{
        if text.is_empty() || text.len()>8192 {return Err("text must contain 1–8192 UTF-8 bytes".into())}
        let t=CString::new(text)?; let o=CString::new(serde_json::to_string(options)?)?;
        let mut n=0; let mut stages=[0.;3];
        let pcm=unsafe{iro_say(self.core.as_ptr(),t.as_ptr(),o.as_ptr(),seed,&mut n,stages.as_mut_ptr())};
        if pcm.is_null(){return Err(native_error().into())}
        if n==0||n>60*self.sample_rate as usize {return Err("unexpected sample count".into())}
        let s=unsafe{std::slice::from_raw_parts(pcm,n)};
        Ok((s.iter().flat_map(|x|x.to_le_bytes()).collect(),stages))
    }
    fn info(&self,precision:&str,threads:i32,fixed:bool)->Value {
        let h=self.core.as_ptr();
        let (mf,tags,steps)=unsafe{(iro_mf(h)!=0,iro_tags(h)!=0,iro_steps(h))};
        json!({"type":"ready","protocol":4,"runtime":"irodori-cpu-rust","native_core":"irodori-cpu C++ v0.1.4","defaults":{"steps":steps},"model":{"name":if mf {"Irodori-TTS-v5-Small-MF"} else {"Irodori-TTS-v5-Small"},"sample_rate":self.sample_rate,"meanflow":mf,"tags":tags,"backend":"CPU","dot_kernel":kernels::isa(),"precision":precision,"threads_requested":threads,"voices":if fixed {vec!["none","fixed"]} else {vec!["none"]}}})
    }
}
fn wave(p:&Path,pcm:&[u8],sr:u32)->R<()> {
    let len=u32::try_from(pcm.len())?;
    let mut f=BufWriter::new(fs::File::create(p)?);
    f.write_all(b"RIFF")?; f.write_all(&(36+len).to_le_bytes())?; f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?; f.write_all(&1u16.to_le_bytes())?;f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&sr.to_le_bytes())?;f.write_all(&(sr*2).to_le_bytes())?;f.write_all(&2u16.to_le_bytes())?;f.write_all(&16u16.to_le_bytes())?;
    f.write_all(b"data")?;f.write_all(&len.to_le_bytes())?;f.write_all(pcm)?;f.flush()?;Ok(())
}
fn emit(w:&mut impl Write,v:&Value)->R<()> {serde_json::to_writer(&mut *w,v)?;w.write_all(b"\n")?;w.flush()?;Ok(())}
fn error(id:Option<&str>,code:&str,msg:&str)->Value {
    match id { Some(i)=>json!({"type":"error","id":i,"error":{"code":code,"message":msg}}),None=>json!({"type":"error","error":{"code":code,"message":msg}}) }
}
fn worker(e:&mut Engine,precision:&str,threads:i32,voice:Option<&str>)->R<()>{
    let mut fout=BufWriter::new(io::stdout().lock());
    emit(&mut fout,&e.info(precision,threads,voice.is_some()))?;
    let mut active=if voice.is_some(){"fixed"}else{"none"}.to_owned();
    for line in BufReader::new(io::stdin().lock()).lines() {
        let line=line?;
        if line.len()>65_536 {emit(&mut fout,&error(None,"invalid_argument","request too large"))?;continue}
        let mut req=if let Ok(Value::Object(o))=serde_json::from_str::<Value>(&line){o}else{emit(&mut fout,&error(None,"invalid_argument","expected a JSON object"))?;continue};
        let id=req.remove("id").and_then(|x|x.as_str().map(str::to_owned));
        let kind=req.remove("type");
        if kind.as_ref().and_then(Value::as_str)==Some("cancel"){continue}
        let Some(id)=id.filter(|x|!x.is_empty() && x.len()<256) else{emit(&mut fout,&error(None,"invalid_argument","nonempty id required"))?;continue};
        if kind.as_ref().and_then(Value::as_str)==Some("info"){emit(&mut fout,&json!({"type":"end","id":id,"info":e.info(precision,threads,voice.is_some())}))?;continue}
        if kind.as_ref().and_then(Value::as_str)!=Some("synthesize"){emit(&mut fout,&error(Some(&id),"unsupported","synthesize and info are supported"))?;continue}
        let result=(||->R<_>{
            let text=req.remove("text").and_then(|v|v.as_str().map(str::to_owned)).ok_or("text required")?;
            let requested=req.remove("voice").unwrap_or_else(||Value::String(if voice.is_some(){"fixed"}else{"none"}.to_owned()));
            let wanted=requested.as_str().ok_or("voice must be a string")?;
            if req.get("steps").and_then(Value::as_u64).is_some_and(|x|x>80){return Err("steps exceeds 80".into())}
            let seed=if let Some(val)=req.remove("seed"){val.as_u64().filter(|s|*s<=9_007_199_254_740_991).ok_or("invalid seed")?}else{(SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64)&0x1f_ffff_ffff_ffff};
            if active!=wanted {
                match wanted { "none"=>e.voice("")?, "fixed"=>e.voice(voice.ok_or("fixed voice has not been configured")?)?, _=>return Err("unknown voice".into()) }
                active=wanted.to_owned();
            }
            let t=Instant::now();
            let (pcm,stages)=e.say(&text,&Value::Object(req),seed)?;
            Ok((pcm,stages,seed,t.elapsed().as_secs_f64()))
        })();
        match result {
            Ok((pcm,stages,seed,elapsed))=>{
                for (seq,chunk) in pcm.chunks(2*e.sample_rate as usize).enumerate() {
                    emit(&mut fout,&json!({"type":"chunk","id":id,"seq":seq,"pcm":STANDARD.encode(chunk)}))?;
                }
                emit(&mut fout,&json!({"type":"end","id":id,"seed":seed,"samples":pcm.len()/2,"stop":"complete","text_seconds":stages[0],"sampling_seconds":stages[1],"codec_seconds":stages[2],"synthesis_seconds":elapsed}))?;
            }
            Err(err)=>emit(&mut fout,&error(Some(&id),"invalid_argument",&err.to_string()))?,
        }
    }
    Ok(())
}
fn run()->R<()> {
    let mut a=env::args().skip(1);
    let Some(mode)=a.next() else{return Err("usage: irodori-cpu-rust say|worker MODEL [--device cpu|vulkan] [--speech-exe PATH] [--vulkan-device Vulkan0] [--vulkan-no-warmup] [--threads N] [--precision f32|bf16|int8 (CPU only)] [--voice-file PATH] [--text TEXT -o WAV]".into())};
    if mode=="--version" {println!("irodori-cpu-rust {}",env!("CARGO_PKG_VERSION"));return Ok(())}
    if mode!="say"&&mode!="worker"{return Err("expected say or worker".into())}
    let model=a.next().ok_or("local GGUF model path required")?;
    let mut p="f32".to_owned();let mut threads=4;let mut opts=Map::new();
    let (mut device,mut speech_exe,mut vk_device)=("cpu".to_owned(),None,None);
    let mut precision_explicit=false;
    let mut vk_no_warmup=false;
    let (mut voice,mut text,mut path)=(None,None,None);let mut seed=314159;
    while let Some(k)=a.next(){
        if k=="--vulkan-no-warmup" {vk_no_warmup=true;continue}
        let v=a.next().ok_or("flag value missing")?;
        match k.as_str(){
            "--precision"=>{p=v;precision_explicit=true},"--threads"=>threads=v.parse()?,
            "--device"=>device=v, "--speech-exe"=>speech_exe=Some(v),
            "--vulkan-device"=>vk_device=Some(v),
            "--voice-file"=>voice=Some(v),"--text"=>text=Some(v),"-o"|"--output"=>path=Some(v),
            "--steps"=>{let s=v.parse::<u64>()?;if s==0||s>80{return Err("steps must be in 1–80".into())} opts.insert("steps".to_owned(),json!(s));},
            "--seed"=>seed=v.parse::<u64>()?,
            "--instructions"=>{opts.insert("instructions".to_owned(),json!(v));},
            _=>return Err(format!("unknown flag {k}").into()),
        }
    }
    if !matches!(p.as_str(),"f32"|"bf16"|"int8") || !(1..=64).contains(&threads) || seed>9_007_199_254_740_991{return Err("invalid precision, threads or seed".into())}
    if mode=="worker" && (!opts.is_empty() || text.is_some() || path.is_some() || seed!=314159) {return Err("pass per-request options in JSON for worker".into())}
    match device.as_str() {
        "vulkan" => {
            if precision_explicit {return Err("--precision is CPU only; Vulkan uses the GGUF weight type".into())}
            let mut e=vulkan::SpeechWorker::open(
                speech_exe.as_deref(),vk_device.as_deref(),&model,threads,voice.as_deref(),vk_no_warmup)?;
            if mode=="worker" {return e.serve()}
            return e.write_wav(&text.ok_or("--text required")?,opts,seed,&path.ok_or("-o required")?);
        },
        "cpu" => {
            if speech_exe.is_some() || vk_device.is_some() || vk_no_warmup {return Err("Vulkan flags require --device vulkan".into())}
        },
        _ => return Err("--device must be cpu or vulkan".into()),
    }
    let t=Instant::now();
    let mut e=Engine::open(&model,&p,threads)?;
    if let Some(v)=&voice{ e.voice(v)?; }
    eprintln!("Windows CPU runtime ready in {:.3}s",t.elapsed().as_secs_f64());
    if mode=="worker" {return worker(&mut e,&p,threads,voice.as_deref())}
    let t=Instant::now();
    let (pcm,stages)=e.say(&text.ok_or("--text required")?,&Value::Object(opts),seed)?;
    wave(Path::new(&path.ok_or("-o required")?),&pcm,e.sample_rate)?;
    eprintln!("wrote {:.2}s / {:.3}s wall, text {:.3}s, DiT {:.3}s, codec {:.3}s",pcm.len() as f64/2./e.sample_rate as f64,t.elapsed().as_secs_f64(),stages[0],stages[1],stages[2]);
    Ok(())
}
fn main(){if let Err(e)=run(){eprintln!("error: {e}");std::process::exit(1)}}
