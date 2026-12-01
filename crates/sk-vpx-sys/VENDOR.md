# Vendored libvpx

|          |                                                                                                                                                   |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| upstream | <https://chromium.googlesource.com/webm/libvpx> (mirror <https://github.com/webmproject/libvpx>)                                                  |
| release  | **v1.17.0** "Yellowbilled Duck" (2026-08-07), commit `6df3ec34557879fff673706f4a1d9fbd0f3a6f0e`                                                   |
| tarball  | `https://github.com/webmproject/libvpx/archive/refs/tags/v1.17.0.tar.gz`                                                                          |
| sha256   | `1020f184046187baa2985dbde38e0691f49c44088bca7a1842b0236c6081dc0a`                                                                                |
| licence  | BSD 3-Clause (`libvpx/LICENSE`) plus Google's Additional IP Rights Grant for the WebM codecs (`libvpx/PATENTS`); contributors in `libvpx/AUTHORS` |

`libvpx/` is **pristine**: every file in it is byte-for-byte upstream, and
nothing in it is edited. What this crate changes about libvpx it changes from
outside: the generated headers under `config/` (with the symbol prefix in
`config/prefix/`), three C files of its own under `csrc/`, and which files
`build.rs` compiles. `tools/vendor-libvpx.ts`
rewrites `libvpx/` and `config/` from the release; a clean `git status` after
running it is the audit.

What it is for: the VP9 video stickers and video emoji of `<sk-sticker>`
(`crates/sk-sticker/src/video/`). Media Foundation cannot play them: its only
VP9 decoder is a Store package the user can remove, and it drops the alpha
stream (W0, `research/reports/m26/stickers-1.md`). libvpx is what Chromium
decodes the same files with.

## What is vendored

| what                            |                                                                                                    |
| ------------------------------- | -------------------------------------------------------------------------------------------------- |
| `sources.txt`                   | the 74 C files `build.rs` compiles: 44 for every target, 9 x86 intrinsics files, 21 aarch64 (NEON) |
| the headers those reach         | 89, found by following `#include "..."` from the sources and from the generated headers            |
| `LICENSE`, `PATENTS`, `AUTHORS` | the licence terms, next to the code they cover                                                     |

166 files, 2 MB, out of the release's 27 MB. **Not** vendored:

- VP8, the VP9 encoder, every encoder-side DSP file, postprocessing.
- The assembly (`*.asm`): the build has no nasm/yasm (below). On arm the
  assembly is 32-bit only; aarch64 is all intrinsics.
- The aarch64 files past ARMv8.0-A (`*_neon_dotprod.c`, `*_neon_i8mm.c`,
  `*_sve.c`, `*_sve2.c`) and the 32-bit arm ones (`aarch32_cpudetect.c`).
- Other architectures' code and headers (`mips/`, `ppc/`, `loongarch/` and
  their `vpx_ports/` headers): the `generic` configuration is plain C.
- `vpx_mem/vpx_mem.c`: `csrc/sk_vpx_mem.c` replaces it (below).
- The build system (`configure`, `*.mk`, `build/`), tools, examples, tests,
  test vectors, `third_party/`.

## The build

`build.rs` compiles with `cc` from checked-in headers. No `configure`,
`make`, nasm or yasm runs at build time, and nothing is fetched. Three
configurations, all made by libvpx's own `configure` with
`--disable-vp8 --disable-vp9-encoder --enable-vp9-decoder --disable-multithread --size-limit=4096x4096`
(plus the usual `--disable-examples/tools/docs/unit-tests/webm-io/libyuv/postproc`):

| `config/`       | target                                 | what it is                                                    |
| --------------- | -------------------------------------- | ------------------------------------------------------------- |
| `x86_64-msvc/`  | `configure --target=x86_64-win64-vs17` | x86_64 with MSVC: SSE2…AVX2 intrinsics, runtime CPU detection |
| `aarch64/`      | `configure --target=arm64-linux-gcc`   | aarch64 Linux and macOS: NEON intrinsics, called directly     |
| `generic/`      | `configure --target=generic-gnu`       | every other target: C only                                    |
| `vpx_version.h` | `build/make/version.sh`                | shared                                                        |

`SK_VPX_CONFIG=generic` forces the C build on x86_64 MSVC and aarch64 as
well: the tests use it as the reference (below).

`aarch64/` also takes `--disable-runtime-cpu-detect --disable-neon_dotprod
--disable-neon_i8mm --disable-sve --disable-sve2`. NEON is part of ARMv8.0-A,
the baseline, so the rtcd headers name the `*_neon` functions directly, with
no dispatch; everything past ARMv8.0 stays off, because it would need runtime
detection to keep that baseline. `arm_cpu_caps()` (`aarch64_cpudetect.c`) is
then a constant. configure gives `arm64-linux-gcc` and `arm64-darwin-gcc`
the same rtcd headers and `vpx_config.h`, so one directory serves both.

The three choices worth knowing:

- **`--disable-multithread`.** Every decoder runs on its caller's thread with
  `threads = 1`; the sticker worker pool is the parallelism. In this
  configuration libvpx's `once()` is a plain flag, so `src/lib.rs` runs
  libvpx's process-wide set-up (`vp9_rtcd`, `vpx_dsp_rtcd`, `vpx_scale_rtcd`,
  `vp9_init_intra_predictors`) under a `std::sync::Once` before any decoder
  decodes.
- **`--size-limit=4096x4096`.** A frame header claiming more is refused
  before anything is allocated (the sticker contract calls such a file
  unsupported).
- **Always optimised, `NDEBUG`.** `build.rs` compiles libvpx at `/O2`
  (`-O2`) with no debug info in every cargo profile: a debug build of the
  decoder is many times slower and nobody steps through it. `NDEBUG` makes
  it a release build of libvpx: its `assert`s are internal invariants, and a
  damaged file must not abort the process through one.

### No nasm: the rtcd patch and the asm shim

libvpx's x86 SIMD is part intrinsics (`*_sse2.c`, `*_ssse3.c`, `*_avx2.c`),
part nasm assembly. This crate builds the intrinsics only. Two things in
libvpx assume the assembly is there, and both are handled outside
`libvpx/`:

1. **47 rtcd entries exist only as assembly** (`config/asm-only.txt`): the
   intra predictors' SSE2/SSSE3 versions, `vpx_convolve_copy_sse2`,
   `vpx_convolve_avg_sse2` and `vpx_iwht4x4_16_add_sse2`. The vendor tool
   points each back at what a CPU without it would run: in
   `config/x86_64-msvc/vpx_dsp_rtcd.h` a `#define NAME NAME_sse2` becomes
   `#define NAME NAME_c` (34 lines) and an
   `if (flags & HAS_SSSE3) NAME = NAME_ssse3;` dispatch line is dropped (13
   lines). The header says so at its top. The tool fails if an entry stops
   matching exactly one line, so a version bump cannot leave the list wrong
   silently; a bump that adds an asm-only entry fails to link with that
   name unresolved, and it goes into the list.
2. **46 assembly helpers are called by the intrinsics code**
   (`csrc/sk_vpx_asm_shim.c`): `vpx_filter_block1d{4,8,16}_{h,v}{2,8}[_avg]_{sse2,ssse3}`,
   the 1-D filters that libvpx's SIMD convolutions (`FUN_CONV_1D/2D` in
   `vpx_dsp/x86/convolve.h`) hand some widths, tap counts and the averaging
   (compound prediction) variants to, and `vpx_clear_system_state` (`emms`;
   no MMX code is linked, so a no-op). The SSSE3 8-tap helpers an SSSE3 or
   AVX2 CPU reaches are built from libvpx's own SSSE3 intrinsics (16 wide is
   two 8-wide halves; an averaging helper filters into a scratch block and
   then `pavgb`s it into the destination, as the asm does). The rest (the
   bilinear 2-tap helpers, which libvpx's encoder never selects; the 4-wide
   vertical 8-tap; the SSE2 8-tap helpers only a CPU without SSSE3 reaches)
   are `vpx_convolve8_c`'s arithmetic, scalar.

Measured in W0 against the full nasm build: the intrinsics-only decoder is
4 % slower at 512² (0.445 against 0.428 ms a frame, colour and alpha) and
decodes bit-exactly the same.

### The allocator: `csrc/sk_vpx_mem.c`

libvpx's `vpx_memalign`/`vpx_malloc`/`vpx_calloc`/`vpx_free`, with
`vpx_mem.c`'s arithmetic and overflow guard, plus a small header on each block
naming the decoder that paid for it. `Decoder::memory()` is therefore exact,
and `Decoder::set_memory_limit()` can cap a decoder: past the cap an
allocation fails the way an out-of-memory does inside libvpx, which handles
it. The account is chosen by the calling thread (`src/lib.rs` brackets each
libvpx call); with `--disable-multithread` every allocation happens on that
thread, inside that call.

## Symbol prefix: `config/prefix/`

sk-app links libwebrtc too (`webrtc-sys`, for calls), and its prebuilt
`webrtc.lib` bundles Chromium's libvpx (v1.15.2-142-g9a7674e1a in
`win-x64-release-webrtc-51ef663`): VP8 and VP9, encoder and decoder. Both
copies define `vpx_malloc`, `vpx_codec_decode`, the `vp9_*` decoder and the
rest, so the link either fails (LNK2005) or, depending on which objects the
linker pulls first, succeeds with one copy's functions serving both. Worse,
libvpx's rtcd function pointers (`vpx_convolve8` and the other dispatched
DSP functions) are common symbols, which the linker merges with no error:
two libvpx would share them, each one's set-up writing the pointers the
other calls through.

So every C file this crate compiles gets `config/prefix/<configuration>.h`
force-included (`/FI`, or `-include`): a `#define NAME vnvpx_NAME` for each
symbol this libvpx defines that another copy would define too, 470 for
`x86_64-msvc`, 428 for `aarch64` and 328 for `generic`. `src/lib.rs` and the tests link to the
`vnvpx_*` names (`#[link_name]`). Left alone: the crate's own `sk_vpx_*`,
and the COMDATs the linker merges by design ("pick any": inline CRT
functions, SIMD constants, string literals).

Reusing libwebrtc's libvpx instead was weighed and refused: an older libvpx
built with threads and assembly, no exact memory account or cap
(`sk_vpx_mem.c` is ours), and `sk-sticker` and its tests would link the
86 MB call stack to decode a sticker.

`tools/prefix-symbols.ts` regenerates the headers from an unprefixed build,
then builds with them and checks that every such symbol is `vnvpx_*`;
`--check` only checks. On Windows it does `x86_64-msvc` and `generic` from
`dumpbin /symbols`; on an aarch64 macOS or Linux host it does `aarch64` from
`nm` (every global symbol the library defines). Run it after any change to
`sources.txt`, `csrc/` or the generated headers (a version bump), on both:

```
bun crates/sk-vpx-sys/tools/prefix-symbols.ts
```

A symbol it misses links unprefixed and would collide again; the check
names it. The tool builds into `target/sk-vpx-symbols/<configuration>`
(about 100 MB for both); nothing else uses that directory, so delete it
afterwards: the next run builds it again from scratch.

## Verified

`cargo test -p sk-vpx-sys` (and `--features shim-stats` to see the counts):

- **Every shim helper against libvpx's C** (`vpx_convolve8_{,avg_}{horiz,vert}_c`):
  every phase of every VP9 kernel table it can be handed, heights 1 to 100,
  noise with runs of 0 and 255.
- **Every SIMD convolution against its C**: `vpx_convolve8{,_avg}{,_horiz,_vert}`
  for SSE2, SSSE3 and AVX2, every kernel table, every block size 4…64.
- **The decoder at every SIMD level against the pure-C hash**:
  `testdata/compound.ivf` (5 KB, 48 frames, 8 hidden alt-ref frames, sub-pixel
  motion and compound prediction) decoded with libvpx's dispatch set as a CPU
  with only SSE2, with SSSE3, with AVX2, and with the rtcd C fallbacks, each
  in a child process. All four give the hash of `SK_VPX_CONFIG=generic` (pure
  C), which is also the hash of ffmpeg's native VP9 decoder and of ffmpeg's
  libvpx for the same file. With `shim-stats` the run shows the clip reaching
  the SSE2 8-tap shims (~5400 calls), the SSSE3 8-tap and 8-tap averaging
  shims (~2400 and ~480) and, at AVX2, the 4/8-wide averaging shims (~200).
- **aarch64** (run on Apple Silicon): every NEON convolution against its C,
  every kernel table and block size, and the clip decoded with the NEON
  build gives the pure-C hash above. At 72×56 the NEON decoder takes 17 µs
  a frame against the C build's 38 µs (release, M-series Mac mini).
- Damaged input (noise, every prefix of the keyframe, bit flips through the
  whole stream): errors, never a crash, and the decoder decodes the next
  keyframe.

## Two libvpx behaviours the wrapper works around

- **`VPX_SIMD_CAPS` does nothing on Windows.** `vpx_ports/x86.h` replaces
  `getenv` with `NULL` under `WINAPI_FAMILY_PARTITION(WINAPI_FAMILY_APP)`,
  which a current Windows SDK defines as always true. So no environment
  variable can change the dispatch (good for production); the SIMD-level test
  sets libvpx's dispatch pointers itself instead.
- **A failed frame can leak a frame buffer.** When a frame fails after its
  header has claimed its reference slots (a truncated keyframe, say),
  `release_fb_on_decoder_exit` gives back the old references but not the new
  frame's claims. A dozen such errors and the context has no free buffer,
  even for a good keyframe ("Unable to find free frame buffer"). So
  `Decoder::decode` starts from a fresh libvpx context after any error; the
  next frame needs to be a keyframe, which libvpx would have required anyway.

## Bumping the version

1. Edit `VERSION`, `RELEASE_URL` and `SHA256` in `tools/vendor-libvpx.ts`.
2. From Git Bash (configure is a bash script; rtcd.pl needs perl; the generic
   and aarch64 configures probe `clang`, which stands in for gcc; for aarch64
   it runs as `clang --target=aarch64-pc-windows-msvc`, with the Windows SDK's
   headers and `lld`, so LLVM's `lld` must be installed with it):
   ```
   bun crates/sk-vpx-sys/tools/vendor-libvpx.ts
   ```
   It downloads and checks the tarball, runs `configure` for the three
   configurations, generates the rtcd and version headers, applies
   `config/asm-only.txt`, and rewrites `libvpx/` from `sources.txt` and the
   include closure. `--src <extracted release>` skips the download.
3. If the link fails on an unresolved `*_sse2`/`*_ssse3`/`*_avx2` that rtcd
   names: add it to `config/asm-only.txt` and re-run. On an unresolved
   `vpx_filter_block1d*`: add it to `csrc/sk_vpx_asm_shim.c` and to the
   helper test. On a missing source: add it to `sources.txt`; on aarch64, an
   unresolved `*_neon` is a NEON file `sources.txt`'s `[aarch64]` lacks.
4. `bun crates/sk-vpx-sys/tools/prefix-symbols.ts` on Windows (MSVC) and on
   an aarch64 Mac or Linux machine: the symbol prefix headers for the new
   symbol set.
5. `cargo test -p sk-vpx-sys --features shim-stats`, and the same with
   `SK_VPX_CONFIG=generic` (in its own `CARGO_TARGET_DIR`): both must print
   the same clip hash, and `it_is_the_vendored_release` checks the version.
   Then `cargo test -p sk-vpx-sys --target aarch64-apple-darwin` (or
   `aarch64-unknown-linux-gnu`) on an aarch64 machine.
6. Update the table at the top.
