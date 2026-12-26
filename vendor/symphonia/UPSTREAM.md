# Upstream pin

This directory is the owner's Symphonia fork, https://github.com/joshuarli/symphonia, at commit `b6336209bb40d57e4ed71079cf7f7fc6c4626aae` (decision D15, vendored in `e07d8f55`, 2026-10-31; the fork's history was not kept). The workspace version is 0.6.1 and the fork derives from https://github.com/pdeljanov/Symphonia (crates.io `symphonia` 0.6.1 was published from `ee35874b571a35a9a6e15d3bc9a3aaf8f11fbeee`). MPL-2.0; the license files are kept in each crate.

The revision is confirmed against the GitHub API (`repos/joshuarli/symphonia/commits/b6336209...`). The fork's differences from pdeljanov/Symphonia were not diffed here.

Modified in this repository after vendoring, so not pristine:

- `symphonia-codec-aac`: multichannel AAC-LC in speaker order (`db7d1688`), configuration 12 and program channel layouts (`2f559d21`), a test (`5cefe2df`).
- `symphonia-codec-opus`, `symphonia-common/src/xiph/audio/opus`: surround Opus through ruopus's multistream decoder (`05192ccb`).
- `symphonia-common/src/mpeg/audio`, `symphonia-bundle-mp3`: MPEG layout handling and a clippy fix (`2f559d21`, `0a7cf7a6`).
- `symphonia-format-mkv`: map the `D_WEBVTT` and `D_WEBVTT/SUBTITLES` Matroska codec ids to `CODEC_ID_WEBVTT` (pilot-or-error audit, 2026-12-15).
- `symphonia-format-mkv`: a seek to a time before the first cue point starts at that point instead of failing, a seek drops the frames left over from a block with several frames, and a seek to a block inside a cluster takes the cluster's timestamp from the cluster instead of the cue point, which shifted every packet up to the next cluster (2026-12-26). Without cues, a seek walks the cluster headers and starts at the last keyframe of the track at or before the target, instead of staying where it is, and a source that can't seek refuses every seek (2026-12-26).
- `symphonia-format-isomp4`: composition offsets and edit-list shift applied. `CttsAtom` is implemented (was a `todo!()` stub ignored by the sample table); `MoovSegment::sample_timing` returns presentation time (stts + ctts − first edit entry's media_time for a single-entry rate-1 edit) alongside the decode timestamp, and the demuxer stamps `Packet.dts` separately instead of copying pts. Previously packets carried decode timestamps as pts, scrambling B-frame presentation times for every consumer. Fragmented (trun) composition offsets remain ignored; multi-entry edit lists are not shifted. Found via the H.264 B-pyramid conformance sweep (2026-12-15).
- `symphonia-format-isomp4`: seeks start where decoding can start. `StssAtom` is implemented (was a `todo!()` stub ignored by the sample table), and a seek goes back to the last sync sample presented at or before the target, using the sample flags in fragmented files. Previously a seek landed on the sample at the target, so a video decoder showed nothing until the next keyframe. A track that ends before the target is left at its last sample; previously the whole seek failed. Samples can be read again after a seek that searched the file to its end (2026-12-26).
- `symphonia-format-isomp4`: numbers in a damaged file give an error instead of ending the program. Sums and differences of sample numbers, timestamps and file positions are checked. A fragment's `first_sample_flags` were read as a sign that the first sample has its own duration or size, which indexed an empty table; they say nothing of the kind, so that is gone. An `lpcm` sample entry of version 0 or 1 is unsupported instead of unreachable. A run without a field for each sample is no longer counted through sample by sample (2026-12-26).
- `Cargo.toml`: smallvec 1.16.5 (`6552f015`).

`git log -- vendor/symphonia` lists every local change. Keep local changes in those commits so a refresh can reapply them.
