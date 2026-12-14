#include "gguf.h"
#include "synthesizer.h"
#include "options.h"
#include <algorithm>
#include <cmath>
#include <exception>
#include <string>
#include <vector>
struct Iro {
    irodori::Gguf model;
    irodori::Kernels kernels;
    irodori::Synthesizer synth;
    irodori::Options options;
    irodori::Voice voice;
    std::vector<int16_t> pcm;
    Iro(const char* path, const char* precision)
        : model(path), kernels(irodori::select_kernels(irodori::parse_precision(precision),nullptr)),
          synth(model,kernels), options(model,synth) {}
};
static thread_local std::string last_error;
extern "C" {
const char* iro_error() noexcept { return last_error.c_str(); }
Iro* iro_open(const char* model, const char* precision, int threads) noexcept {
    try { irodori::set_threads(threads); return new Iro(model,precision); }
    catch (const std::exception& e) {last_error=e.what();}
    catch (...) {last_error="native error";}
    return nullptr;
}
void iro_close(Iro* h) noexcept {delete h;}
int iro_voice(Iro* h,const char* voice) noexcept {
    try {h->voice=*voice?h->synth.load_voice(voice):irodori::Voice{};return 1;}
    catch (const std::exception& e) {last_error=e.what();}
    catch (...) {last_error="native error";}
    return 0;
}
int iro_tags(const Iro* h) noexcept {return h->synth.has_tags();}
int iro_mf(const Iro* h) noexcept {return h->synth.meanflow();}
int iro_steps(const Iro* h) noexcept {return h->synth.default_steps();}
int iro_rate(const Iro* h) noexcept {return h->synth.sample_rate();}
const int16_t* iro_say(Iro* h,const char* text,const char* options,uint64_t seed,size_t* n,double* stages) noexcept {
    *n=0;
    try {
        const auto result=h->synth.synthesize(h->options.request(text,irodori::parse_flat_object(options),seed),h->voice);
        h->pcm.resize(result.samples.size());
        for (size_t i=0;i<h->pcm.size();++i) {
            const float x=result.samples[i];
            if(!std::isfinite(x)) throw std::runtime_error("non-finite audio");
            h->pcm[i]=static_cast<int16_t>(std::round(std::clamp(x,-1.0f,1.0f)*32767.0f));
        }
        *n=h->pcm.size();
        stages[0]=result.text_seconds; stages[1]=result.sampling_seconds; stages[2]=result.codec_seconds;
        return h->pcm.data();
    } catch (const std::exception& e) {last_error=e.what();}
      catch (...) {last_error="native error";}
    return nullptr;
}
}
