# Upstream pin

oxideav-avi 0.0.12 from https://github.com/OxideAV/oxideav-avi at commit `c9de94669c5bde4a56e39655743471198545c171`. MIT; license kept as `LICENSE`.

Vendored as plain source for the RUST-2c AVI demux pilot. Local modifications after vendoring:

- `src/muxer.rs`, `examples/`, `benches/`, `fuzz/` and `tests/` removed; Play has no AVI muxer use.
- `src/lib.rs`: muxer module and registration removed.
- `Cargo.toml`: `oxideav-core` is a path dependency on `../oxideav-core`; dev-dependencies and bench target removed.
- `src/demuxer.rs`: after a seek, each stream's timestamps go on from its first chunk after the landing point. They went on from the one before, so every packet of the other streams was a chunk early.
- `src/demuxer.rs`, `src/keyframe.rs`: a seek in a file without any index builds one from the chunk headers and the start of each video frame, instead of failing.
- `src/demuxer.rs`: after a chunk without a readable header, or one longer than its list, `next_packet` returns an error once and goes on at the next chunk of a stream, at the time the index gives for it. It read on from anywhere, and usually ended.

`git log -- vendor/oxideav-avi` lists every local change.
