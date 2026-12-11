---
title: x360-xma
type: readme
audience: developer
status: current
owner: audio
last-reviewed: 2026-12-11
---
# x360-xma

An XMA2 audio decoder: FFmpeg's `xma2` decoder (`libavcodec/wmaprodec.c`, FFmpeg 9.0) translated to Rust, so the
Xbox 360's EA-XMA sounds are decoded in process instead of by running ffmpeg once per sound. It follows FFmpeg's C
code operation for operation, from the WAV demuxer's packets to libswresample's 16-bit samples, and gives
`ffmpeg -cpuflags 0`'s samples to the bit on every XMA stream of BFBC2's Xbox 360 copy and of Battlefield 1943. The
proof is the bfbc2-tool-suite's spec rule `XMA-DEC-1` (`spec/formats/audio.md`) and its measurements in
`rust/BENCHMARKS.md`, section "PR1b-1c".

## Usage
```rust
let d = x360_xma::decode(packets, channels, rate, byte_rate)?; // one stream of 1 or 2 channels
let pcm = x360_xma::to_s16(&d.planar);                         // interleaved, as ffmpeg's s16le
```

`decode_riff` does the same for a whole RIFF file, and `parse_riff` reads its header.

## Tests
```powershell
cargo test --locked -p x360-xma
```

## Licence

This crate is a translation of FFmpeg's code and tables (`wmaprodec.c`, `wmaprodata.h`, `wma.c`, `vlc.c`,
`libavutil/tx_template.c`, `float_dsp.c`, `sinewin_tablegen.h`, `wavdec.c`, `pcm.c`, `decode.c`), whose authors hold
their copyright (Baptiste Coudurier, Benjamin Larsson, Ulion, Sascha Sommer, Lynne and the other FFmpeg
developers). It is therefore licensed under FFmpeg's licence, the **GNU Lesser General Public License, version 2.1
or (at your option) any later version** (`license = "LGPL-2.1-or-later"` in its `Cargo.toml`), not under the
workspace's MIT licence. The licence's text is `LICENSE` beside this file. The rest of the workspace (MIT, the
repository's `LICENSE`) uses it only behind the `xma` Cargo feature (`x360-frostbite`'s and the `xenolith`
application's, on by default): built with `default-features = false`, a crate links no LGPL code. Its source is this
folder. The decision is recorded in [ADR 0001](../../docs/decisions/0001-mit-with-an-lgpl-xma-crate.md).

FFmpeg is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty
of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU Lesser General Public License for more details:
<https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html>.
