//! `compcol` — a collection of pure-Rust, `no_std`, 100% safe compression
//! algorithms behind a uniform streaming trait.
//!
//! Each algorithm sits behind its own Cargo feature so downstream crates
//! only pay for what they use. An optional [`factory`] module provides
//! runtime by-name lookup when the `factory` (and thus `alloc`) feature is
//! enabled.
//!
//! See [`Encoder`], [`Decoder`], and [`Algorithm`] for the contract every
//! algorithm in this crate implements.

#![no_std]
#![forbid(unsafe_code)]
// Enable the nightly `doc_cfg` feature when building the docs.rs doc set
// (docs.rs passes `--cfg docsrs`). Modules across the crate carry
// `#![cfg_attr(docsrs, doc(cfg(feature = "...")))]` to label which feature
// each item needs; those `#[doc(cfg(...))]` attributes are experimental and
// require this crate-level `feature(doc_cfg)`. Without it, the docs.rs build
// (nightly + `--cfg docsrs`) fails with E0658 even though a plain stable
// `cargo doc` — where `docsrs` is unset and the attributes are inert —
// succeeds. Gated on `docsrs` so stable builds never see the nightly feature.
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(all(feature = "deflate", not(feature = "alloc"), not(feature = "embed")))]
compile_error!(
    "compcol: the standard `deflate` / `zlib` / `gzip` codecs need the `alloc` feature \
     (enable `alloc` or `std`); for an allocation-free build enable `embed` instead"
);

mod error;
mod traits;

pub use error::Error;
pub use traits::{Algorithm, ContiguousDecoder, Decoder, Encoder, Flush, Progress, Status};

pub mod limit;

#[cfg(feature = "alloc")]
pub mod vec;

#[cfg(feature = "std")]
pub mod io;


// Shared internals used by the deflate-family codecs. Kept private; the
// surface that downstream crates see is the per-algorithm modules below.
// Gated on the features that consume them so a narrow build (e.g. just
// `lz4`) doesn't pull them in via `cfg(test)`. The `embed` build of the
// deflate family has its own, smaller, under `embed`, so none of this is
// compiled for it.
#[cfg(any(
    all(feature = "deflate", not(feature = "embed")),
    feature = "deflate64"
))]
mod bits;
#[cfg(all(
    not(feature = "checksum"),
    any(
        all(any(feature = "zlib", feature = "gzip"), not(feature = "embed")),
        feature = "rar3"
    )
))]
mod checksum;
#[cfg(any(
    all(feature = "deflate", not(feature = "embed")),
    feature = "deflate64"
))]
mod huffman;

// The embedded-target mode: documentation of what it changes, its sizes,
// and the small codecs the deflate-family modules are built from.

// Adler-32 / CRC-32 running checksums. Compiled privately whenever a codec
// needs them (above); the `checksum` feature is purely about promoting them to
// public API for callers that have to verify a container's checksum fields
// themselves — the codecs here decode data streams, not container framing, so
// those checks land on the caller.
#[cfg(feature = "checksum")]
pub mod checksum;



// The deflate family needs `alloc` in the standard build and nothing in the
// `embed` one; a build with neither gets the `compile_error!` above alone.
#[cfg(all(feature = "deflate", any(feature = "alloc", feature = "embed")))]
pub mod deflate;


#[cfg(all(feature = "zlib", any(feature = "alloc", feature = "embed")))]
pub mod zlib;



// Shared LZMA2 chunk codec (range coder + LZ window + chunk framing helpers).
// Lives in `src/xz/lzma2_decoder.rs` / `src/xz/lzma2_encoder.rs` historically;
// declared here as a crate-internal module so both the `xz` container and the
// raw `lzma2` decoder can reuse it without depending on each other.













// The `amiga_lzx` codec reuses the `tables`/`bitreader`/`huffman` submodules
// of `lzx`, so the lzx module is declared whenever either feature is enabled.
// When `lzx` itself is disabled, only the shared internals are compiled in
// (the public `Lzx`, `Decoder`, `Encoder`, and the verbose decoder/encoder
// state machines remain gated on `feature = "lzx"` inside `lzx/mod.rs`).














// Standard post-decompression filter transforms (x86 E8/E8E9, Delta) shared
// by the rar3 and rar5 decoders — the two container generations declare
// filters differently but run the same byte transforms.





#[cfg(feature = "huffman")]
pub mod huffman_codec;







