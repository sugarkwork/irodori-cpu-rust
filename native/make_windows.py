from pathlib import Path
u=Path('vendor/irodori-cpu-0.1.4/src/gguf.cpp')
s=u.read_text()
s=s.replace('#include <fcntl.h>\n#include <sys/mman.h>\n#include <sys/stat.h>\n#include <unistd.h>', '#include <windows.h>\n#include <filesystem>\n#include <memory>')
a=s.index('    const int fd = open('); b=s.index('    const auto * base',a)
s=s[:a]+'''    const auto wide=std::filesystem::u8path(path).wstring();
    HANDLE file=CreateFileW(wide.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file==INVALID_HANDLE_VALUE) throw std::runtime_error("cannot open " + path);
    LARGE_INTEGER length{};
    if (!GetFileSizeEx(file,&length) || length.QuadPart<24) { CloseHandle(file); throw std::runtime_error("invalid file size: " + path); }
    size_=static_cast<size_t>(length.QuadPart);
    HANDLE view=CreateFileMappingW(file,nullptr,PAGE_READONLY,0,0,nullptr);
    CloseHandle(file);
    if (!view) throw std::runtime_error("cannot create file mapping: " + path);
    map_=MapViewOfFile(view,FILE_MAP_READ,0,0,0);
    CloseHandle(view);
    if (!map_) throw std::runtime_error("cannot map " + path);
    std::unique_ptr<void,decltype(&UnmapViewOfFile)> guard(map_,UnmapViewOfFile);
'''+s[b:]
s=s.replace('    }\n}\n\nGguf::~Gguf()', '    }\n    guard.release();\n}\n\nGguf::~Gguf()',1)
s=s.replace('munmap(map_, size_)','UnmapViewOfFile(map_)')
a=s.index('    // The pages of a private');b=s.index('\n}',a)
s=s[:a]+'    // Windows reclaims clean mapped pages as needed. No POSIX madvise.'+s[b:]
s=s.replace('if (at_ + n > n_)','if (n > n_ - at_)')
s=s.replace('info.ne.resize(r.get<uint32_t>());','const uint32_t nd=r.get<uint32_t>(); if(nd==0 || nd>4) throw std::runtime_error("invalid dimensions"); info.ne.resize(nd);')
s=s.replace('const size_t data = (r.at() + alignment - 1)', 'if (!alignment || alignment>65536) throw std::runtime_error("invalid alignment");\n    const size_t data = (r.at() + alignment - 1)')
Path('native/gguf_windows.cpp').write_text(s)
