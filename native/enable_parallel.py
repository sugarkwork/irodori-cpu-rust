# The groups write separate output channels. Keeping the tap order preserves each sample's sum order.
from pathlib import Path
p=Path('native/plain_rust.cpp')
s=p.read_text()
s=s.replace('#include "numeric.h"','#include "numeric.h"\n#include "parallel.h"')
start=s.index('    std::vector<float> row((size_t) w.in);',s.index('void product('))
end=s.index('\n}\n\nvoid fill_bias',start)
old=s[start:end]
old=old.replace('    for (int64_t o = 0; o < w.out; o++) {','    for (int64_t o = first; o < last; o++) {',1)
old=''.join('    '+line+'\n' for line in old.splitlines())
s=s[:start]+'''    if (pairs.empty()) return;
    const int64_t tiles = std::min<int64_t>(std::max<int64_t>(1,(w.out+15)/16), threads()*2);
    auto one = [&](int64_t index) {
        const int64_t first = w.out*index/tiles, last = w.out*(index+1)/tiles;
'''+old+'''    };
    if (w.out >= 32 && w.in * w.out * pairs.size() >= 250000) parallel_for(tiles, one);
    else for (int64_t i=0;i<tiles;++i) one(i);'''+s[end:]
p.write_text(s)
