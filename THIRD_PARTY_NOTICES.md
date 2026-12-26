# Third-party notices

This project is AGPL-3.0-or-later. It contains ports of Linux Studio Plugins
DSP units licensed LGPL-3.0-or-later; the ported files keep their origin and
license headers.

## Noto Sans Display

`apostrip-ui/assets/NotoSansDisplay-Regular.ttf` is Noto Sans Display, Copyright
2018 The Noto Project Authors, licensed under the **SIL Open Font License,
Version 1.1**. The full license text is in `apostrip-ui/assets/OFL.txt`.


## LSP Plugins

The gate, compressor, limiter and high-pass filter in `apostrip-core` are Rust ports
of the corresponding Linux Studio Plugins DSP units. LSP is licensed under the
**GNU Lesser General Public License, version 3 or later**; every repository
ships `COPYING` (GPL v3) and `COPYING.LESSER` (LGPL v3), and the source headers
name the Lesser license. The ported files carry `LGPL-3.0-or-later` headers.

Reference revisions:

| Repository | Version | Commit |
|---|---|---|
| [`lsp-dsp-units`](https://github.com/sadko4u/lsp-dsp-units) | 1.0.39 | `b7a2475` |
| [`lsp-dsp-lib`](https://github.com/sadko4u/lsp-dsp-lib) | 1.1.2 | `9ddc099` |
| [`lsp-plugins-gate`](https://github.com/sadko4u/lsp-plugins-gate) | 1.0.40 | `4b5c5b8` |
| [`lsp-plugins-compressor`](https://github.com/sadko4u/lsp-plugins-compressor) | 1.0.41 | `1476cec` |
| [`lsp-plugins-limiter`](https://github.com/sadko4u/lsp-plugins-limiter) | 1.0.38 | `bf8f453` |
| [`lsp-plugins-filter`](https://github.com/sadko4u/lsp-plugins-filter) | 1.0.25 | `0b19d31` |
| [`lsp-tk-lib`](https://github.com/sadko4u/lsp-tk-lib) | 1.0.37 | `a738d2b` |
| [`lsp-plugins-shared`](https://github.com/sadko4u/lsp-plugins-shared) | 1.0.40 | `970d2b2` |

Ported files: `apostrip-core/src/biquad.rs`, `hpf.rs`, `gate.rs`, `compressor.rs`
and `limiter.rs`. The UI theme colours and panel geometry in `apostrip-ui` are
derived from `modern.xml`, `lsp-tk-lib` and the plugin UI XML files in the repositories above.

### Hosted LSP LV2 runtime

The installed APO also hosts the unmodified LSP LV2 DSP/UI binaries. The pinned
build is LSP **1.2.38**, fetched and compiled by `scripts/build-lsp.ps1`
(`lsp-plugins-src-1.2.38.tar.gz`, source SHA256
`85f1e6784b3f417551723f92eb03a0f8f3e697f990c8ca93bf9a0427bbe3b22c`). The
binaries are dynamically loaded, not statically linked; the source archive and
`COPYING`/`COPYING.LESSER` are kept with the build output, and any redistribution
must include the corresponding LSP source or a written offer.

The packaged controller embeds the pinned 1.2.38 LV2 DSP/UI DLLs and TTL bundle
and installs them under `%ProgramData%\ApoStrip\lsp\<version>`. The same
LGPL-3.0-or-later terms and source-offer requirement apply; `LICENSE`,
`LICENSE.LESSER`, `THIRD_PARTY_NOTICES.md` and the font's OFL text are embedded
in the packaged executable and shown in the controller's **About** dialog.

### MinGW-w64 winpthreads

The LSP DLLs statically link the MinGW-w64 winpthreads runtime, licensed as
follows:

```text
Copyright (c) 2011 mingw-w64 project

Permission is hereby granted, free of charge, to any person obtaining a
copy of this software and associated documentation files (the "Software"),
to deal in the Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, sublicense,
and/or sell copies of the Software, and to permit persons to whom the
Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.


/*
 * Parts of this library are derived by:
 *
 * Posix Threads library for Microsoft Windows
 *
 * Use at own risk, there is no implied warranty to this code.
 * It uses undocumented features of Microsoft Windows that can change
 * at any time in the future.
 *
 * (C) 2010 Lockless Inc.
 * All rights reserved.
 *
 * Redistribution and use in source and binary forms, with or without modification,
 * are permitted provided that the following conditions are met:
 *
 *
 *  * Redistributions of source code must retain the above copyright notice,
 *    this list of conditions and the following disclaimer.
 *  * Redistributions in binary form must reproduce the above copyright notice,
 *    this list of conditions and the following disclaimer in the documentation
 *    and/or other materials provided with the distribution.
 *  * Neither the name of Lockless Inc. nor the names of its contributors may be
 *    used to endorse or promote products derived from this software without
 *    specific prior written permission.
 *
 * THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AN
 * ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
 * WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED.
 * IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT,
 * INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING,
 * BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
 * DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
 * LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE
 * OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED
 * OF THE POSSIBILITY OF SUCH DAMAGE.
 */
```

### LGPL v3 notice

```
Copyright (C) Linux Studio Plugins Project <https://lsp-plug.in/>
Copyright (C) 2026 the apostrip-apo authors

This program is free software: you can redistribute it and/or modify it under
the terms of the GNU Lesser General Public License as published by the Free
Software Foundation, either version 3 of the License, or (at your option) any
later version.

This program is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A
PARTICULAR PURPOSE.  See the GNU Lesser General Public License for more details.

You should have received a copy of the GNU Lesser General Public License along
with this program.  If not, see <https://www.gnu.org/licenses/>.
```
