// Modified from nyosegawa/irodori-cpu v0.1.4: Windows/Rust SIMD and decoder profiling.
// Upstream code: Apache-2.0; see vendor/irodori-cpu-0.1.4/LICENSE.

// The kernels in plain C++, for any CPU: the reference the others are tested against.

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <cstdio>
#include <chrono>
#include <cstring>
#include <stdexcept>

#include "gguf.h"
#include "kernels.h"
#include "numeric.h"
#include "parallel.h"

extern "C" float iro_rust_dot_f32(const float*,const float*,size_t);
extern "C" int32_t iro_rust_dot_i8(const int8_t*,const int8_t*,size_t);


extern "C" bool iro_quant8(const float*,size_t,int8_t*,float*);
extern "C" bool iro_int8_row_available();
extern "C" void iro_int8_abs_row(const int8_t*,const int8_t*,const float*,float,size_t,size_t,size_t,float*);
extern "C" void iro_int8_row(const int8_t*,const int8_t*,const float*,float,size_t,size_t,size_t,float*);
namespace {
struct Detail {bool enabled=false;double quant=0, conv=0, activation=0;};
thread_local Detail detail;
struct Tick {
    double& result; bool enabled=detail.enabled;
    using clock=std::chrono::steady_clock;
    clock::time_point start=enabled?clock::now():clock::time_point{};
    ~Tick() { if(enabled) result+=std::chrono::duration<double,std::milli>(clock::now()-start).count(); }
};
const char* mode() {static const char* v=std::getenv("IRODORI_INT8_OPT"); return v?v:"fast";}
bool quant_opt() {static const bool v=std::strcmp(mode(),"all")==0||std::strcmp(mode(),"quant")==0||std::strcmp(mode(),"fast")==0;return v;}
bool mat_opt() {static const bool v=iro_int8_row_available() && (std::strcmp(mode(),"all")==0||std::strcmp(mode(),"mat")==0||std::strcmp(mode(),"fast")==0);return v;}
}
extern "C" void iro_detail_start(bool enabled) {detail={enabled,0,0,0};}
extern "C" void iro_detail_end() {
    if(detail.enabled) std::fprintf(stderr,"codec.detail quant_ms=%.3f convolution_ms=%.3f activation_ms=%.3f\n",detail.quant,detail.conv,detail.activation);
    detail.enabled=false;
}

namespace irodori {

namespace {

// Eight running sums in a fixed order, which the compiler may vectorize without reassociating.
float dot(const float * a, const float * b, int64_t n) {
    return iro_rust_dot_f32(a,b,static_cast<size_t>(n));
}

void source_row(const Source & w, int64_t tap, int64_t o, float * row) {
    const int64_t at = (tap * w.out + o) * w.in;
    if (w.type == DType::F32) {
        std::copy(static_cast<const float *>(w.data) + at, static_cast<const float *>(w.data) + at + w.in, row);
    } else if (w.type == DType::F16) {
        const uint16_t * h = static_cast<const uint16_t *>(w.data) + at;
        for (int64_t i = 0; i < w.in; i++) row[i] = f16_to_f32(h[i]);
    } else {
        const Q8Block * b = static_cast<const Q8Block *>(w.data) + at / kQ8Block;
        for (int64_t i = 0; i < w.in; i++) row[i] = f16_to_f32(b[i / kQ8Block].d) * b[i / kQ8Block].q[i % kQ8Block];
    }
}

int64_t blocks(int64_t in) { return (in + kBlock - 1) / kBlock; }

// The file's layout, [tap][out][in], read in place for F32 and F16 weights; F16 from Q8_0, BF16 and int8 copied so,
// int8's rows padded with zeros to whole blocks, a scale each.
void pack(const Source & w, Format format, Packed & p) {
    p.format = format;
    p.in = w.in;
    p.out = w.out;
    p.k = w.k;
    const int64_t rows = w.k * w.out;
    if ((format == Format::F32 && w.type == DType::F32) || (format == Format::F16 && w.type == DType::F16)) {
        p.values = w.data;
        return;
    }
    if (format == Format::F32) throw std::logic_error("an F32 weight is packed from F32 alone");
    std::vector<float> row((size_t) w.in);
    if (format == Format::F16 || format == Format::BF16) {
        p.store.resize((size_t) (rows * w.in) * 2);
        uint16_t * dst = reinterpret_cast<uint16_t *>(p.store.data());
        for (int64_t r = 0; r < rows; r++) {
            source_row(w, r / w.out, r % w.out, row.data());
            for (int64_t i = 0; i < w.in; i++) dst[r * w.in + i] = format == Format::F16 ? f16_bits(row[(size_t) i]) : bf16_bits(row[(size_t) i]);
        }
    } else {
        const int64_t padded = blocks(w.in) * kBlock;
        p.store.assign((size_t) (rows * padded), 0);
        p.scales.resize((size_t) rows);
        int8_t * dst = reinterpret_cast<int8_t *>(p.store.data());
        static const bool pack_opt = [] {const char* p=std::getenv("IRODORI_PACK_OPT"); return !p||std::strcmp(p,"0")!=0;}();
        if (pack_opt && w.in>=32 && rows*w.in>=131072 && threads()>1) {
            constexpr int64_t batch=128;
            parallel_for((rows+batch-1)/batch,[&](int64_t tile) {
                std::vector<float> local((size_t)w.in);
                for(int64_t r=tile*batch;r<std::min(rows,(tile+1)*batch);++r){
                    source_row(w,r/w.out,r%w.out,local.data());
                    if(!iro_quant8(local.data(),(size_t)w.in,dst+r*padded,&p.scales[(size_t)r]))
                        p.scales[(size_t)r]=quantize(local.data(),w.in,dst+r*padded);
                }
            });
        } else {
            for (int64_t r = 0; r < rows; r++) {
                source_row(w, r / w.out, r % w.out, row.data());
                p.scales[(size_t) r] = quantize(row.data(), w.in, dst + r * padded);
            }
        }
    }
    p.values = p.store.data();
}

/** The input of a product as the weight's format takes it: float32 (rounded to BF16 for BF16), or int8 rows. */
struct Input {
    std::vector<float> rounded;
    std::vector<int8_t> q;
    std::vector<float> scales;
    const float * x;
    int64_t in, padded;

    Input(const Packed & w, const float * x_in, int64_t t) : x(x_in), in(w.in), padded(blocks(w.in) * kBlock) {
        if (w.format == Format::BF16) {
            rounded.resize((size_t) (t * in));
            for (int64_t i = 0; i < t * in; i++) rounded[(size_t) i] = bf16_value(bf16_bits(x_in[i]));
            x = rounded.data();
        } else if (w.format == Format::Int8) {
            q.assign((size_t) (t * padded), 0);
            scales.resize((size_t) t);
            Tick tick{detail.quant};
            auto quant = [&](int64_t r) {
                float& scale=scales[(size_t)r];
                auto* dest=&q[(size_t)(r*padded)];
                if (!(quant_opt() && in>=16 && iro_quant8(x_in+r*in,(size_t)in,dest,&scale)))
                    scale=quantize(x_in+r*in,in,dest);
            };
            if (quant_opt() && threads()>1 && t*in>=262144) {
                constexpr int64_t rows=64;
                parallel_for((t+rows-1)/rows, [&](int64_t tile) {
                    for(int64_t r=tile*rows;r<std::min(t,(tile+1)*rows);++r) quant(r);
                });
            } else {
                for(int64_t r=0;r<t;++r) quant(r);
            }
        }
    }
};

/**
 * y[n * stride + o] += tap `tap`'s product with input row r, for each (r, n) of `pairs`; int8 adds the row's integer sum
 * times its two scales, as the AVX-512 kernels do.
 */
void product(const Packed & w, const Input & in, int64_t tap, const std::vector<std::pair<int64_t, int64_t>> & pairs, float * y, int64_t stride) {
    static const std::vector<float> half = [] {
        std::vector<float> v(65536);
        for (uint32_t h = 0; h < 65536; h++) v[h] = f16_to_f32((uint16_t) h);
        return v;
    }();
    if (pairs.empty()) return;
    const int64_t tiles = std::min<int64_t>(std::max<int64_t>(1,(w.out+15)/16), threads()*2);
    auto one = [&](int64_t index) {
        const int64_t first = w.out*index/tiles, last = w.out*(index+1)/tiles;
        std::vector<float> row((size_t) w.in);
        for (int64_t o = first; o < last; o++) {
            const int64_t r = tap * w.out + o;
            if (w.format == Format::Int8) {
                const int8_t * wq = static_cast<const int8_t *>(w.values) + r * in.padded;
                for (const auto & [src, n] : pairs) {
                    const int8_t * xq = &in.q[(size_t) (src * in.padded)];
                    const int32_t sum = iro_rust_dot_i8(xq,wq,static_cast<size_t>(in.in));
                    y[n * stride + o] = std::fma((float) sum, w.scales[(size_t) r] * in.scales[(size_t) src], y[n * stride + o]);
                }
                continue;
            }
            const float * wr;
            if (w.format == Format::F32) {
                wr = static_cast<const float *>(w.values) + r * w.in;
            } else {
                const uint16_t * h = static_cast<const uint16_t *>(w.values) + r * w.in;
                for (int64_t i = 0; i < w.in; i++) row[(size_t) i] = w.format == Format::F16 ? half[h[i]] : bf16_value(h[i]);
                wr = row.data();
            }
            for (const auto & [src, n] : pairs) y[n * stride + o] += dot(wr, in.x + src * w.in, w.in);
        }
    };
    if (w.out >= 32 && w.in * w.out * pairs.size() >= 250000) parallel_for(tiles, one);
    else for (int64_t i=0;i<tiles;++i) one(i);
}

void fill_bias(float * y, int64_t rows, const float * bias, int64_t out) {
    for (int64_t n = 0; n < rows; n++) std::copy(bias, bias + out, y + n * out);
}

// Keep each output tile owned by one thread and resident across taps. This
// preserves the tap and dot accumulation order, including zero padding.
bool conv_rows(const Input & in, int64_t t, const Packed & w, const float * bias, int64_t dilation, float * y) {
    const int64_t weights = w.in * w.out * w.k;
    if (w.format == Format::Int8 || t < 512 || weights > 524288 ||
        t * weights < 2000000 || threads() <= 1) return false;
    static const bool reference = std::getenv("IRODORI_CPU_REFERENCE") != nullptr;
    if (reference) return false;
    std::vector<float> decoded;
    const float * values;
    if (w.format == Format::F32) values = static_cast<const float *>(w.values);
    else {
        decoded.resize((size_t)weights);
        const uint16_t * h = static_cast<const uint16_t *>(w.values);
        for (int64_t i=0; i<weights; ++i)
            decoded[(size_t)i] = w.format == Format::F16 ? f16_to_f32(h[i]) : bf16_value(h[i]);
        values = decoded.data();
    }
    const int64_t pad = (w.k - 1) * dilation / 2;
    const int64_t block = std::max<int64_t>(16, 4096 / std::max(w.in, w.out));
    parallel_for((t+block-1)/block, [&](int64_t tile) {
        const int64_t lo = tile*block, hi = std::min(t, lo+block);
        for (int64_t n=lo; n<hi; ++n) std::copy(bias,bias+w.out,y+n*w.out);
        for (int64_t tap=0; tap<w.k; ++tap) {
            const int64_t shift=tap*dilation-pad;
            const int64_t from=std::max(lo,-shift), to=std::min(hi,t-shift);
            const float * wt=values+tap*w.out*w.in;
            for (int64_t n=from; n<to; ++n) {
                const float * xi=in.x+(n+shift)*w.in;
                float * yi=y+n*w.out;
                for (int64_t o=0;o<w.out;++o) yi[o] += dot(wt+o*w.in,xi,w.in);
            }
        }
    });
    return true;
}

bool conv_rows_int8(const Input& in,int64_t t,const Packed& w,const float* bias,int64_t dilation,float* y) {
    if(w.format!=Format::Int8 || !mat_opt() || t<128 || t*w.in*w.out*w.k<1800000) return false;
    const int64_t pad=(w.k-1)*dilation/2;
    constexpr int64_t block=32;
    static const auto row=std::strcmp(mode(),"fast")==0 ? iro_int8_abs_row : iro_int8_row;
    parallel_for((t+block-1)/block,[&](int64_t tile){
        const int64_t lo=tile*block,hi=std::min(t,lo+block);
        for(int64_t i=lo;i<hi;++i)std::copy(bias,bias+w.out,y+i*w.out);
        for(int64_t tap=0;tap<w.k;++tap){
            const int64_t shift=tap*dilation-pad;
            const int64_t from=std::max(lo,-shift),to=std::min(hi,t-shift);
            auto* wt=static_cast<const int8_t*>(w.values)+tap*w.out*in.padded;
            auto* scales=w.scales.data()+tap*w.out;
            for (int64_t i=from;i<to;++i) {
                const int64_t r=i+shift;
                row(in.q.data()+r*in.padded,wt,scales,in.scales[(size_t)r],
                             (size_t)in.padded,(size_t)w.in,(size_t)w.out,y+i*w.out);
            }
        }
    });
    return true;
}

void conv1d(const float * x, int64_t t, const Packed & w, const float * bias, int64_t dilation, float * y) {
    const Input in(w, x, t);
    Tick tick{detail.conv};
    if (conv_rows_int8(in,t,w,bias,dilation,y) || conv_rows(in,t,w,bias,dilation,y)) return;
    const int64_t pad = (w.k - 1) * dilation / 2;
    fill_bias(y, t, bias, w.out);
    for (int64_t tap = 0; tap < w.k; tap++) {
        std::vector<std::pair<int64_t, int64_t>> pairs;
        for (int64_t n = 0; n < t; n++) {
            const int64_t src = n + tap * dilation - pad;
            if (src >= 0 && src < t) pairs.push_back({src, n});
        }
        product(w, in, tap, pairs, y, w.out);
    }
}

void conv_transpose(const float * x, int64_t t, const Packed & w, const float * bias, int64_t stride, float * y) {
    const Input in(w, x, t);
    Tick tick{detail.conv};
    const int64_t pad = stride / 2, n_out = t * stride;
    if (w.format==Format::Int8 && mat_opt() && std::strcmp(mode(),"fast")==0 &&
        t>=128 && t*w.in*w.out*w.k>=1800000 && w.k==2*stride) {
        constexpr int64_t frames=32;
        parallel_for((t+frames-1)/frames,[&](int64_t tile){
            const int64_t lo=tile*frames*stride, hi=std::min(n_out,lo+frames*stride);
            for(int64_t j=lo;j<hi;++j) std::copy(bias,bias+w.out,y+j*w.out);
            for(int64_t tap=0;tap<w.k;++tap) {
                const int64_t shift=tap-pad;
                // For each input r, output n=r*stride+shift. Take only n in this
                // tile: ceil((lo-shift)/stride) <= r < ceil((hi-shift)/stride).
                const auto ceildiv=[&](int64_t z) {return z>=0?(z+stride-1)/stride:z/stride;};
                const int64_t from=std::max<int64_t>(0,ceildiv(lo-shift));
                const int64_t to=std::min(t,ceildiv(hi-shift));
                const auto* wt=static_cast<const int8_t*>(w.values)+tap*w.out*in.padded;
                const auto* scales=w.scales.data()+tap*w.out;
                for (int64_t r=from;r<to;++r) {
                    const int64_t n=r*stride+shift;
                    iro_int8_abs_row(in.q.data()+r*in.padded,wt,scales,in.scales[(size_t)r],
                                    (size_t)in.padded,(size_t)w.in,(size_t)w.out,y+n*w.out);
                }
            }
        });
        return;
    }
    fill_bias(y, n_out, bias, w.out);
    // Output sample n gets tap n - f * s + pad of each input frame f that reaches it.
    for (int64_t tap = 0; tap < w.k; tap++) {
        std::vector<std::pair<int64_t, int64_t>> pairs;
        for (int64_t f = 0; f < t; f++) {
            const int64_t n = f * stride + tap - pad;
            if (n >= 0 && n < n_out) pairs.push_back({f, n});
        }
        product(w, in, tap, pairs, y, w.out);
    }
}

void snake(const float * x, float * y, int64_t t, int64_t c, const float * alpha, const float * inv_alpha) {
    Tick tick{detail.activation};
    const auto apply = [&](int64_t n) {
        const float * xn = x + n * c;
        float * yn = y + n * c;
        for (int64_t i = 0; i < c; i++) {
            const float s = std::sin(xn[i] * alpha[i]);
            yn[i] = xn[i] + s * s * inv_alpha[i];
        }
    };
    static const bool reference = std::getenv("IRODORI_CPU_REFERENCE") != nullptr;
    if (!reference && t*c >= 131072 && threads()>1) {
        const auto block=std::max<int64_t>(16,16384/c);
        parallel_for((t+block-1)/block, [&](int64_t k) {
            for (int64_t n=k*block; n<std::min(t,(k+1)*block); ++n) apply(n);
        });
    } else {
        for (int64_t n=0; n<t; ++n) apply(n);
    }
}

void snake_conv1d(const float * x, int64_t t, const Snake & s, float * work, const Packed & w, const float * bias,
                  int64_t dilation, float * y) {
    snake(x, work, t, w.in, s.alpha, s.inv_alpha);
    conv1d(work, t, w, bias, dilation, y);
}

void snake_conv_transpose(const float * x, int64_t t, const Snake & s, float * work, const Packed & w, const float * bias,
                          int64_t stride, float * y) {
    snake(x, work, t, w.in, s.alpha, s.inv_alpha);
    conv_transpose(work, t, w, bias, stride, y);
}

void residual_units(float * x, int64_t t, const ResidualUnit * us, int n, float * work) {
    for (int j = 0; j < n; j++) {
        const ResidualUnit & u = us[j];
        std::vector<float> h((size_t) (t * u.conv1->out)), a((size_t) (t * u.conv2->out));
        snake_conv1d(x, t, u.snake1, work, *u.conv1, u.bias1, u.dilation, h.data());
        snake_conv1d(h.data(), t, u.snake2, h.data(), *u.conv2, u.bias2, 1, a.data());
        for (size_t i = 0; i < a.size(); i++) x[i] += a[i];
    }
}

void attention(const float * q, int64_t n_q, const float * k, const float * v, int64_t n_kv, int64_t heads,
               int64_t head_dim, float scale, float * y) {
    const int64_t width = heads * head_dim;
    std::vector<float> w((size_t) n_kv);
    for (int64_t h = 0; h < heads; h++) {
        for (int64_t r = 0; r < n_q; r++) {
            const float * qr = q + r * width + h * head_dim;
            float most = -INFINITY;
            for (int64_t j = 0; j < n_kv; j++) {
                w[(size_t) j] = dot(qr, k + j * width + h * head_dim, head_dim) * scale;
                most = std::max(most, w[(size_t) j]);
            }
            double sum = 0;
            for (int64_t j = 0; j < n_kv; j++) sum += (w[(size_t) j] = std::exp(w[(size_t) j] - most));
            const float inv = (float) (1.0 / sum);
            float * yr = y + r * width + h * head_dim;
            for (int64_t e = 0; e < head_dim; e++) yr[e] = 0;
            for (int64_t j = 0; j < n_kv; j++) {
                const float * vj = v + j * width + h * head_dim;
                const float wj = w[(size_t) j] * inv;
                for (int64_t e = 0; e < head_dim; e++) yr[e] += wj * vj[e];
            }
        }
    }
}

void swiglu(float * a, const float * b, int64_t n) {
    for (int64_t i = 0; i < n; i++) a[i] = a[i] / (1.0f + std::exp(-a[i])) * b[i];
}

void sigmoid_gate(float * y, const float * g, int64_t n) {
    for (int64_t i = 0; i < n; i++) y[i] *= 1.0f / (1.0f + std::exp(-g[i]));
}

}  // namespace

const Kernels & plain_kernels() {
    static const Kernels k{"plain", Precision::F32, pack, conv1d, conv_transpose, snake, snake_conv1d,
                           snake_conv_transpose, residual_units, attention, swiglu, sigmoid_gate};
    return k;
}

}  // namespace irodori
