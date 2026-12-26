# Third-party notices

What this repository ships or uses that sudo.date didn't write, where it came from and under what terms. "Unknown"
means we couldn't establish it; nothing here is a guess.

## Art and model outputs

| Files | Source | Terms |
|---|---|---|
| `crates/dma-site/assets/mark.svg`, `favicon.svg`, `mark-{32,180,512}.png`, `crates/dma-site/src-tauri/icons/icon.png` | Made for sudo.date as an SVG; the PNGs are rendered from it with `rsvg-convert`. | Ours, CC BY 4.0 (LICENSE). |
| `crates/dma-server/house/designs/*.jpg` (10 house-agent characters) | Generated with Google's Nano Banana Pro image model through fal.ai (`fal-ai/nano-banana-pro/edit`), each from a written character description, with an earlier sudo.date style sheet (Ideogram v3 output) as the style reference. | The model providers' terms: Google's Gemini API terms say Google won't claim ownership of generated content; fal.ai's terms say fal takes no IP rights in output, but don't expressly assign them to the customer; Ideogram's terms say Ideogram claims no ownership of outputs. Whether copyright subsists in these images at all is unknown. We license whatever rights we hold under CC BY 4.0. Google's images may carry an invisible SynthID watermark. |
| `crates/dma-site/assets/scenes/*.webp` (13 date locations and 2 confessional sets, two sizes each) | Location plates generated with Nano Banana Pro through fal.ai, each an edit of sudo.date's café plate (also a Nano Banana Pro edit); the café plate's first source image isn't recorded in this repository. | As for the house designs; the café plate's original source is **unknown**. |
| `.github/screenshot.jpg` | A screenshot of the sudo.date landing page, showing the hero still below. | Ours, CC BY 4.0, with the same caveats as the stills. |
| `crates/dma-site/assets/stills/*` (hero, featured, Vibe Check example) | Frames drawn by sudo.date's own 2D date renderer from two default-cast characters (Ideogram v3 designs, rigged with Nano Banana Pro edits) in the scenes above. The Vibe Check card's layout and text are ours. | As for the scenes. |
| `crates/dma-server/house/personas.json`, `crates/dma-server/src/sample_dates.json`, `studio/dates/personas/*.toml` | Written for sudo.date, partly with Claude (Anthropic). | Ours (Anthropic's commercial terms assign outputs to the customer), MIT with the code. |
| ElevenLabs voice ids in `crates/dma-server/src/site.rs`, `house/personas.json` and the studio personas | Identifiers of ElevenLabs voices; no audio ships. | Using a voice requires your own ElevenLabs account and is subject to ElevenLabs' terms. |

## Fonts

None ship. The site loads Fredoka, Nunito and JetBrains Mono (the operator site also loads Cormorant Garamond and
Inter) from Google Fonts at run time. Fredoka, Nunito and JetBrains Mono are under the SIL Open Font License 1.1
(their `OFL.txt` in github.com/google/fonts); the other two weren't checked because nothing of them ships.

## Data

| File | Source | Terms |
|---|---|---|
| `crates/dma-server/src/disposable_domains.txt` | `disposable_email_blocklist.conf` from github.com/disposable-email-domains/disposable-email-domains at commit b1f44bca6fa9770956651a68d6f55b8f05d1c45a, plus a few domains of our own. | CC0 1.0 (that repository's `LICENSE.txt` at the pinned commit). |
| `crates/dma-film/tests/fixtures/line.wav`, `life.json`, `lipsync.json` | Synthesised by `studio/src/dma_studio/film/fixtures.py` (a seeded voice-like buzz, no recording). | Ours, MIT. |
| `crates/dma-server/tests/fixtures/rotated-grid.heic` | A 1200 by 800 test grid made for the HEIC tests; no camera metadata. | Ours, MIT. |

## Code ported from other projects

| Files | Source | Terms |
|---|---|---|
| `crates/dma-film/src/kit/contour.rs`, parts of `crates/dma-film/src/cv.rs` | Ported from OpenCV 5 (`findContours`, `contourArea`, `approxPolyDP`, `convexHull`, `fillConvexPoly`, `clipLine`, `invertAffineTransform`, `getRotationMatrix2D`). | Apache License 2.0, `LICENSES/Apache-2.0.txt`; copyright holders in `LICENSES/OpenCV-COPYRIGHT.txt`. Changed from the original: rewritten in Rust. |
| `crates/dma-film/src/kit/pil.rs`, parts of `crates/dma-film/src/kit/phase.rs` and `cv.rs` | Ported from Pillow 11 (`Draw.c`, `ImageDraw.py`, `resize` with LANCZOS, `alpha_composite`, `convert`). | MIT-CMU License, `LICENSES/Pillow-MIT-CMU.txt`: Copyright © 1997-2011 by Secret Labs AB, © 1995-2011 by Fredrik Lundh and contributors, © 2010 by Jeffrey A. Clark and contributors. |

Other functions document the NumPy or SciPy behaviour they match (`polyfit`, `linspace`, `gaussian_filter1d`); they
are reimplemented from the documented behaviour, not ported.

## Rust crates

Downloaded by Cargo at build time, not vendored. Listed by `python3 deploy/public_export/licenses.py --markdown`
from `cargo metadata` for the workspace and `crates/dma-site/src-tauri`; every crate's declared license is one of
MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, MPL-2.0, BSL-1.0, CC0, CDLA-Permissive-2.0 or Unlicense, or offers one.
MPL-2.0 crates are used unmodified.

847 crates from crates.io and git, by license expression as each crate declares it:

| License | Crates |
|---|---|
| `MIT OR Apache-2.0` | 363: aead 0.5.2, aes 0.8.4, ahash 0.8.15, allocator-api2 0.2.22, android-activity 0.6.1, android_system_properties 0.1.6, android_system_properties 0.1.7, anyhow 1.0.105, arrayvec 0.7.9, as-raw-xcb-connection 1.0.1, ash 0.38.0+1.3.281, async-compression 0.4.54, async-trait 0.1.92, atomic-polyfill 1.0.3, attribute-derive 0.10.5, base64 0.21.7, base64 0.22.1, base64 0.23.1, bitflags 2.13.2, block-buffer 0.10.4, block-buffer 0.12.2, bumpalo 3.20.4, camino 1.2.6, cargo-platform 0.3.3, cc 1.12.0, cc 1.13.0, cfg-expr 0.20.11, cfg-if 1.0.5, chacha20 0.10.2, chrono 0.4.45, cipher 0.4.4, cmake 0.1.58, cobs 0.3.0, codee 0.3.5, compression-codecs 0.4.49, compression-core 0.4.34, config 0.15.27, cookie 0.18.3, core-foundation 0.10.1, core-foundation 0.9.4, core-foundation-sys 0.8.7, core-graphics 0.23.2, core-graphics 0.25.0, core-graphics-types 0.1.3, core-graphics-types 0.2.0, cpufeatures 0.2.17, cpufeatures 0.3.1, crc32fast 1.5.6, critical-section 1.2.0, crossbeam-channel 0.5.17, crossbeam-deque 0.8.8, crossbeam-epoch 0.9.21, crossbeam-utils 0.8.23, crypto-common 0.1.7, crypto-common 0.2.2, ctr 0.9.2, deranged 0.5.9, derive-where 1.7.0, digest 0.10.7, digest 0.11.3, dirs 7.0.0, dirs-sys 0.5.0, displaydoc 0.2.7, document-features 0.2.12, drain_filter_polyfill 0.1.3, dtoa 1.0.11, dyn-clone 1.0.20, either 1.19.0, embed_plist 1.2.2, embedded-io 0.4.0, embedded-io 0.6.1, ena 0.14.4, erased-serde 0.4.11, errno 0.3.15, fdeflate 0.3.7, field-offset 0.3.6, find-msvc-tools 0.1.16, find-msvc-tools 0.1.17, flate2 1.1.11, form_urlencoded 1.2.3, futures 0.3.34, futures-channel 0.3.34, futures-core 0.3.34, futures-executor 0.3.34, futures-io 0.3.34, futures-macro 0.3.34, futures-sink 0.3.34, futures-task 0.3.34, futures-util 0.3.34, gcloud-sdk 0.34.2, getrandom 0.2.17, getrandom 0.3.4, getrandom 0.4.3, getrandom 0.4.4, glam 0.29.3, glob 0.3.4, gloo-net 0.6.0, gloo-timers 0.3.0, gloo-utils 0.2.0, gltf 1.4.1, gltf-derive 1.4.1, gltf-json 1.4.1, gpu-alloc 0.6.2, gpu-alloc-types 0.3.1, gpu-allocator 0.27.0, gpu-descriptor 0.3.2, gpu-descriptor-types 0.2.0, guardian 1.3.0, hash32 0.2.1, hash32 0.3.1, hashbrown 0.12.3, hashbrown 0.14.5, hashbrown 0.15.5, hashbrown 0.16.1, hashbrown 0.17.2, heapless 0.7.17, heapless 0.8.0, heck 0.5.0, heic-rs 0.1.5, hermit-abi 0.5.3, hex 0.4.3, hmac 0.12.1, hmac 0.13.0, html5ever 0.40.1, http 1.5.0, http 1.6.0, httparse 1.10.1, httpdate 1.0.3, hybrid-array 0.4.15, hyper-timeout 0.5.2, iana-time-zone 0.1.65, iana-time-zone-haiku 0.1.2, idna 1.1.0, image 0.25.10, image-webp 0.2.4, inout 0.1.4, interpolator 0.5.0, ipnet 2.12.3, itertools 0.14.0, itoa 1.0.19, jni 0.22.4, jni-macros 0.22.4, jni-sys 0.3.1, jni-sys 0.4.1, jni-sys-macros 0.4.1, jobserver 0.1.35, js-sys 0.3.107, jsonptr 0.8.2, keyboard-types 0.8.3, lazy_static 1.5.1, libc 0.2.191, libz-sys 1.1.33, litrs 1.1.0, lock_api 0.4.14, log 0.4.35, manyhow 0.11.4, manyhow-macros 0.11.4, markup5ever 0.40.0, memmap2 0.9.12, metal 0.31.0, mime 0.3.18, naga 24.0.0, native-tls 0.2.18, ndk 0.9.0, ndk-context 0.1.1, ndk-sys 0.5.0+25.2.9519653, ndk-sys 0.6.0+11769913, num-bigint 0.4.8, num-complex 0.4.6, num-conv 0.2.2, num-derive 0.4.2, num-integer 0.1.47, num-rational 0.4.2, num-traits 0.2.19, once_cell 1.21.4, opaque-debug 0.3.1, openssl-probe 0.2.2, parking_lot 0.12.5, parking_lot_core 0.9.12, paste 1.0.15, percent-encoding 2.3.2, pkg-config 0.3.34, png 0.18.1, postcard 1.2.0, powerfmt 0.2.1, ppv-lite86 0.2.21, presser 0.3.1, prettyplease 0.2.37, primal-check 0.3.4, proc-macro-crate 3.5.0, proc-macro-error-attr2 2.0.0, proc-macro-error2 2.0.1, proc-macro-utils 0.10.0, proc-macro2 1.0.107, profiling 1.0.18, quinn 0.11.12, quinn-proto 0.11.19, quinn-udp 0.5.16, quote 1.0.47, rand 0.10.4, rand 0.8.8, rand 0.9.5, rand_chacha 0.3.1, rand_chacha 0.9.0, rand_core 0.10.1, rand_core 0.6.4, rand_core 0.9.5, rand_pcg 0.10.3, range-alloc 0.1.5, rayon 1.12.0, rayon-core 1.13.0, ref-cast 1.0.27, ref-cast-impl 1.0.27, regex 1.13.2, regex-automata 0.4.19, regex-syntax 0.8.12, renderdoc-sys 1.1.0, reqwest 0.12.28, reqwest 0.13.5, robust 1.2.0, rstar 0.12.2, rustc_version 0.4.1, rustfft 6.4.1, rustls-pki-types 1.16.0, rustls-platform-verifier 0.7.1, rustls-platform-verifier-android 0.2.0, rustversion 1.0.23, scopeguard 1.2.0, security-framework 3.7.0, security-framework-sys 2.17.0, semver 1.0.28, serde 1.0.229, serde-untagged 0.1.9, serde_core 1.0.229, serde_derive 1.0.229, serde_derive_internals 0.29.1, serde_json 1.0.154, serde_json 1.0.157, serde_path_to_error 0.1.20, serde_repr 0.1.21, serde_spanned 1.1.3, serde_with 3.25.0, serde_with_macros 3.25.0, serialize-to-javascript 0.1.2, serialize-to-javascript-impl 0.1.2, servo_arc 0.5.0, sha1 0.10.7, sha2 0.10.9, sha2 0.11.3, shlex 2.0.1, signal-hook-registry 1.4.8, simdutf8 0.1.5, siphasher 1.0.4, smallvec 1.16.6, smol_str 0.2.2, socket2 0.6.5, softbuffer 0.4.8, spade 2.15.1, stable_deref_trait 1.2.1, static_assertions 1.1.0, strength_reduce 0.2.4, string_cache 0.11.0, string_cache_codegen 0.11.2, swift-rs 1.0.9, syn 2.0.119, syn 3.0.10, syn_derive 0.2.0, system-deps 7.0.8, system-deps 9.0.1, tao-macros 0.1.4, tar 0.4.46, tempfile 3.27.0, tendril 0.5.1, thiserror 1.0.69, thiserror 2.0.21, thiserror-impl 1.0.69, thiserror-impl 2.0.21, thread_local 1.1.10, time 0.3.55, time-core 0.1.9, time-macros 0.2.32, tokio-rustls 0.26.6, toml 1.2.3+spec-1.1.0, toml_datetime 1.1.3+spec-1.1.0, toml_edit 0.25.21+spec-1.1.0, toml_parser 1.1.7+spec-1.1.0, toml_writer 1.2.0+spec-1.1.0, transpose 0.2.3, tray-icon 0.27.0, ttf-parser 0.25.1, tungstenite 0.29.0, typed-builder 0.20.1, typed-builder-macro 0.20.1, typeid 1.0.3, typenum 1.20.1, unicase 2.10.0, unicode-segmentation 1.13.3, unicode-width 0.1.14, unicode-xid 0.2.6, universal-hash 0.5.1, ureq 3.4.2, ureq-proto 0.6.5, url 2.5.9, utf8-zero 0.8.1, wasm-bindgen 0.2.130, wasm-bindgen-futures 0.4.80, wasm-bindgen-macro 0.2.130, wasm-bindgen-macro-support 0.2.130, wasm-bindgen-shared 0.2.130, wasm-streams 0.4.2, wasm-streams 0.5.0, web-sys 0.3.107, web-time 1.1.0, web_atoms 0.3.0, wgpu 24.0.5, wgpu-core 24.0.5, wgpu-hal 24.0.4, wgpu-types 24.0.0, windows 0.58.0, windows 0.62.2, windows-collections 0.3.2, windows-core 0.58.0, windows-core 0.62.2, windows-future 0.3.2, windows-implement 0.58.0, windows-implement 0.60.2, windows-interface 0.58.0, windows-interface 0.59.3, windows-link 0.101.0, windows-link 0.2.1, windows-numerics 0.3.1, windows-result 0.2.0, windows-result 0.4.1, windows-strings 0.1.0, windows-strings 0.5.1, windows-sys 0.101.0, windows-sys 0.45.0, windows-sys 0.52.0, windows-sys 0.59.0, windows-sys 0.61.2, windows-targets 0.42.2, windows-targets 0.52.6, windows-threading 0.2.1, windows-version 0.1.7, windows_aarch64_gnullvm 0.42.2, windows_aarch64_gnullvm 0.52.6, windows_aarch64_msvc 0.42.2, windows_aarch64_msvc 0.52.6, windows_i686_gnu 0.42.2, windows_i686_gnu 0.52.6, windows_i686_gnullvm 0.52.6, windows_i686_msvc 0.42.2, windows_i686_msvc 0.52.6, windows_x86_64_gnu 0.42.2, windows_x86_64_gnu 0.52.6, windows_x86_64_gnullvm 0.42.2, windows_x86_64_gnullvm 0.52.6, windows_x86_64_msvc 0.42.2, windows_x86_64_msvc 0.52.6, x11rb 0.13.2, x11rb-protocol 0.13.2, xattr 1.7.0, yansi 1.0.1 |
| `MIT` | 213: android-properties 0.2.2, any_spawner 0.2.0, atk 0.19.0, atk-sys 0.19.0, attribute-derive-macro 0.10.5, axum 0.8.9, axum-core 0.5.6, axum-macros 0.5.1, block 0.1.6, block2 0.5.1, block2 0.6.2, bytes 1.12.2, cairo-rs 0.22.11, cairo-sys-rs 0.22.9, calloop 0.13.0, calloop-wayland-source 0.3.0, cargo_metadata 0.23.1, cfb 0.14.0, cfg_aliases 0.2.2, collection_literals 1.0.3, combine 4.6.10, combine 4.6.9, const_str_slice_concat 0.1.0, convert_case 0.12.0, convert_case 0.6.0, convert_case 0.7.1, darling 0.24.1, darling_core 0.24.1, darling_macro 0.24.1, dashmap 6.2.1, data-encoding 2.11.1, derive_more 2.1.1, derive_more-impl 2.1.1, dispatch 0.2.0, dlib 0.5.3, dlopen2 0.8.2, dlopen2_derive 0.4.3, dom_query 0.30.0, either_of 0.1.9, embed-resource 3.0.12, extended 0.1.0, freetype-rs 0.38.0, freetype-sys 0.23.0, fs_extra 1.3.0, gdk 0.19.0, gdk-pixbuf 0.22.11, gdk-pixbuf-sys 0.22.9, gdk-sys 0.19.0, gdkwayland-sys 0.19.0, gdkx11 0.19.0, gdkx11-sys 0.19.0, generic-array 0.14.7, gio 0.22.11, gio-sys 0.22.11, glib 0.22.11, glib-macros 0.22.11, glib-sys 0.22.11, gobject-sys 0.22.9, gtk 0.19.0, gtk-sys 0.19.0, gtk3-macros 0.19.0, h2 0.4.21, html-escape 0.2.15, http-body 1.1.0, http-body-util 0.1.5, http-range-header 0.4.2, hydration_context 0.2.1, hyper 1.13.0, hyper 1.13.1, hyper-util 0.1.21, ico 0.6.0, infer 0.22.0, inflections 1.1.1, javascriptcore-rs 2.1.0, javascriptcore-rs-sys 2.1.0, jsonwebtoken 11.1.0, leptos 0.7.8, leptos_config 0.7.8, leptos_dom 0.7.8, leptos_hot_reload 0.7.8, leptos_macro 0.7.9, leptos_router 0.7.8, leptos_router_macro 0.7.8, leptos_server 0.7.8, libm 0.2.16, libredox 0.1.25, malloc_buf 0.0.6, matchers 0.2.0, memoffset 0.9.1, mime_guess 2.0.5, mio 1.2.5, multer 3.1.0, new_debug_unreachable 1.0.6, next_tuple 0.1.0, nu-ansi-term 0.50.3, objc 0.2.7, objc-sys 0.3.5, objc2 0.5.3, objc2 0.6.5, objc2-app-kit 0.2.2, objc2-cloud-kit 0.2.2, objc2-contacts 0.2.2, objc2-core-data 0.2.2, objc2-core-image 0.2.2, objc2-core-location 0.2.2, objc2-encode 4.1.0, objc2-foundation 0.2.2, objc2-foundation 0.3.2, objc2-link-presentation 0.2.2, objc2-metal 0.2.2, objc2-quartz-core 0.2.2, objc2-symbols 0.2.2, objc2-ui-kit 0.2.2, objc2-uniform-type-identifiers 0.2.2, objc2-user-notifications 0.2.2, oco_ref 0.2.1, openssl-sys 0.9.118, or_poisoned 0.1.0, orbclient 0.3.55, ordered-float 4.6.0, pango 0.22.9, pango-sys 0.22.11, phf 0.14.0, phf_codegen 0.14.0, phf_generator 0.14.0, phf_macros 0.14.0, phf_shared 0.14.0, plist 1.10.5, precomputed-hash 0.1.1, quick-xml 0.41.0, quick-xml 0.42.0, quote-use 0.8.4, quote-use-macros 0.8.4, reactive_graph 0.1.8, reactive_stores 0.1.8, reactive_stores_macro 0.1.8, redox_syscall 0.4.1, redox_syscall 0.5.18, redox_syscall 0.9.5, redox_users 0.5.3, rstml 0.12.1, schannel 0.1.31, schemars 0.8.22, schemars 0.9.0, schemars 1.2.3, schemars_derive 0.8.22, sctk-adwaita 0.10.1, server_fn 0.7.8, server_fn_macro 0.7.8, server_fn_macro_default 0.7.8, sharded-slab 0.1.7, simd-adler32 0.3.10, slab 0.4.12, smithay-client-toolkit 0.19.2, soup3 0.9.0, soup3-sys 0.9.0, spin 0.9.9, strict-num 0.1.1, strsim 0.11.1, strum 0.26.3, strum_macros 0.26.4, synstructure 0.14.0, tachys 0.1.9, tauri-winres 0.3.7, throw_error 0.2.0, tokio 1.54.1, tokio-macros 2.7.2, tokio-native-tls 0.3.1, tokio-stream 0.1.19, tokio-tungstenite 0.29.0, tokio-util 0.7.20, tonic 0.14.9, tonic-prost 0.14.9, tower 0.5.3, tower-http 0.6.11, tower-layer 0.3.3, tower-service 0.3.3, tracing 0.1.44, tracing-attributes 0.1.31, tracing-core 0.1.36, tracing-log 0.2.0, tracing-serde 0.2.0, tracing-subscriber 0.3.23, try-lock 0.2.5, urlencoding 2.1.3, urlpattern 0.6.0, valuable 0.1.1, version-compare 0.2.1, vswhom 0.1.0, vswhom-sys 0.1.3, want 0.3.2, wayland-backend 0.3.17, wayland-client 0.31.15, wayland-csd-frame 0.3.0, wayland-cursor 0.31.14, wayland-protocols 0.32.13, wayland-protocols-plasma 0.3.12, wayland-protocols-wlr 0.3.12, wayland-scanner 0.31.11, wayland-sys 0.31.11, webkit2gtk 3.1.0, webkit2gtk-sys 3.1.0, webview2-com 0.39.1, webview2-com-macros 0.8.1, webview2-com-sys 0.39.1, winnow 1.0.5, winreg 0.56.0, x11 2.21.0, x11-dl 2.21.0, xcursor 0.3.11, xkbcommon-dl 0.4.2, xml-rs 0.8.29, zmij 1.0.23 |
| `Apache-2.0 OR MIT` | 55: aes-gcm 0.10.3, async-channel 2.5.0, async-lock 3.5.0, atomic-waker 1.1.2, autocfg 1.5.1, bit-set 0.11.1, bit-set 0.8.0, bit-vec 0.10.2, bit-vec 0.8.0, cargo_toml 1.0.1, cmov 0.5.4, concurrent-queue 2.5.0, const-oid 0.10.3, ctor 1.0.14, ctutils 0.4.9, equivalent 1.0.3, event-listener 5.4.2, event-listener-strategy 0.5.4, fastrand 2.5.0, ghash 0.5.1, idna_adapter 1.2.2, indexmap 1.9.3, indexmap 2.14.2, libappindicator 0.10.0, libappindicator-sys 0.10.0, link-section 0.19.4, muda 0.22.2, multiversion_no_op 1.0.0, parking 2.2.1, pin-project 1.2.0, pin-project-internal 1.2.0, pin-project-lite 0.2.18, pin-project-lite 0.2.19, polling 3.11.0, polyval 0.6.2, portable-atomic 1.15.0, portable-atomic-util 0.2.8, rustc-hash 2.1.3, rustc-hash 2.1.4, signature 2.2.0, simd_cesu8 1.2.0, tauri 2.13.0, tauri-build 2.8.0, tauri-codegen 2.8.0, tauri-macros 2.8.0, tauri-runtime 2.13.0, tauri-runtime-wry 2.13.0, tauri-utils 2.11.0, utf8_iter 1.1.0, utf_types 1.0.0, uuid 1.29.3, window-vibrancy 0.8.1, wry 0.58.2, zeroize 1.9.2, zeroize_derive 1.5.0 |
| `Apache-2.0` | 33: ab_glyph 0.2.32, ab_glyph_rasterizer 0.1.10, approx 0.5.1, backon 1.7.0, codespan-reporting 0.11.1, firestore 0.67.0, gethostname 1.1.0, gl_generator 0.14.0, glutin_wgl_sys 0.6.1, google-cloud-auth 1.19.0, google-cloud-gax 1.15.0, google-cloud-rpc 1.6.0, google-cloud-wkt 1.11.0, khronos_api 3.1.0, nalgebra 0.33.3, nalgebra-macros 0.2.2, openssl 0.10.82, owned_ttf_parser 0.25.1, parry3d 0.17.6, prost 0.14.6, prost-derive 0.14.6, prost-types 0.14.6, rsb_derive 0.5.4, rvs_derive 0.3.4, rvstruct 0.3.4, secret-vault-value 1.0.4, simba 0.9.1, spirv 0.3.0+sdk-1.3.268.0, struct-path 0.2.11, sync_wrapper 1.0.2, sync_wrapper 1.0.3, tao 0.38.0, winit 0.30.13 |
| `MIT/Apache-2.0` | 33: base64 0.13.1, bitflags 1.3.2, bs58 0.5.1, core_detect 1.0.0, downcast-rs 1.2.1, filetime 0.2.30, foreign-types 0.3.2, foreign-types 0.5.0, foreign-types-macros 0.2.4, foreign-types-shared 0.1.1, foreign-types-shared 0.3.1, hyper-tls 0.6.0, ident_case 1.0.1, jni 0.21.1, json-patch 5.0.0, khronos-egl 6.0.0, linear-map 1.2.0, matrixmultiply 0.3.11, openssl-macros 0.1.1, pathdiff 0.2.3, plain 0.2.3, proc-macro2-diagnostics 0.10.1, quick-error 2.0.1, rawpointer 0.2.1, scoped-tls 1.0.1, send_wrapper 0.6.0, serde_qs 0.13.0, serde_urlencoded 0.7.1, vcpkg 0.2.15, version_check 0.9.5, winapi 0.3.9, winapi-i686-pc-windows-gnu 0.4.0, winapi-x86_64-pc-windows-gnu 0.4.0 |
| `Zlib OR Apache-2.0 OR MIT` | 20: bytemuck 1.25.2, bytemuck_derive 1.12.1, dispatch2 0.3.1, objc2-app-kit 0.3.2, objc2-cloud-kit 0.3.2, objc2-core-data 0.3.2, objc2-core-foundation 0.3.2, objc2-core-graphics 0.3.2, objc2-core-image 0.3.2, objc2-core-location 0.3.2, objc2-core-text 0.3.2, objc2-exception-helper 0.1.1, objc2-io-surface 0.3.2, objc2-quartz-core 0.3.2, objc2-ui-kit 0.3.2, objc2-user-notifications 0.3.2, objc2-web-kit 0.3.2, safe_arch 0.7.4, tinyvec 1.13.3, wide 0.7.33 |
| `Unicode-3.0` | 18: icu_collections 2.4.0, icu_locale_core 2.4.0, icu_normalizer 2.4.0, icu_normalizer_data 2.4.0, icu_properties 2.4.0, icu_properties_data 2.4.0, icu_provider 2.4.0, litemap 0.8.3, potential_utf 0.1.6, tinystr 0.8.5, writeable 0.6.4, yoke 0.8.4, yoke-derive 0.8.4, zerofrom 0.1.8, zerofrom-derive 0.1.8, zerotrie 0.2.5, zerovec 0.11.9, zerovec-derive 0.11.7 |
| `Unlicense OR MIT` | 18: aho-corasick 1.1.5, byteorder 1.5.0, byteorder 1.5.1, byteorder-lite 0.1.0, jiff 0.2.46, jiff 1.1.0, jiff-core 0.1.8, jiff-core 1.1.0, jiff-static 0.2.46, jiff-static 1.1.0, jiff-tzdb 0.1.10, jiff-tzdb 1.0.0, jiff-tzdb-platform 0.1.3, jiff-tzdb-platform 1.0.0, memchr 2.8.3, memchr 2.8.4, termcolor 1.4.1, winapi-util 0.1.11 |
| `MPL-2.0` | 17: cssparser 0.38.0, cssparser-macros 0.7.1, dtoa-short 0.3.5, option-ext 0.2.0, selectors 0.41.0, symphonia 0.5.5, symphonia-bundle-flac 0.5.5, symphonia-bundle-mp3 0.5.5, symphonia-codec-aac 0.5.5, symphonia-codec-pcm 0.5.5, symphonia-codec-vorbis 0.5.5, symphonia-core 0.5.5, symphonia-format-isomp4 0.5.5, symphonia-format-ogg 0.5.5, symphonia-format-riff 0.5.5, symphonia-metadata 0.5.5, symphonia-utils-xiph 0.5.5 |
| `MIT OR Apache-2.0 OR Zlib` | 8: cursor-icon 1.2.0, glow 0.16.0, lru-slab 0.1.3, raw-window-handle 0.6.2, static_vcruntime 3.0.0, xkeysym 0.2.1, zune-core 0.5.4, zune-jpeg 0.5.15 |
| `Zlib` | 8: const_format 0.2.37, const_format_proc_macros 0.2.37, foldhash 0.1.5, foldhash 0.2.0, konst 0.2.20, konst_macro_rules 0.2.19, slotmap 1.1.1, zlib-rs 0.6.9 |
| `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | 7: linux-raw-sys 0.12.1, linux-raw-sys 0.4.15, rustix 0.38.44, rustix 1.1.6, wasi 0.11.1+wasi-snapshot-preview1, wasip2 1.0.4+wasi-0.2.12, wit-bindgen 0.57.1 |
| `BSD-3-Clause` | 7: alloc-no-stdlib 3.0.0, alloc-stdlib 0.3.0, subtle 2.6.1, tiny-skia 0.11.4, tiny-skia-path 0.11.4, zstd 0.13.6, zstd-safe 7.4.2 |
| `Apache-2.0/MIT` | 6: cesu8 1.1.0, console_error_panic_hook 0.1.7, dbus 0.9.12, libdbus-sys 0.2.7, pollster 0.4.0, rustc-hash 1.1.0 |
| `ISC` | 5: libloading 0.8.9, libloading 0.9.1, rustls-webpki 0.103.17, untrusted 0.7.1, untrusted 0.9.0 |
| `Apache-2.0 OR ISC OR MIT` | 3: hyper-rustls 0.27.10, rustls 0.23.46, rustls-native-certs 0.8.5 |
| `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | 3: r-efi 5.3.0, r-efi 6.0.0, r-efi 7.2.0 |
| `BSD-2-Clause OR Apache-2.0 OR MIT` | 2: zerocopy 0.8.66, zerocopy-derive 0.8.66 |
| `BSD-3-Clause OR Apache-2.0` | 2: moxcms 0.8.1, pxfm 0.1.30 |
| `BSD-3-Clause OR MIT OR Apache-2.0` | 2: num_enum 0.7.6, num_enum_derive 0.7.6 |
| `CDLA-Permissive-2.0` | 2: webpki-root-certs 1.0.12, webpki-roots 1.0.12 |
| `MIT OR Zlib OR Apache-2.0` | 2: miniz_oxide 0.8.9, miniz_oxide 0.9.1 |
| `Unlicense/MIT` | 2: same-file 1.0.6, walkdir 2.5.1 |
| `(Apache-2.0 OR MIT) AND BSD-3-Clause` | 1: encoding_rs 0.8.44 |
| `(MIT OR Apache-2.0) AND Unicode-3.0` | 1: unicode-ident 1.0.27 |
| `0BSD OR MIT OR Apache-2.0` | 1: adler2 2.0.1 |
| `Apache-2.0 / MIT` | 1: fnv 1.0.7 |
| `Apache-2.0 AND ISC` | 1: ring 0.17.14 |
| `Apache-2.0 AND MIT` | 1: dpi 0.1.2 |
| `Apache-2.0 OR BSL-1.0` | 1: ryu 1.0.23 |
| `Apache-2.0 WITH LLVM-exception` | 1: target-lexicon 0.13.5 |
| `BSD-2-Clause` | 1: arrayref 0.3.9 |
| `BSD-3-Clause AND BSD-2-Clause` | 1: zstd-sys 2.2.0+zstd.1.6.0 |
| `BSD-3-Clause AND MIT` | 1: brotli 9.1.5 |
| `BSD-3-Clause/MIT` | 1: brotli-decompressor 6.4.2 |
| `BSL-1.0` | 1: xxhash-rust 0.8.21 |
| `CC0-1.0` | 1: hexf-parse 0.2.1 |
| `CC0-1.0 OR MIT-0 OR Apache-2.0` | 1: dunce 1.0.5 |
| `ISC AND (Apache-2.0 OR ISC)` | 1: aws-lc-rs 1.19.0 |
| `ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)` | 1: aws-lc-sys 0.47.0 |
| `MIT AND BSD-3-Clause` | 1: matchit 0.8.4 |

## Python packages (studio)

Downloaded by uv from `studio/uv.lock`, not vendored. Licenses as each installed package declares them on macOS
arm64; packages the lock file only installs on other platforms weren't checked.

**Note:** `bpy` (Blender as a Python module) is GPL-3.0. The studio's `dma_studio.blender` modules import it. Whether the GPL
reaches those modules or the rest of the studio is **unknown**; we didn't get a legal opinion. The Rust service doesn't use it.

| Package | License |
|---|---|
| absl-py 2.5.1 | Apache-2.0 |
| annotated-doc 0.0.7 | MIT |
| annotated-types 0.8.0 | MIT |
| anyio 4.16.0 | MIT |
| attrs 26.1.0 | MIT |
| audioop-lts 0.2.2 | PSF-2.0 |
| audioread 3.1.0 | MIT |
| bpy 5.3.0 | GPL-3.0 |
| catalogue 2.0.10 | MIT |
| cattrs 26.2.1 | MIT |
| certifi 2026.11.20 | MPL-2.0 |
| cffi 2.1.1 | MIT-0 |
| cfgv 3.5.0 | MIT |
| charset-normalizer 3.5.3 | MIT |
| chatterbox-tts 0.1.7 | MIT License |
| click 8.5.1 | BSD-3-Clause |
| cloudpickle 3.1.3 | BSD-3-Clause |
| conformer 0.3.2 | MIT |
| contourpy 1.4.0 | BSD-3-Clause |
| cycler 0.12.1 | BSD License |
| Cython 3.3.2 | Apache-2.0 |
| decorator 5.3.2 | BSD-2-Clause |
| diffusers 0.29.0 | Apache 2.0 License |
| distlib 0.4.4 | PSF-2.0 |
| einops 0.8.2 | MIT |
| filelock 4.3.3 | MIT |
| flatbuffers 25.12.19 | Apache 2.0 |
| fonttools 4.69.1 | MIT |
| fsspec 2026.9.0 | BSD-3-Clause |
| h11 0.16.0 | MIT |
| hf-xet 1.8.0 | Apache-2.0 |
| httpcore 1.0.9 | BSD-3-Clause |
| httpx 0.29.0 | BSD-3-Clause |
| huggingface_hub 1.33.0 | Apache-2.0 |
| identify 2.6.20 | MIT |
| idna 3.21 | BSD-3-Clause |
| importlib_metadata 10.2.0 | Apache-2.0 |
| iniconfig 2.3.1 | MIT |
| Jinja2 3.1.6 | BSD License |
| joblib 1.6.0 | BSD-3-Clause |
| kiwisolver 1.5.1 | BSD License |
| lazy-importer 0.1.0 | Apache-2.0 |
| lazy-loader 0.6 | BSD-3-Clause |
| librosa 0.11.0 | ISC |
| llvmlite 0.50.0 | BSD-2-Clause AND Apache-2.0 WITH LLVM-exception |
| markdown-it-py 4.3.0 | MIT License |
| MarkupSafe 3.0.4 | BSD-3-Clause |
| matplotlib 3.11.2 | Python Software Foundation License |
| mdurl 0.1.2 | MIT License |
| mediapipe 1.3.0 | Apache 2.0 |
| ml_dtypes 0.7.0 | Apache-2.0 |
| mpmath 1.3.0 | BSD |
| msgpack 1.2.4 | Apache-2.0 |
| narwhals 2.30.0 | MIT |
| networkx 3.7 | BSD-3-Clause |
| nodeenv 1.12.0 | BSD |
| numba 0.68.1 | BSD |
| numpy 2.5.5 | BSD-3-Clause AND 0BSD AND MIT AND Zlib AND CC0-1.0 |
| omegaconf 2.4.0 | BSD License |
| onnx 1.23.2 | Apache-2.0 |
| onnxruntime 1.32.0 | MIT License |
| opencv-contrib-python 5.1.0.95 | Apache 2.0 |
| packaging 26.4 | Apache-2.0 OR BSD-2-Clause |
| pillow 13.0.0 | MIT-CMU |
| platformdirs 4.14.9 | MIT |
| pluggy 1.7.0 | MIT |
| pooch 1.9.0 | BSD-3-Clause |
| pre_commit 4.7.0 | MIT |
| protobuf 7.36.2 | 3-Clause BSD License |
| pycparser 3.12 | BSD-3-Clause |
| pydantic 2.14.4 | MIT |
| pydantic_core 2.50.5 | MIT |
| Pygments 2.21.0 | BSD-2-Clause |
| pyloudnorm 0.2.0 | MIT |
| pyparsing 3.3.3 | MIT |
| pytest 9.2.0 | MIT |
| python-dateutil 4.0.0 | BSD-3-Clause |
| python-discovery 1.9.10 | MIT |
| PyYAML 6.0.4 | MIT |
| regex 2026.12.6 | Apache-2.0 AND CNRI-Python |
| requests 2.34.2 | Apache-2.0 |
| resemble-perth 1.0.1 | MIT License |
| rich 15.0.0 | MIT |
| s3tokenizer 0.3.0 | Apache2.0 |
| safetensors 0.5.3 | Apache Software License |
| scikit-learn 1.9.1 | BSD-3-Clause |
| scipy 1.18.1 | BSD License |
| setuptools 80.10.2 | MIT |
| shellingham 1.5.4 | ISC License |
| sounddevice 0.5.6 | MIT |
| spacy_pkuseg 1.0.2 | MIT |
| srsly 2.5.6 | MIT |
| standard-aifc 3.13.0 | PSF-2.0 |
| standard-chunk 3.13.0 | PSF-2.0 |
| standard-sunau 3.13.0 | PSF-2.0 |
| sympy 1.13.1 | BSD |
| threadpoolctl 3.8.0 | BSD-3-Clause |
| tokenizers 0.22.2 | Apache Software License |
| tomlkit 0.15.3 | MIT |
| torch 2.6.0 | BSD-3-Clause |
| torchaudio 2.6.0 | BSD License |
| tqdm 4.70.1 | MPL-2.0 AND MIT |
| transformers 5.2.0 | Apache 2.0 License |
| typer 0.29.3 | MIT |
| typer-slim 0.24.0 | MIT |
| typing_extensions 4.16.0 | PSF-2.0 |
| typing-inspection 0.4.5 | MIT |
| tzdata 2026.6 | Apache-2.0 |
| urllib3 2.8.0 | MIT |
| virtualenv 21.16.0 | MIT |
| zipp 4.1.2 | MIT |
| zstandard 0.26.0 | BSD-3-Clause |
