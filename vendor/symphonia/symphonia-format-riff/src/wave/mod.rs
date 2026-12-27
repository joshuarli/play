// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use std::io::{Seek, SeekFrom};

use symphonia_core::codecs::CodecParameters;
use symphonia_core::codecs::audio::AudioCodecParameters;
use symphonia_core::errors::{Error, Result, SeekErrorKind};
use symphonia_core::errors::{decode_error, seek_error, unsupported_error};
use symphonia_core::formats::prelude::*;
use symphonia_core::formats::probe::{ProbeFormatData, ProbeableFormat, Score, Scoreable};
use symphonia_core::formats::well_known::FORMAT_ID_WAVE;
use symphonia_core::io::*;
use symphonia_core::meta::well_known::METADATA_ID_WAVE;
use symphonia_core::meta::{Metadata, MetadataInfo, MetadataLog, MetadataRevision, MetadataSideData};
use symphonia_core::support_format;
use symphonia_metadata::embedded::riff;

use log::{debug, error};

use crate::common::{
    ByteOrder, ChunksReader, PacketInfo, append_data_params, append_format_params, next_packet,
};
mod chunks;
use chunks::*;

/// WAVE is actually a RIFF stream, with a "RIFF" ASCII stream marker.
const WAVE_STREAM_MARKER: [u8; 4] = *b"RIFF";
/// The markers of a wave file that can be longer than 4 GB. The second one is the newer name.
const LARGE_WAVE_STREAM_MARKERS: [[u8; 4]; 2] = [*b"RF64", *b"BW64"];
/// A possible RIFF form is "wave".
const WAVE_RIFF_FORM: [u8; 4] = *b"WAVE";

const WAVE_FORMAT_INFO: FormatInfo = FormatInfo {
    format: FORMAT_ID_WAVE,
    short_name: "wave",
    long_name: "Waveform Audio File Format",
};

const WAVE_METADATA_INFO: MetadataInfo = MetadataInfo {
    metadata: METADATA_ID_WAVE,
    short_name: "wave",
    long_name: "Waveform Audio File Format",
};

/// Waveform Audio File Format (WAV) format reader.
///
/// `WavReader` implements a demuxer for the WAVE container format.
pub struct WavReader<'s> {
    reader: MediaSourceStream<'s>,
    media_info: MediaInfo,
    tracks: Vec<Track>,
    chapters: Option<ChapterGroup>,
    metadata: MetadataLog,
    packet_info: PacketInfo,
    data_start_pos: u64,
    data_end_pos: Option<u64>,
}

impl<'s> WavReader<'s> {
    pub fn try_new(mut mss: MediaSourceStream<'s>, opts: FormatOptions) -> Result<Self> {
        // A Wave file is one large RIFF chunk, with the actual meta and audio data contained in
        // nested chunks. Therefore, the file starts with a RIFF chunk header (chunk ID & size).

        // The top-level chunk has the RIFF chunk ID. This is also the file marker.
        let marker = mss.read_quad_bytes()?;

        if marker != WAVE_STREAM_MARKER && !LARGE_WAVE_STREAM_MARKERS.contains(&marker) {
            return unsupported_error("wav: missing wave riff stream marker");
        }

        // The length of the top-level RIFF chunk.
        let _riff_len = mss.read_u32()?;

        // The form type. Only the WAVE form is supported.
        let riff_form = mss.read_quad_bytes()?;

        if riff_form != WAVE_RIFF_FORM {
            error!("riff form is not wave ({})", String::from_utf8_lossy(&riff_form));

            return unsupported_error("wav: riff form is not wave");
        }

        let large_data_len =
            if marker == WAVE_STREAM_MARKER { None } else { read_large_data_len(&mut mss)? };

        // The length of the riff (parent) chunk is not used. It is only right once the writer has
        // finished: a recorder that was cut off leaves 0, and ffmpeg writes (2^32)-1 to stdout.
        let mut riff_chunks = ChunksReader::<RiffWaveChunks>::new(None, ByteOrder::LittleEndian);

        let mut codec_params = AudioCodecParameters::new();
        let mut tags = Tags::default();
        let mut packet_info = None;
        let mut fact = None;
        let mut after_format = None;

        loop {
            // The last chunk should always be a data chunk, if it is not, then the stream is
            // unsupported.
            let chunk = match riff_chunks.next(&mut mss) {
                Ok(Some(chunk)) => chunk,
                result => {
                    // A chunk before the data chunk that states a wrong length hides it.
                    if let Some(pos) = after_format.take().filter(|_| mss.is_seekable()) {
                        mss.seek(SeekFrom::Start(pos))?;

                        if find_data_chunk(&mut mss) {
                            riff_chunks = ChunksReader::new(None, ByteOrder::LittleEndian);
                            continue;
                        }
                    }

                    result?;
                    return unsupported_error("wav: missing data chunk");
                }
            };

            match chunk {
                RiffWaveChunks::Format(fmt) => {
                    let format = fmt.parse(&mut mss)?;

                    // The Format chunk contains the block_align field and possible additional
                    // information to handle packetization and seeking.
                    let info = format.packet_info()?;
                    codec_params
                        .with_max_frames_per_packet(info.max_frames_per_packet.get())
                        .with_frames_per_block(info.frames_per_block.get());

                    // Append Format chunk fields to codec parameters.
                    append_format_params(&mut codec_params, format.format_data, format.sample_rate);

                    packet_info = Some(info);
                    after_format = Some(mss.pos());
                }
                RiffWaveChunks::Fact(fct) => {
                    fact = Some(fct.parse(&mut mss)?);
                }
                RiffWaveChunks::List(lst) => {
                    let Ok(list) = lst.parse(&mut mss)
                    else {
                        continue;
                    };

                    // Riff Lists can have many different forms, but WavReader only supports Info
                    // lists.
                    match &list.form {
                        b"INFO" => {
                            let end = mss.pos() + u64::from(list.len);
                            match read_info_chunk(&mut mss, list.len) {
                                Ok(info) => tags.info = Some(info),
                                // The sound can be played without it.
                                Err(_) => {
                                    let _ = mss.ignore_bytes(end.saturating_sub(mss.pos()));
                                }
                            }
                        }
                        _ => {
                            let _ = list.skip(&mut mss);
                        }
                    }
                }
                RiffWaveChunks::Id3(len) => {
                    let end = mss.pos() + u64::from(len);
                    tags.read_id3_chunk(&mut mss, len);
                    let _ = mss.ignore_bytes(end.saturating_sub(mss.pos()));
                }
                RiffWaveChunks::Data(dat) => {
                    let data = dat.parse(&mut mss)?;

                    // Record the bounds of the data chunk.
                    let data_start_pos = mss.pos();
                    let stated_len = data.len.map(u64::from).or(large_data_len);
                    let data_len = usable_data_len(&mut mss, stated_len)?;
                    let data_end_pos = data_len.map(|len| data_start_pos + len);

                    if let Some(end) = data_end_pos.filter(|_| mss.is_seekable()) {
                        let _ = tags.read_after_data(&mut mss, end);
                        mss.seek(SeekFrom::Start(data_start_pos))?;
                    }

                    // Create the track.
                    let mut track = Track::new(0);

                    track.with_codec_params(CodecParameters::Audio(codec_params));

                    let Some(packet_info) = packet_info
                    else {
                        return decode_error("wav: missing format chunk");
                    };

                    // Append Fact chunk fields to track.
                    if let Some(fact) = &fact {
                        append_fact_params(&mut track, fact);
                    }

                    // Append Data chunk fields to track.
                    if let Some(data_len) = data_len {
                        append_data_params(&mut track, data_len, &packet_info);
                    }

                    // The last tag counts. ID3 has more to say than INFO, like a cover.
                    let mut metadata = opts.external_data.metadata.unwrap_or_default();
                    tags.info.into_iter().chain(tags.id3).for_each(|tag| metadata.push(tag));

                    // Instantiate the reader.
                    return Ok(WavReader {
                        reader: mss,
                        media_info: MediaInfo::from_track(&track),
                        tracks: vec![track],
                        chapters: opts.external_data.chapters.or(tags.chapters),
                        metadata,
                        packet_info,
                        data_start_pos,
                        data_end_pos,
                    });
                }
            }
        }
    }
}

/// What the chunks around the data chunk say about the sound, which can be played without it.
#[derive(Default)]
struct Tags {
    info: Option<MetadataRevision>,
    id3: Option<MetadataRevision>,
    chapters: Option<ChapterGroup>,
}

impl Tags {
    fn read_id3_chunk(&mut self, mss: &mut MediaSourceStream<'_>, len: u32) {
        let mut side_data = Vec::new();
        let mut chunk = ScopedStream::new(mss, u64::from(len));

        if let Ok(tag) = riff::read_riff_id3_chunk(&mut chunk, &mut side_data) {
            self.id3 = Some(tag);
        }

        for data in side_data {
            if let MetadataSideData::Chapters(chapters) = data {
                self.chapters = Some(chapters);
            }
        }
    }

    /// Reads the chunks that follow the data chunk, where most programs put the tags.
    fn read_after_data(&mut self, mss: &mut MediaSourceStream<'_>, data_end: u64) -> Result<()> {
        const MAX_CHUNKS: usize = 64;

        let file_end = mss.byte_len().unwrap_or(0);
        let mut pos = data_end;

        for _ in 0..MAX_CHUNKS {
            // A chunk starts at an even position, but some writers leave the padding out.
            if pos & 1 == 1 && pos < file_end {
                mss.seek(SeekFrom::Start(pos))?;
                if !mss.read_u8()?.is_ascii_alphanumeric() {
                    pos += 1;
                }
            }

            if pos + 8 > file_end {
                break;
            }

            mss.seek(SeekFrom::Start(pos))?;
            let tag = mss.read_quad_bytes()?;
            let len = mss.read_u32()?;

            if !tag.iter().all(|byte| byte.is_ascii_graphic() || *byte == b' ') {
                break;
            }

            match &tag {
                b"LIST" if len >= 4 && mss.read_quad_bytes()? == *b"INFO" => {
                    self.info = read_info_chunk(mss, len - 4).ok().or(self.info.take());
                }
                b"id3 " | b"ID3 " => self.read_id3_chunk(mss, len),
                _ => (),
            }

            pos += 8 + u64::from(len);
        }

        Ok(())
    }
}

/// Moves to the next data chunk's tag, which is searched for in the next 1 MB.
fn find_data_chunk(mss: &mut MediaSourceStream<'_>) -> bool {
    let mut win = [0; 4];

    for _ in 0..1024 * 1024 {
        let Ok(byte) = mss.read_byte()
        else {
            return false;
        };

        win = [win[1], win[2], win[3], byte];

        if win == *b"data" {
            mss.seek_buffered_rev(4);
            return true;
        }
    }

    false
}

/// Reads the chunk that has the lengths of a file longer than 4 GB, and returns that of the data chunk. It is the first
/// chunk, and the data chunk then says that its length is unknown. If it is missing, the sound goes on to the end.
fn read_large_data_len(mss: &mut MediaSourceStream<'_>) -> Result<Option<u64>> {
    let tag = mss.read_quad_bytes()?;
    let len = u64::from(mss.read_u32()?);

    if tag != *b"ds64" || len < 16 {
        mss.seek_buffered_rev(8);
        return Ok(None);
    }

    let _riff_len = mss.read_u64()?;
    let data_len = mss.read_u64()?;
    mss.ignore_bytes(len - 16)?;

    Ok(Some(data_len))
}

/// The length of the data chunk's body, which starts at the current position. The stated length is
/// wrong if the writer was cut off: 0, more than there is, or unknown.
fn usable_data_len(mss: &mut MediaSourceStream<'_>, stated: Option<u64>) -> Result<Option<u64>> {
    let Some(rest) = mss.byte_len().map(|len| len.saturating_sub(mss.pos()))
    else {
        return Ok(stated);
    };

    let is_unknown = match stated {
        Some(0) if rest >= 8 => {
            // Another chunk can follow one that is empty.
            let next = mss.read_quad_bytes()?;
            mss.seek_buffered_rev(4);
            !next.iter().all(|byte| byte.is_ascii_graphic() || *byte == b' ')
        }
        _ => false,
    };

    Ok(Some(if is_unknown { rest } else { stated.map_or(rest, |stated| stated.min(rest)) }))
}

impl Scoreable for WavReader<'_> {
    fn score(mut src: ScopedStream<&mut MediaSourceStream<'_>>) -> Result<Score> {
        // Perform simple scoring by testing that the RIFF stream marker and RIFF form are both
        // valid for WAVE.
        let riff_marker = src.read_quad_bytes()?;
        src.ignore_bytes(4)?;
        let riff_form = src.read_quad_bytes()?;

        let is_wave =
            riff_marker == WAVE_STREAM_MARKER || LARGE_WAVE_STREAM_MARKERS.contains(&riff_marker);

        if !is_wave || riff_form != WAVE_RIFF_FORM {
            return Ok(Score::Unsupported);
        }

        Ok(Score::Supported(255))
    }
}

impl ProbeableFormat<'_> for WavReader<'_> {
    fn try_probe_new(
        mss: MediaSourceStream<'_>,
        opts: FormatOptions,
    ) -> Result<Box<dyn FormatReader + '_>> {
        Ok(Box::new(WavReader::try_new(mss, opts)?))
    }

    fn probe_data() -> &'static [ProbeFormatData] {
        &[
            // WAVE RIFF form
            support_format!(
                WAVE_FORMAT_INFO,
                &["wav", "wave"],
                &["audio/vnd.wave", "audio/x-wav", "audio/wav", "audio/wave"],
                &[b"RIFF", b"RF64", b"BW64"]
            ),
        ]
    }
}

impl FormatReader for WavReader<'_> {
    fn format_info(&self) -> &FormatInfo {
        &WAVE_FORMAT_INFO
    }

    fn media_info(&self) -> &MediaInfo {
        &self.media_info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        next_packet(
            &mut self.reader,
            &self.packet_info,
            &self.tracks,
            self.data_start_pos,
            self.data_end_pos.unwrap_or(u64::MAX),
        )
    }

    fn metadata(&mut self) -> Metadata<'_> {
        self.metadata.metadata()
    }

    fn chapters(&self) -> Option<&ChapterGroup> {
        self.chapters.as_ref()
    }

    fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    fn seek(&mut self, _mode: SeekMode, to: SeekTo) -> Result<SeekedTo> {
        if self.tracks.is_empty() {
            return seek_error(SeekErrorKind::Unseekable);
        }

        let track = &self.tracks[0];

        let required_ts = match to {
            // Frame timestamp given.
            SeekTo::Timestamp { ts, .. } => ts,
            // Time value given, calculate frame timestamp using the time base.
            SeekTo::Time { time, .. } => {
                // The timebase is required to calculate the timestamp.
                let tb = track.time_base.ok_or(Error::SeekError(SeekErrorKind::Unseekable))?;

                // If the timestamp overflows, the seek if out-of-range.
                tb.calc_timestamp(time).ok_or(Error::SeekError(SeekErrorKind::OutOfRange))?
            }
        };

        // Negative timestamps are not allowed.
        if required_ts.is_negative() {
            return seek_error(SeekErrorKind::OutOfRange);
        }

        // If the total number of frames in the track is known, verify the desired frame timestamp
        // does not exceed it.
        if let Some(num_frames) = track.num_frames {
            if required_ts.get() as u64 > num_frames {
                return seek_error(SeekErrorKind::OutOfRange);
            }
        }

        debug!("seeking to frame_ts={required_ts}");

        // WAVE is not internally packetized for PCM codecs. Packetization is simulated by trying to
        // read a constant number of samples or blocks every call to next_packet. Therefore, a
        // packet begins wherever the data stream is currently positioned. Since timestamps on
        // packets should be determinstic, instead of seeking to the exact timestamp requested and
        // starting the next packet there, seek to a packet boundary. In this way, packets will have
        // the same timestamps regardless if the stream was seeked or not.
        let actual_ts = self.packet_info.get_actual_ts(required_ts);

        // Calculate the absolute byte offset of the desired audio frame.
        let seek_pos =
            self.data_start_pos + (actual_ts.get() as u64 * self.packet_info.block_size.get());

        // If the reader supports seeking we can seek directly to the frame's offset wherever it may
        // be.
        if self.reader.is_seekable() {
            self.reader.seek(SeekFrom::Start(seek_pos))?;
        }
        // If the reader does not support seeking, we can only emulate forward seeks by consuming
        // bytes. If the reader has to seek backwards, return an error.
        else {
            let current_pos = self.reader.pos();
            if seek_pos >= current_pos {
                self.reader.ignore_bytes(seek_pos - current_pos)?;
            }
            else {
                return seek_error(SeekErrorKind::ForwardOnly);
            }
        }

        debug!(
            "seeked to packet_ts={} (delta={})",
            actual_ts,
            actual_ts.saturating_delta(required_ts)
        );

        Ok(SeekedTo { track_id: 0, actual_ts, required_ts })
    }

    fn into_inner<'s>(self: Box<Self>) -> MediaSourceStream<'s>
    where
        Self: 's,
    {
        self.reader
    }
}
