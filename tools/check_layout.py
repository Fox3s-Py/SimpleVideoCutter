"""Готовит две программы, C и Rust, которые печатают размеры и смещения структур FFmpeg.
Вывод должен совпасть. Запуск из корня проекта:
  python tools/check_layout.py
  third_party/llvm-mingw/bin/x86_64-w64-mingw32-clang.exe -Ithird_party/ffmpeg/include target/layout.c -o target/layout_c.exe
  target/layout_c.exe  и  cargo run -p ff-sys --example layout
После проверки удалить crates/ff-sys/examples."""
import os, re
os.makedirs("crates/ff-sys/examples", exist_ok=True)
os.makedirs("target", exist_ok=True)
src=open('crates/ff-sys/src/binding.rs',encoding='utf8').read()
names="AVFrame AVPacket AVCodecContext AVCodecParameters AVFormatContext AVStream AVIndexEntry AVRational AVChannelLayout AVCodec AVOutputFormat AVInputFormat AVIOContext AVBufferRef AVHWDeviceContext AVHWFramesContext AVPacketSideData AVDictionaryEntry AVProgram AVChapter AVCodecHWConfig AVPixFmtDescriptor AVComponentDescriptor SwsContext AVIOInterruptCB".split()
c=['#include <stdio.h>','#include <stddef.h>']+['#include <%s>'%h for h in ('libavcodec/avcodec.h','libavformat/avformat.h','libavutil/hwcontext.h','libavutil/pixdesc.h','libswscale/swscale.h')]+['int main(){']
r=['use ff_sys::*;use std::mem::{offset_of,size_of};fn main(){']
for n in names:
    m=re.search(r'pub struct %s \{(.*?)\n\}'%n,src,re.S)
    if not m: print('missing',n); continue
    c.append(f'printf("{n} %zu\\n",sizeof({n}));'); r.append(f'println!("{n} {{}}",size_of::<{n}>());')
    for f in re.findall(r'^    pub (?:r#)?(\w+):',m[1],re.M):
        if f.startswith('_') or f.startswith('__'): continue
        cf={'type_':'type'}.get(f,f)
        c.append(f'printf("{n}.{f} %zu\\n",offsetof({n},{cf}));'); r.append(f'println!("{n}.{f} {{}}",offset_of!({n},{f}));')
c.append('return 0;}'); r.append('}')
open('target/layout.c','w').write('\n'.join(c)); open('crates/ff-sys/examples/layout.rs','w').write('\n'.join(r))
