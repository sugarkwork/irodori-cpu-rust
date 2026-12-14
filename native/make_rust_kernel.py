from pathlib import Path
p=Path('vendor/irodori-cpu-0.1.4/src/kernels/plain.cpp')
s=p.read_text()
s=s.replace('namespace irodori {','extern "C" float iro_rust_dot_f32(const float*,const float*,size_t);\nextern "C" int32_t iro_rust_dot_i8(const int8_t*,const int8_t*,size_t);\n\nnamespace irodori {',1)
a=s.index('    float s[8]');b=s.index('\n}',a)
s=s[:a]+'    return iro_rust_dot_f32(a,b,static_cast<size_t>(n));'+s[b:]
s=s.replace('int32_t sum = 0;\n                for (int64_t i = 0; i < in.in; i++) sum += (int32_t) xq[i] * wq[i];','const int32_t sum = iro_rust_dot_i8(xq,wq,static_cast<size_t>(in.in));')
Path('native/plain_rust.cpp').write_text(s)
