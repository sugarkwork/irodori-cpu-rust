use std::sync::OnceLock;
type I8=unsafe fn(*const i8,*const i8,usize)->i32;
type F32=unsafe fn(*const f32,*const f32,usize)->f32;
static I8_FUNC:OnceLock<I8>=OnceLock::new();
static F32_FUNC:OnceLock<F32>=OnceLock::new();
unsafe fn i8_scalar(a:*const i8,b:*const i8,n:usize)->i32 {
    (0..n).map(|i| (*a.add(i) as i32)*(*b.add(i) as i32)).sum()
}
unsafe fn f32_scalar(a:*const f32,b:*const f32,n:usize)->f32 {
    let mut sums=[0.0f32;8];let blocks=n/8*8;
    for i in (0..blocks).step_by(8){for j in 0..8{sums[j]+=*a.add(i+j)* *b.add(i+j)}}
    for i in blocks..n{sums[0]+=*a.add(i)* *b.add(i)}
    reduce(sums)
}
fn reduce(s:[f32;8])->f32{((s[0]+s[1])+(s[2]+s[3]))+((s[4]+s[5])+(s[6]+s[7]))}
#[cfg(target_arch="x86_64")]
use std::arch::x86_64::*;
#[cfg(target_arch="x86_64")]
#[target_feature(enable="avx2")]
unsafe fn i8_avx2(a:*const i8,b:*const i8,n:usize)->i32 {
    let mut sums=_mm256_setzero_si256(); let blocks=n/16*16;
    for i in (0..blocks).step_by(16) {
        let x=_mm256_cvtepi8_epi16(_mm_loadu_si128(a.add(i).cast()));
        let y=_mm256_cvtepi8_epi16(_mm_loadu_si128(b.add(i).cast()));
        sums=_mm256_add_epi32(sums,_mm256_madd_epi16(x,y));
    }
    let mut v=[0i32;8]; _mm256_storeu_si256(v.as_mut_ptr().cast(),sums);
    v.into_iter().sum::<i32>()+i8_scalar(a.add(blocks),b.add(blocks),n-blocks)
}
#[cfg(target_arch="x86_64")]
#[target_feature(enable="avx2")]
unsafe fn f32_avx2(a:*const f32,b:*const f32,n:usize)->f32 {
    let mut sums=_mm256_setzero_ps(); let blocks=n/8*8;
    for i in (0..blocks).step_by(8){
        sums=_mm256_add_ps(sums,_mm256_mul_ps(_mm256_loadu_ps(a.add(i)),_mm256_loadu_ps(b.add(i))));
    }
    let mut v=[0.0;8]; _mm256_storeu_ps(v.as_mut_ptr(),sums);
    for i in blocks..n{v[0]+=*a.add(i)* *b.add(i)}
    reduce(v)
}
pub fn isa()->&'static str{
    #[cfg(target_arch="x86_64")]
    if std::is_x86_feature_detected!("avx2"){return "rust-avx2";}
    "rust-scalar"
}
#[no_mangle]
pub unsafe extern "C" fn iro_rust_dot_i8(a:*const i8,b:*const i8,n:usize)->i32 {
    let f=I8_FUNC.get_or_init(||{
        #[cfg(target_arch="x86_64")]
        if isa()=="rust-avx2"{return i8_avx2;}
        i8_scalar
    });
    f(a,b,n)
}
#[no_mangle]
pub unsafe extern "C" fn iro_rust_dot_f32(a:*const f32,b:*const f32,n:usize)->f32 {
    let f=F32_FUNC.get_or_init(||{
        #[cfg(target_arch="x86_64")]
        if isa()=="rust-avx2"{return f32_avx2;}
        f32_scalar
    });
    f(a,b,n)
}

#[cfg(target_arch="x86_64")]
#[target_feature(enable="avx2")]
unsafe fn quant8_avx(x:*const f32,n:usize,q:*mut i8,scale:*mut f32)->bool {
    let mut m=_mm256_setzero_ps();
    let mask=_mm256_castsi256_ps(_mm256_set1_epi32(0x7fff_ffff));
    let max_f=_mm256_set1_ps(f32::MAX);
    let end=n/8*8;
    for k in (0..end).step_by(8) {
        let v=_mm256_and_ps(_mm256_loadu_ps(x.add(k)),mask);
        if _mm256_movemask_ps(_mm256_cmp_ps::<_CMP_LE_OQ>(v,max_f))!=255 {return false;}
        m=_mm256_max_ps(m,v);
    }
    let mut scratch=[0.0;8];
    _mm256_storeu_ps(scratch.as_mut_ptr(),m);
    let mut most=scratch.into_iter().fold(0.0f32,f32::max);
    for i in end..n {
        let v=(*x.add(i)).abs();
        if !v.is_finite() {return false;}
        most=most.max(v);
    }
    if most>0. && most<1e-35 {return false;}
    let inv=if most>0. {127./most} else {0.};
    let vs=_mm256_set1_ps(inv);
    for k in (0..end).step_by(8) {
        let v=_mm256_mul_ps(_mm256_loadu_ps(x.add(k)),vs);
        let i=_mm256_cvtps_epi32(v);
        let words=_mm_packs_epi32(_mm256_castsi256_si128(i),_mm256_extracti128_si256::<1>(i));
        let bytes=_mm_packs_epi16(words,_mm_setzero_si128());
        _mm_storel_epi64(q.add(k).cast(),bytes);
    }
    for k in end..n {
        let t=_mm_mul_ss(_mm_set_ss(*x.add(k)),_mm_set_ss(inv));
        *q.add(k)=_mm_cvtss_si32(t) as i8;
    }
    *scale=most/127.;
    true
}

#[no_mangle]
pub unsafe extern "C" fn iro_quant8(x:*const f32,n:usize,q:*mut i8,scale:*mut f32)->bool {
    #[cfg(target_arch="x86_64")]
    if isa()=="rust-avx2" {return quant8_avx(x,n,q,scale);}
    false
}

#[cfg(target_arch="x86_64")]
#[target_feature(enable="avx2,fma")]
unsafe fn row8_avx(x:*const i8,w:*const i8,s:*const f32,sx:f32,padded:usize,k:usize,oc:usize,y:*mut f32) {
    let end=k/16*16;
    let groups=oc/4*4;
    for o in (0..groups).step_by(4) {
        let p0=w.add(o*padded);let p1=p0.add(padded);let p2=p1.add(padded);let p3=p2.add(padded);
        let mut a0=_mm256_setzero_si256();let mut a1=a0;let mut a2=a0;let mut a3=a0;
        for i in (0..end).step_by(16) {
            let xx=_mm256_cvtepi8_epi16(_mm_loadu_si128(x.add(i).cast()));
            a0=_mm256_add_epi32(a0,_mm256_madd_epi16(xx,_mm256_cvtepi8_epi16(_mm_loadu_si128(p0.add(i).cast()))));
            a1=_mm256_add_epi32(a1,_mm256_madd_epi16(xx,_mm256_cvtepi8_epi16(_mm_loadu_si128(p1.add(i).cast()))));
            a2=_mm256_add_epi32(a2,_mm256_madd_epi16(xx,_mm256_cvtepi8_epi16(_mm_loadu_si128(p2.add(i).cast()))));
            a3=_mm256_add_epi32(a3,_mm256_madd_epi16(xx,_mm256_cvtepi8_epi16(_mm_loadu_si128(p3.add(i).cast()))));
        }
        let mut sums=[0i32;4];
        for (j,(v,p)) in [(a0,p0),(a1,p1),(a2,p2),(a3,p3)].into_iter().enumerate() {
            let h=_mm_add_epi32(_mm256_castsi256_si128(v),_mm256_extracti128_si256::<1>(v));
            let h=_mm_hadd_epi32(h,h);
            let h=_mm_hadd_epi32(h,h);
            sums[j]=_mm_cvtsi128_si32(h)+i8_scalar(x.add(end),p.add(end),k-end);
        }
        let weights=_mm_mul_ps(_mm_loadu_ps(s.add(o)),_mm_set1_ps(sx));
        let counts=_mm_cvtepi32_ps(_mm_loadu_si128(sums.as_ptr().cast()));
        let output=_mm_fmadd_ps(counts,weights,_mm_loadu_ps(y.add(o)));
        _mm_storeu_ps(y.add(o),output);
    }
    for o in groups..oc {*y.add(o)=(i8_avx2(x,w.add(o*padded),k) as f32).mul_add(*s.add(o)*sx,*y.add(o));}
}

#[cfg(target_arch="x86_64")]
#[target_feature(enable="avx2,fma")]
unsafe fn row8_abs_avx(x:*const i8,w:*const i8,s:*const f32,sx:f32,padded:usize,k:usize,oc:usize,y:*mut f32) {
    let end=k/32*32;
    let ones=_mm256_set1_epi16(1);
    let groups=oc/4*4;
    for o in (0..groups).step_by(4) {
        let p0=w.add(o*padded);let p1=p0.add(padded);let p2=p1.add(padded);let p3=p2.add(padded);
        let mut a0=_mm256_setzero_si256();let mut a1=a0;let mut a2=a0;let mut a3=a0;
        for i in (0..end).step_by(32) {
            // Symmetric 127/max quantization produces [-127,127]. Each pair of
            // products is bounded by 2*127^2, so maddubs never saturates.
            let xx=_mm256_loadu_si256(x.add(i).cast());
            let xa=_mm256_abs_epi8(xx);
            let ww0=_mm256_sign_epi8(_mm256_loadu_si256(p0.add(i).cast()),xx);
            let ww1=_mm256_sign_epi8(_mm256_loadu_si256(p1.add(i).cast()),xx);
            let ww2=_mm256_sign_epi8(_mm256_loadu_si256(p2.add(i).cast()),xx);
            let ww3=_mm256_sign_epi8(_mm256_loadu_si256(p3.add(i).cast()),xx);
            a0=_mm256_add_epi32(a0,_mm256_madd_epi16(_mm256_maddubs_epi16(xa,ww0),ones));
            a1=_mm256_add_epi32(a1,_mm256_madd_epi16(_mm256_maddubs_epi16(xa,ww1),ones));
            a2=_mm256_add_epi32(a2,_mm256_madd_epi16(_mm256_maddubs_epi16(xa,ww2),ones));
            a3=_mm256_add_epi32(a3,_mm256_madd_epi16(_mm256_maddubs_epi16(xa,ww3),ones));
        }
        let mut sums=[0i32;4];
        for (j,(v,p)) in [(a0,p0),(a1,p1),(a2,p2),(a3,p3)].into_iter().enumerate() {
            let h=_mm_add_epi32(_mm256_castsi256_si128(v),_mm256_extracti128_si256::<1>(v));
            let h=_mm_hadd_epi32(h,h);
            let h=_mm_hadd_epi32(h,h);
            sums[j]=_mm_cvtsi128_si32(h)+i8_scalar(x.add(end),p.add(end),k-end);
        }
        let weights=_mm_mul_ps(_mm_loadu_ps(s.add(o)),_mm_set1_ps(sx));
        let counts=_mm_cvtepi32_ps(_mm_loadu_si128(sums.as_ptr().cast()));
        let output=_mm_fmadd_ps(counts,weights,_mm_loadu_ps(y.add(o)));
        _mm_storeu_ps(y.add(o),output);
    }
    for o in groups..oc {*y.add(o)=(i8_avx2(x,w.add(o*padded),k) as f32).mul_add(*s.add(o)*sx,*y.add(o));}
}

#[no_mangle]
pub extern "C" fn iro_int8_row_available()->bool {
    #[cfg(target_arch="x86_64")]
    if isa()=="rust-avx2" && std::is_x86_feature_detected!("fma") {return true;}
    false
}

#[no_mangle]
pub unsafe extern "C" fn iro_int8_row(x:*const i8,w:*const i8,s:*const f32,sx:f32,padded:usize,k:usize,oc:usize,y:*mut f32) {
    #[cfg(target_arch="x86_64")]
    row8_avx(x,w,s,sx,padded,k,oc,y);
}


#[no_mangle]
pub unsafe extern "C" fn iro_int8_abs_row(x:*const i8,w:*const i8,s:*const f32,sx:f32,padded:usize,k:usize,oc:usize,y:*mut f32) {
    #[cfg(target_arch="x86_64")]
    row8_abs_avx(x,w,s,sx,padded,k,oc,y);
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int8_batched_row_and_quantization_match_scalar() {
        if !iro_int8_row_available(){return;}
        for n in [1,7,8,9,15,16,17,63,64,65,96,127,128,192,255,729] {
            for c in [1,4,7,8,13] {
                let x:Vec<f32>=(0..n).map(|i|((i*311+(-1i32 as usize)%331)%511) as f32/129.-2.).collect();
                let max=x.iter().copied().map(f32::abs).fold(0.,f32::max);
                let inv=if max>0. {127./max} else {0.};
                let want:Vec<i8>=x.iter().map(|a|(a*inv).round_ties_even() as i8).collect();
                let mut q=vec![0i8;n];let mut scale=0.;
                unsafe{assert!(iro_quant8(x.as_ptr(),n,q.as_mut_ptr(),&mut scale));}
                assert_eq!(q,want);assert_eq!(scale.to_bits(),(max/127.).to_bits());
                let w:Vec<i8>=(0..n*c).map(|i|(((i*97)%255) as i16 - 127) as i8).collect();
                let scales:Vec<f32>=(0..c).map(|i|0.013+i as f32*0.01).collect();
                let mut out=vec![0.15f32;c];
                let mut fast=out.clone();
                unsafe {
                    iro_int8_row(q.as_ptr(),w.as_ptr(),scales.as_ptr(),scale,n,n,c,out.as_mut_ptr());
                    iro_int8_abs_row(q.as_ptr(),w.as_ptr(),scales.as_ptr(),scale,n,n,c,fast.as_mut_ptr());
                    assert!(fast.iter().zip(&out).all(|(x,y)|x.to_bits()==y.to_bits()));
                    for o in 0..c {
                        let sum=i8_scalar(q.as_ptr(),w.as_ptr().add(o*n),n);
                        assert_eq!(out[o].to_bits(),(sum as f32).mul_add(scale*scales[o],0.15).to_bits());
                    }
                }
            }
        }
    }
    #[test]
    fn vector_dot_matches_scalar() {
        let a:Vec<i8>=(0..4097).map(|i|((i*73+17)%256-128) as i8).collect();
        let b:Vec<i8>=(0..4097).map(|i|((i*37+13)%256-128) as i8).collect();
        let af:Vec<f32>=a.iter().map(|&x| f32::from(x)/31.).collect();
        let bf:Vec<f32>=b.iter().map(|&x| f32::from(x)/83.).collect();
        for n in [0,1,7,8,15,16,17,31,32,1023,4097] {
            unsafe {
                assert_eq!(iro_rust_dot_i8(a.as_ptr(),b.as_ptr(),n),i8_scalar(a.as_ptr(),b.as_ptr(),n));
                assert_eq!(iro_rust_dot_f32(af.as_ptr(),bf.as_ptr(),n).to_bits(),f32_scalar(af.as_ptr(),bf.as_ptr(),n).to_bits());
            }
        }
    }
}
