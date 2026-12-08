# Third-party components

Every component linked into a shipped binary, its licence, and whether that licence allows the owner's model (free permissive
binaries, paid closed source). A GPL or LGPL component is never allowed. Checked before the component is first used.

| Component | Used by | Licence | Compatible | Checked |
|---|---|---|---|---|
| Rust standard library (statically linked) | every Rust program (sdtic since 23 Nov 2026) | MIT OR Apache-2.0 | yes; its notice ships with the binaries | 23 Nov 2026 |
| SQLCipher Community Edition 4.14.0 (distribution package `libsqlcipher2`, dynamically linked) | the store (E1) | SQLite core: public domain; Zetetic's encryption code (`src/crypto_*.c`, `sqlcipher.c/.h`): **BSD-3-Clause** - the binary distribution must reproduce Zetetic's copyright notice and the licence in its documentation | yes | 23 Nov 2026, `/usr/share/doc/libsqlcipher-dev/copyright` |
| OpenSSL libcrypto 3 (linked by SQLCipher; 3.5.10 on dsk, Debian 13) | SQLCipher's AES / HMAC | Apache-2.0 | yes | 8 Dec 2026 (ldd: libcrypto.so.3; corrected from "4") |
| zlib, zstd (linked by SQLCipher) | compression in SQLite tools | zlib licence; zstd dual BSD-3-Clause / GPLv2 - used under BSD | yes | 23 Nov 2026 (ldd) |

| libsodium 1.0.22 (distribution package, dynamically linked) | field encryption, blind indexes, journal hashing (E1) | ISC (Frank Denis); parts BSD-2-Clause (scrypt) | yes | 23 Nov 2026, `/usr/share/doc/libsodium-dev/copyright` |

| Unicode Character Database 17.0.0 and DUCET `allkeys-17.0.0.txt` (distribution package `unicode-data` 17.0.0-2; used at build time to generate pinned tables checked into the source) | normalisation, case folding, collation, display width, graphemes (E2b) | Unicode, Inc. License Agreement - Data Files and Software (Unicode License v3 terms): permissive; its copyright and permission notice ships with the binaries and the source | yes | 23 Nov 2026, `/usr/share/doc/unicode-data/copyright` |
| Unicode CLDR 49.0.0 JSON data (`cldr-core`, `cldr-numbers-full`, `cldr-dates-full`, `cldr-localenames-full` from the npm registry, pinned in `thirdparty/downloads/`, `thirdparty/cldr/PINNED.txt`; read at build time by `cldr-gen` to generate tables checked into the source) | locales and currencies: number marks, currency symbols and patterns, month / day names, date and time patterns (the LC round) | Unicode License v3 (`Unicode-3.0`) for the data: permissive; its notice (`thirdparty/cldr/LICENSE`) ships with the binaries and the source.  The same file restricts the text of UTS #35, which WebMV neither uses nor ships | yes | 3 Dec 2026, the package's LICENSE read; owner: *"Yes, download"* |

## Rust crates (vendored, statically linked) - for the report writer's PDF, 24 Nov 2026

Chosen under the owner's "your choice on pdf builder" (23 Nov) and fetched when the PDF stage started (owner, 24 Nov: "the report
writer does need to actually print documents"): `pdf-writer` 0.15.0, `subsetter` 0.2.6, `ttf-parser` 0.25.1, `rustybuzz` 0.20.1 and
their dependencies - **36 crates**, fetched once with `cargo vendor --versioned-dirs` into `thirdparty/cargo-vendor/` (cargo's
checksums in each crate's `.cargo-checksum.json`), the workspace pointed at them offline (`tfmd/.cargo/config.toml`), every licence
passed by `thirdparty/check-crates.py` (36 / 36): MIT, Apache-2.0, Zlib, Unlicense, BSL-1.0 (ryu), and the Unicode-3.0 terms for
`unicode-ident` / `unicode-properties` data.  Each crate's licence text ships with the binaries' notices.  **Added 24 Nov 2026**
(owner: "yes", to compressing the report writer's PDFs): `miniz_oxide` 0.8.9 (MIT OR Zlib OR Apache-2.0; pure Rust deflate) and its
dependency `adler2` 2.0.1 (0BSD OR MIT OR Apache-2.0), 436 KB - the gate now passes 38 / 38.  Fonts are not vendored:
the PDF uses the server's installed fonts (Ubuntu's `fonts-noto-core`, SIL OFL 1.1 - embedding permitted), which the installer
requires.

## Rust toolchain targets (development tools, not shipped)

| What | Why | Licence | When |
|---|---|---|---|
| `rust-std` for `wasm32-unknown-unknown` (rustc 1.100.1, via `rustup target add`, verified by rustup; `libstd` sha256 `b728f9f39fb6d57399f1668f18641a6fbf81c084febaf27e7924b45105c94dd5`) | the trial of WebMV's BASIC engine compiled to WebAssembly (browser BASIC) | MIT OR Apache-2.0 (as Rust) | 2 Dec 2026, owner: *"yes, approve the trial and the download"* |

## Browser code (served by tfmd to the studio, E7) and development tools - downloaded with the owner's word, 23 Nov 2026

Pinned in `thirdparty/packages.txt`, fetched by `thirdparty/fetch.sh` (curl, each checked against the registry's
sha512 integrity value: 17 of 17 OK on 23 Nov 2026), tarballs in `thirdparty/downloads/`, unpacked in `thirdparty/extracted/`.

| Component | Used by | Licence | Compatible | Checked |
|---|---|---|---|---|
| CodeMirror 6: `@codemirror/` state 6.7.6, view 6.43.15, language 6.13.1, commands 6.11.1, search 6.7.2, autocomplete 6.20.4, lint 6.9.8, streamparser 6.0.0; `@lezer/` common 1.5.6, highlight 1.2.5, lr 1.4.12; style-mod 4.1.5, w3c-keyname 2.2.8, crelt 1.0.7, `@marijn/find-cluster-break` 1.0.4 (bundled into one file, served) | the studio's code editor | MIT (Marijn Haverbeke and others); the notice ships with the served bundle | yes | 23 Nov 2026, each package's `LICENSE` |
| esbuild 0.28.2 (`@esbuild/linux-x64`, build tool only; nothing of it ships) | bundling CodeMirror once | MIT (its `package.json`; the platform package carries no licence file) | yes | 23 Nov 2026 |
| Deno 2.9.8 (`deno-x86_64-unknown-linux-gnu.zip`, development only; nothing of it ships) | JS tests and type checks | MIT | yes | 23 Nov 2026, sha256 matched its published `.sha256sum` |

**REMOVED 2 Dec 2026 (W0, no terminal applications): xterm.js `@xterm/xterm` 6.0.0** (MIT, the xterm.js authors; it was the studio's
planned browser terminal, never served). Its pinned line is gone from `thirdparty/packages.txt`, its entries (`xterm.js`, `xterm.css`),
its `vendor.sh` lines and its downloaded archive are deleted, and its notice is gone from the console's `vendor/NOTICES.txt`. The spike's
files stay in the private `thirdparty/spike/` as the record. Owner, 2 Dec 2026: *"I think we drop the terminal."*

**Sheets and documents** (owner: "yes download the six sheet and document libraries", 23 Nov 2026). Dependency trees resolved without
npm by `thirdparty/resolve.py`, which refuses any package whose declared licence is not MIT / ISC / BSD-2 / BSD-3 / Apache-2.0 / 0BSD /
Unlicense / CC0 / BlueOak / Zlib (an `OR` licence is taken under its allowed branch). Pinned lists `thirdparty/packages-docs.txt` (45)
and `packages-sheets.txt` (136); all 181 fetched and matched the registry's sha512.

| Component | Used by | Licence | Compatible | Checked |
|---|---|---|---|---|
| Univer 1.6.1 open-source packages (`@univerjs/` presets sheets-core / filter / sort / conditional-formatting / data-validation and their 136-package tree, incl. React, rxjs) | sheets (studio 4a) | Apache-2.0 (Univer, DreamNum); MIT and others for the tree, every one on the allow-list | yes | 23 Nov 2026; `@univerjs/telemetry` read: an interface only (827 bytes), sends nothing; every URL in Univer's ES code is an example, a doc link or a comment |
| SheetJS CE `xlsx` 0.20.3 (from cdn.sheetjs.com, not npm) | xlsx / ods / csv in and out | Apache-2.0 | yes | 23 Nov 2026, its LICENSE; sha256 `8dc73fc3b00203e72d176e85b50938627c7b086e607c682e8d3c22c02bb99fe8` recorded on first download (the CDN publishes no checksum) |
| PDF.js `pdfjs-dist` 6.5.438 | document viewer, PDF text | Apache-2.0 | yes | 23 Nov 2026 |
| ProseMirror (model 1.25.13, state 1.4.4, view 1.43.1, transform 1.12.7, commands, keymap, history, schema-basic, schema-list, inputrules, dropcursor, gapcursor; orderedmap, rope-sequence) | rich-text editor | MIT | yes | 23 Nov 2026 |
| mammoth 1.13.0 and its tree (jszip 3.10.2 under MIT of "MIT OR GPL-3.0-or-later"; pako MIT AND Zlib; lop, option, dingbat-to-unicode BSD-2; duck 0.1.12 declares "BSD", its LICENSE read: BSD-2-Clause text) | .docx import | BSD-2-Clause | yes | 23 Nov 2026 |
| docx 9.16.0 (fflate, nanoid) | .docx export | MIT | yes | 23 Nov 2026 |

**The CSP spike** (23 Nov 2026, `thirdparty/spike/RESULTS.md`; re-run by the verifier, same results; bundles rebuilt byte-identical):
all eight libraries work under the console's exact CSP, none loosened - CodeMirror mounted in a shadow root; xterm.js and Univer with
`thirdparty/entries/cspstyle.js` (script-made `<style>` elements become adopted stylesheets; loaded only on the terminal and sheet
pages); PDF.js with `useWasm: false` (its WebAssembly needs `'wasm-unsafe-eval'` - a documented admin loosening, off as delivered).
Univer's bundle is 12.6 MB raw / 2.9 MB gzip (loaded only on sheet pages). **Measured (23 Nov 2026, from esbuild's metafile)**:
5.82 MB is `engine-render`, almost all of it hyphenation patterns, one module per language (af, as, be, bg, ... de-1901, el-polyton,
...), which esbuild inlines because the bundle is built as one file; `franc-min` is 0.17 MB and the network plugin less. **Fixed (23
Nov 2026)**: Univer is built with esbuild's code splitting - the entry 7.6 MB raw / 1.83 MB gzip (was 12.6 / 2.86), 77 per-language
hyphenation chunks loaded only when a sheet hyphenates in that language (every language stays available), one 577-byte shared chunk;
a sheet page's first load about 1.85 MB gzip (was 2.88); the presets replaced by individual plugins with Univer's network plugin left
out; unreachable chunks pruned; 82 files served under `/vendor/` with immutable caching, anything unlisted 404; the CSP unchanged
(dynamic `import()` of a same-origin chunk is allowed by `script-src 'self'`). The verifier rebuilt from clean: `SHA256SUMS` identical
(92 files); the Univer CSP spike: 0 violations. The six bundled packages that ship no licence file now have their upstream texts in `thirdparty/notices-extra/`
(sources in its `SOURCES.txt`; three came from README licence sections because the repositories have no licence file;
`ot-text-unicode` declares ISC but its README says MIT - both permissive, recorded); `mknotices.py` uses them, and
`dist/NOTICES.txt` now has a licence text for all 142 bundled packages, none missing (23 Nov 2026).

**Form widgets and charts** (owner: "yes", 24 Nov 2026, to UI5 Web Components and Apache ECharts). Resolved without npm by
`thirdparty/resolve.py` (no package refused), pinned in `thirdparty/packages-ui5.txt` (18 packages, all fetched and matched the registry's
sha512 on 24 Nov 2026), built by `thirdparty/vendor-ui5.sh` into `thirdparty/dist-ui5/` (separate from `dist/`; CSP spike results in
`thirdparty/spike/RESULTS.md`, 24 Nov 2026). Newest release at least two weeks old: UI5 2.28.1 (2.29.0 is 18 Nov). `@ui5/webcomponents-fiori`
was not taken (not needed; it would add `@zxing/library` MIT and `ts-custom-error` MIT). "Bundled" is from esbuild's metafile; the licence of
each is its `package.json` field, with its `LICENSE` file read in the package.

| Component | Used by | Licence | Compatible | Checked |
|---|---|---|---|---|
| UI5 Web Components (SAP): `@ui5/webcomponents`, `-base`, `-icons`, `-localization`, `-theming` 2.28.1 (bundled, code-split); `-icons-business-suite`, `-icons-tnt` 2.28.1 (in the tree, not bundled) | the studio's forms: date, time and datetime pickers, combo box, multi-input, dialog, tabs, toolbar, menu, file uploader, busy indicator, toast | Apache-2.0 (each package's `LICENSE.txt`) | yes | 24 Nov 2026 |
| `@sap-theming/theming-base-content` 11.36.4 (its "72" font files, 6 woff2, copied into the served directory) | UI5's font; the files are served by tfmd, never fetched from a CDN (UI5's default points at cdn.jsdelivr.net; switched off) | Apache-2.0 declared and the `LICENSE.txt` is the Apache text; **no separate font licence in the tarball - confirm before the fonts ship** | yes, pending the font confirmation | 24 Nov 2026 |
| Apache ECharts `echarts` 6.1.0 (bundled; carries d3 code under `licenses/LICENSE-d3`) | report and dashboard charts (SVG and canvas renderers) | Apache-2.0 (`LICENSE`, `NOTICE`); d3 part BSD-3-Clause (Mike Bostock) | yes; both notices ship with the bundle | 24 Nov 2026 |
| `zrender` 6.1.0 (bundled; ECharts' renderer) | ECharts | BSD-3-Clause (Baidu) | yes | 24 Nov 2026, its `LICENSE` |
| `tslib` 2.3.0 (bundled; the version zrender pins) | zrender | 0BSD | yes | 24 Nov 2026, its `LICENSE.txt` |
| `lit-html` 2.8.0, `@lit-labs/ssr-dom-shim` 1.6.0 (UI5 base's dependencies; **not bundled** - esbuild's metafile shows no input from them) | nothing shipped | BSD-3-Clause (Google); `ssr-dom-shim` ships no licence file, its `package.json` and source headers say BSD-3-Clause | yes | 24 Nov 2026 |
| `@types/jquery`, `@types/openui5`, `@types/qunit`, `@types/sizzle`, `@types/trusted-types` (type declarations, pulled by UI5's localization package; never unpacked into the build) | nothing | MIT | yes | 24 Nov 2026 |

**Test-only**: MCP 2026-07-28 JSON Schema (`thirdparty/mcp/schema.json`, commit `ac00313f`, sha256 `907dcebc...b551`, Apache-2.0 /
MIT; `thirdparty/mcp/PINNED.txt`) - used by the MCP tests to validate tfmd's messages; nothing of it ships. Downloaded 23 Nov 2026 with
the owner's word ("Yes, download it").

**Test-only**: Unicode UCA 17.0.0 `CollationTest.zip` (`thirdparty/unicode/`, sha256 `9ba92cb7...bb10`, Unicode License v3 in
`license.txt`; `PINNED.txt`) - its allkeys is byte-identical to the distribution's that built tfmd's tables. Downloaded 23 Nov 2026
with the owner's word. Note: `/Public/UCA/latest/` is already 18.0.0; the 17.0.0 files are under `/Public/17.0.0/uca/`.

**Test and build-time only**: Unicode 17.0.0 UCD files and `allkeys.txt` (`thirdparty/unicode/ucd-17.0.0/`, 13 files from
`https://www.unicode.org/Public/17.0.0/`, each in `SHA256SUMS`; `PINNED.txt`; Unicode License v3 in `../license.txt`) plus the
`unicode-data` package's copyright file as `debian-copyright` - read by the Unicode tests and `unicode-gen` in place of
`/usr/share/unicode`; the eleven generator sources are byte-identical to those that built the checked-in tables.  Nothing of it
ships.  Downloaded 28 Nov 2026 with the owner's word ("pin the Unicode 17 test files in the repository (with source and checksums)").

Expected later, to be checked when first used: Python if embedded (PSF-2.0).
The owner noted (23 Nov 2026) that Zetetic also sells commercial SQLCipher editions; the Community Edition's BSD-3-Clause terms
are all tfmd needs. No longer expected:
OpenSSL (TLS is at Caddy, which tfmd does not link).

## Diagram trial, 2 Dec 2026 - TRIAL, not adopted

Owner, 2 Dec 2026: *"Yes, all three"* (a trial of maxGraph, and of d3-zoom with dagre as the fall-back, for the catalog designer).  Resolved by
`thirdparty/resolve.py` (no package refused), pinned in `thirdparty/packages-maxgraph.txt` and `thirdparty/packages-d3dagre.txt`, fetched by `fetch.sh` (12 of 12
sha512 OK), built by `thirdparty/vendor-diagram.sh` into `dist-maxgraph/` and `dist-d3dagre/` (separate from the shipped `dist/`); results in `thirdparty/spike/RESULTS.md`.
Nothing here ships until the owner adopts one.

| Component | Used by | Licence | Compatible | Checked |
|---|---|---|---|---|
| `@maxgraph/core` 0.25.1 (no dependencies) | TRIAL - not adopted: the catalog designer's diagram (cards, row ports, layout, SVG export) | Apache-2.0 (`LICENSE` is the Apache text) | yes | 2 Dec 2026 |
| `@dagrejs/dagre` 3.1.3, `@dagrejs/graphlib` 4.0.6 (inlined in dagre's prebuilt module) | ADOPTED 2 Dec 2026 (owner: "Yes, adopt them"), vendored in W6's round: the card layout (fall-back option) | MIT (Chris Pettitt; each `LICENSE`) | yes | 2 Dec 2026 |
| `d3-zoom` 3.0.1, `d3-selection` 3.0.1, `d3-drag` 3.0.1, `d3-dispatch` 3.0.2, `d3-interpolate` 3.0.2, `d3-transition` 3.0.2, `d3-timer` 3.0.2, `d3-color` 3.1.1 | ADOPTED 2 Dec 2026 (owner: "Yes, adopt them"), vendored in W6's round: zoom, pan and card drag of the fall-back option | ISC (Mike Bostock; each `LICENSE`) | yes | 2 Dec 2026 |
| `d3-ease` 3.0.2 | ADOPTED 2 Dec 2026 (owner: "Yes, adopt them"), vendored in W6's round: d3-transition's easing, bundled with d3-zoom | BSD-3-Clause (its `LICENSE`: Mike Bostock, and Robert Penner's easing functions, BSD-3-Clause) | yes | 2 Dec 2026 |
