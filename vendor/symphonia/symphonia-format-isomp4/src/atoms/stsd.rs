// Symphonia
// Copyright (c) 2019-2026 The Project Symphonia Developers.
//
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use core::str;

use log::debug;
use symphonia_core::audio::{ChannelLabel, Channels, Position};
use symphonia_core::codecs::audio::well_known::CODEC_ID_MP3;
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_ALAW, CODEC_ID_PCM_MULAW};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_F32BE, CODEC_ID_PCM_F32LE};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_F64BE, CODEC_ID_PCM_F64LE};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_S8, CODEC_ID_PCM_U8};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_S16BE, CODEC_ID_PCM_S16LE};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_S24BE, CODEC_ID_PCM_S24LE};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_S32BE, CODEC_ID_PCM_S32LE};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_U16BE, CODEC_ID_PCM_U16LE};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_U24BE, CODEC_ID_PCM_U24LE};
use symphonia_core::codecs::audio::well_known::{CODEC_ID_PCM_U32BE, CODEC_ID_PCM_U32LE};
use symphonia_core::codecs::audio::{
    AudioCodecId, AudioCodecParameters, CODEC_ID_NULL_AUDIO, VerificationCheck,
};
use symphonia_core::codecs::subtitle::SubtitleCodecParameters;
use symphonia_core::codecs::subtitle::well_known::CODEC_ID_MOV_TEXT;
use symphonia_core::codecs::video::well_known::extra_data::{
    VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG,
};
use symphonia_core::codecs::video::well_known::{
    CODEC_ID_AV1, CODEC_ID_H264, CODEC_ID_HEVC, CODEC_ID_MJPEG, CODEC_ID_VP8, CODEC_ID_VP9,
};
use symphonia_core::codecs::video::{
    VideoCodecId, VideoCodecParameters, VideoColor, VideoExtraData, VideoLight,
};
use symphonia_core::codecs::{CodecParameters, CodecProfile};
use symphonia_core::errors::Error;

use crate::atoms::{
    AlacAtom, Atom, AtomError, AtomHeader, AtomIterator, AtomType, Av1CAtom, AvcCAtom, ChanAtom, ChnlAtom,
    ColrAtom, ContentLightAtom, Dac3Atom, Dec3Atom, DoviAtom, EndaAtom, EsdsAtom, FlacAtom, HvcCAtom, OpusAtom,
    MasteringDisplayAtom, PaspAtom, PcmCAtom, ReadAtom, Result, VpcCAtom,
    WaveAtom, decode_error, unsupported_error,
};
use crate::fp::FpU16;

/// Sample description atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct StsdAtom {
    /// The sample entries, and their types as they are in the file. There is at least one.
    entries: Vec<(SampleEntry, [u8; 4])>,
    /// The index of the entry that the track is described by.
    selected: usize,
    /// Whether one decoder is enough for the track.
    is_playable: bool,
    /// What the samples of each entry need, if there are several.
    settings: Vec<Settings>,
}

/// The most sample entries that a track is read with. A film that is joined from clips has one for each.
const MAX_SAMPLE_ENTRIES: usize = 1024;

/// What the samples of one of several sample entries need, given the decoder of another one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settings {
    /// Nothing.
    Same,
    /// These bytes in front of the first one.
    InFront(Box<[u8]>),
    /// Another decoder.
    Other,
}

impl Atom for StsdAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (_, _) = it.read_extended_header()?;

        let num_entries = it.read_u32()?;

        if num_entries == 0 {
            return decode_error("isomp4 (stsd): missing sample entry");
        }

        let mut entries = vec![read_sample_entry(it)?];

        for _ in 1..num_entries {
            // An entry can take 8 bytes in a file, and many times that here.
            if entries.len() == MAX_SAMPLE_ENTRIES {
                entries = vec![(SampleEntry::Other, entries[0].1)];
                break;
            }
            let Ok(entry) = read_sample_entry(it)
            else {
                break;
            };
            entries.push(entry);
        }

        Ok(StsdAtom { entries, selected: 0, is_playable: true, settings: Vec::new() })
    }
}

fn read_sample_entry<R: ReadAtom>(it: &mut AtomIterator<R>) -> Result<(SampleEntry, [u8; 4])> {
    let Some(header) = it.next_header()?
    else {
        return decode_error("isomp4 (stsd): missing expected sample entry");
    };

    let (atom_type, tag) = (header.atom_type(), header.tag());

    let sample_entry = match atom_type {
        AtomType::AudioSampleEntryMp4a
        | AtomType::AudioSampleEntryAlac
        | AtomType::AudioSampleEntryAc3
        | AtomType::AudioSampleEntryEc3
        | AtomType::AudioSampleEntryFlac
        | AtomType::AudioSampleEntryOpus
        | AtomType::AudioSampleEntryMp3
        | AtomType::AudioSampleEntryLpcm
        | AtomType::AudioSampleEntryIsoInt
        | AtomType::AudioSampleEntryIsoFloat
        | AtomType::AudioSampleEntryQtWave
        | AtomType::AudioSampleEntryALaw
        | AtomType::AudioSampleEntryMuLaw
        | AtomType::AudioSampleEntryU8
        | AtomType::AudioSampleEntryS16Le
        | AtomType::AudioSampleEntryS16Be
        | AtomType::AudioSampleEntryS24
        | AtomType::AudioSampleEntryS32
        | AtomType::AudioSampleEntryF32
        | AtomType::AudioSampleEntryF64 => {
            it.read_atom::<AudioSampleEntry>().map(SampleEntry::Audio)
        }
        AtomType::VisualSampleEntryAv1
        | AtomType::VisualSampleEntryAvc1
        | AtomType::VisualSampleEntryDvh1
        | AtomType::VisualSampleEntryDvhe
        | AtomType::VisualSampleEntryHev1
        | AtomType::VisualSampleEntryHvc1
        | AtomType::VisualSampleEntryJpeg
        | AtomType::VisualSampleEntryMp4v
        | AtomType::VisualSampleEntryVp8
        | AtomType::VisualSampleEntryVp9 => {
            it.read_atom::<VisualSampleEntry>().map(SampleEntry::Visual)
        }
        AtomType::SubtitleSampleEntryText
        | AtomType::SubtitleSampleEntryTimedText
        | AtomType::SubtitleSampleEntryXml => {
            it.read_atom::<SubtitleSampleEntry>().map(SampleEntry::Subtitle)
        }
        _ => {
            // Potentially subtitles, metadata, hints, etc.
            Ok(SampleEntry::Other)
        }
    };

    // An entry that can't be used makes this track unplayable, and no other.
    let sample_entry = match sample_entry {
        Err(err @ AtomError::Other(Error::IoError(_))) => return Err(err),
        other => other.unwrap_or(SampleEntry::Other),
    };

    Ok((sample_entry, tag))
}

impl StsdAtom {
    /// The type of the sample entry.
    pub fn codec_tag(&self) -> String {
        self.entries[self.selected].1.escape_ascii().to_string()
    }

    /// Of several sample entries, take the one of the first sample, given the numbers of those that the samples belong
    /// to. The first entry has the number 1.
    pub fn select(&mut self, used: &[u32]) {
        let index = |number: u32| (number as usize).saturating_sub(1);
        let Some(&first) = used.first().filter(|&&number| index(number) < self.entries.len())
        else {
            return;
        };

        self.selected = index(first);
        if self.entries.len() > 1 {
            let (entry, _) = &self.entries[self.selected];
            self.settings = self.entries.iter().map(|(other, _)| settings_after(entry, other)).collect();
        }
        self.is_playable = !used.iter().any(|&number| *self.settings(number) == Settings::Other);
    }

    fn sample_entry(&self) -> &SampleEntry {
        if self.is_playable { &self.entries[self.selected].0 } else { &SampleEntry::Other }
    }

    /// What the samples of the entry with that number need.
    pub fn settings(&self, number: u32) -> &Settings {
        self.settings.get((number as usize).saturating_sub(1)).unwrap_or(&Settings::Same)
    }

    /// What says that no picture after it needs one before it, as samples have it.
    pub fn sequence_end(&self) -> Option<Box<[u8]>> {
        let SampleEntry::Visual(entry) = self.sample_entry()
        else {
            return None;
        };
        entry.extra_data.iter().find_map(|extra| {
            // The length, and a NAL unit without content.
            let (len_size, unit) = match extra.id {
                VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG => (avc_parameter_sets(&extra.data)?.0, &[0, 0, 0, 1, 0x0a][..]),
                VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG => (hevc_parameter_sets(&extra.data)?.0, &[0, 0, 0, 2, 0x48, 1][..]),
                _ => return None,
            };
            Some(unit[4 - len_size..].into())
        })
    }

    /// The length in bytes of a frame of PCM sound.
    pub fn audio_frame_len(&self) -> Option<u32> {
        let SampleEntry::Audio(entry) = self.sample_entry()
        else {
            return None;
        };
        let sample_len = match entry.codec_id {
            CODEC_ID_PCM_ALAW | CODEC_ID_PCM_MULAW => 1,
            codec_id => bytes_per_pcm_sample(codec_id).ok()?,
        };

        sample_len.checked_mul(entry.num_channels)
    }

    /// Fill the provided `CodecParameters` using the sample entry.
    pub fn make_codec_params(&self) -> Option<CodecParameters> {
        // Audio sample entry.
        match self.sample_entry() {
            SampleEntry::Audio(entry) => Some(CodecParameters::Audio(entry.make_codec_params())),
            SampleEntry::Visual(entry) => Some(CodecParameters::Video(entry.make_codec_params())),
            SampleEntry::Subtitle(entry) => {
                Some(CodecParameters::Subtitle(entry.make_codec_params()))
            }
            _ => None,
        }
    }
}

/// What samples of `other` need in a track that is described by `entry`.
fn settings_after(entry: &SampleEntry, other: &SampleEntry) -> Settings {
    match (entry, other) {
        (SampleEntry::Audio(a), SampleEntry::Audio(b))
            if (a.codec_id, a.num_channels, a.sample_size, &a.extra_data)
                == (b.codec_id, b.num_channels, b.sample_size, &b.extra_data)
                && a.sample_rate == b.sample_rate =>
        {
            Settings::Same
        }
        (SampleEntry::Visual(a), SampleEntry::Visual(b)) if a.codec_id == b.codec_id => {
            match a.codec_id {
                // Their pictures say it all.
                CODEC_ID_AV1 | CODEC_ID_MJPEG | CODEC_ID_VP8 | CODEC_ID_VP9 => Settings::Same,
                CODEC_ID_H264 | CODEC_ID_HEVC => {
                    let sets = |entry: &VisualSampleEntry| {
                        entry.extra_data.iter().find_map(|extra| match extra.id {
                            VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG => avc_parameter_sets(&extra.data),
                            VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG => hevc_parameter_sets(&extra.data),
                            _ => None,
                        })
                    };
                    match (sets(a), sets(b)) {
                        (Some((a_len, _)), Some((b_len, sets))) if a_len == b_len => {
                            Settings::InFront(sets.into())
                        }
                        _ => Settings::Other,
                    }
                }
                _ => Settings::Other,
            }
        }
        (SampleEntry::Subtitle(a), SampleEntry::Subtitle(b))
            if a.make_codec_params().codec == b.make_codec_params().codec =>
        {
            Settings::Same
        }
        _ => Settings::Other,
    }
}

/// The length of the length of a NAL unit, and the parameter sets, each after its length, as samples have them.
fn avc_parameter_sets(config: &[u8]) -> Option<(usize, Vec<u8>)> {
    let len_size = usize::from(config.get(4)? & 0x3) + 1;
    let mut sets = Vec::new();
    let rest = copy_nal_units(config.get(6..)?, config.get(5)? & 0x1f, len_size, &mut sets)?;
    let (&num_pps, rest) = rest.split_first()?;
    copy_nal_units(rest, num_pps, len_size, &mut sets)?;
    Some((len_size, sets))
}

fn hevc_parameter_sets(config: &[u8]) -> Option<(usize, Vec<u8>)> {
    let len_size = usize::from(config.get(21)? & 0x3) + 1;
    let mut sets = Vec::new();
    let mut rest = config.get(23..)?;
    for _ in 0..*config.get(22)? {
        let count = u16::from_be_bytes(rest.get(1..3)?.try_into().ok()?);
        rest = copy_nal_units(&rest[3..], count, len_size, &mut sets)?;
    }
    Some((len_size, sets))
}

/// Copy the NAL units at the start of `from`, whose lengths have two bytes, and return what follows them.
fn copy_nal_units<'a>(
    mut from: &'a [u8],
    count: impl Into<u16>,
    len_size: usize,
    to: &mut Vec<u8>,
) -> Option<&'a [u8]> {
    for _ in 0..count.into() {
        let len = u16::from_be_bytes(from.get(..2)?.try_into().ok()?);
        let unit = from.get(2..2 + usize::from(len))?;
        to.extend_from_slice(u32::from(len).to_be_bytes().get(4 - len_size..)?);
        to.extend_from_slice(unit);
        from = &from[2 + unit.len()..];
    }
    Some(from)
}

/// Polymorphic sample entry atom.
#[derive(Debug)]
pub enum SampleEntry {
    Audio(AudioSampleEntry),
    Visual(VisualSampleEntry),
    Subtitle(SubtitleSampleEntry),
    // Metadata,
    Other,
}

/// Audio sample entry.
#[derive(Debug, Default)]
pub struct AudioSampleEntry {
    pub num_channels: u32,
    pub sample_size: u16,
    pub sample_rate: f64,
    pub codec_id: AudioCodecId,
    pub profile: Option<CodecProfile>,
    pub bits_per_sample: Option<u32>,
    pub bits_per_coded_sample: Option<u32>,
    pub frames_per_packet: Option<u64>,
    pub channels: Option<Channels>,
    pub verification_check: Option<VerificationCheck>,
    pub extra_data: Option<Box<[u8]>>,
}

impl AudioSampleEntry {
    pub(crate) fn make_codec_params(&self) -> AudioCodecParameters {
        AudioCodecParameters {
            codec: self.codec_id,
            profile: self.profile,
            sample_rate: Some(self.sample_rate as u32),
            bits_per_sample: self.bits_per_sample,
            bits_per_coded_sample: self.bits_per_coded_sample,
            // Codecs without settings of their own, like MP3, only have the number of channels.
            channels: self.channels.clone().or_else(|| {
                Position::usual_for_count(self.num_channels.max(1)).map(Channels::Positioned)
            }),
            max_frames_per_packet: self.frames_per_packet,
            verification_check: self.verification_check,
            extra_data: self.extra_data.clone(),
            ..Default::default()
        }
    }
}

impl Atom for AudioSampleEntry {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, header: &AtomHeader) -> Result<Self> {
        // An audio sample entry atom is derived from a base sample entry atom. The audio sample
        // entry atom contains the fields of the base sample entry first, then the audio sample
        // entry fields next. After those fields, a number of other atoms are nested, including the
        // mandatory codec-specific atom. Though the codec-specific atom is nested within the
        // (audio) sample entry atom, the (audio) sample entry atom uses the atom type of the
        // codec-specific atom. This is odd in-that the final structure will appear to have the
        // codec-specific atom nested within itself, which is not actually the case.

        // SampleEntry portion

        // Reserved. All 0.
        it.ignore_bytes(6)?;

        // Sample entry data reference.
        let _ = it.read_u16()?;

        // AudioSampleEntry(V1) portion

        let mut entry = AudioSampleEntry::default();

        // The version of the audio sample entry.
        let version = it.read_u16()?;

        // Skip revision and vendor.
        it.ignore_bytes(6)?;

        entry.num_channels = u32::from(it.read_u16()?);
        entry.sample_size = it.read_u16()?;

        // Skip compression ID and packet size.
        it.ignore_bytes(4)?;

        entry.sample_rate = f64::from(FpU16::parse_raw(it.read_u32()?));

        let is_pcm_codec = is_pcm_codec(header.atom_type);

        // The size of a PCM sample in versions 0 and 1.
        let mut pcm_sample_bits = u32::from(entry.sample_size);

        match version {
            0 => (),
            1 => {
                // Version 1.

                // The number of frames (ISO/MP4 samples) per packet. For PCM codecs, this is
                // always 1.
                let _frames_per_packet = it.read_u32()?;

                // The number of bytes per PCM audio sample. This value supersedes sample_size. For
                // non-PCM codecs, this value is not useful.
                let bytes_per_audio_sample = it.read_u32()?;

                // The number of bytes per PCM audio frame (ISO/MP4 sample). For non-PCM codecs,
                // this value is not useful.
                let _bytes_per_frame = it.read_u32()?;

                // The next value, as defined, is seemingly non-sensical.
                let _ = it.read_u32()?;

                pcm_sample_bits = bytes_per_audio_sample.saturating_mul(8);
            }
            2 => {
                // Version 2.
                it.ignore_bytes(4)?;

                entry.sample_rate = it.read_f64()?;
                entry.num_channels = it.read_u32()?;

                if it.read_u32()? != 0x7f00_0000 {
                    return decode_error(
                        "isomp4: audio sample entry v2 reserved must be 0x7f00_0000",
                    );
                }

                // The following fields are only useful for PCM codecs.
                let bits_per_sample = it.read_u32()?;
                let lpcm_flags = it.read_u32()?;
                let _bytes_per_packet = it.read_u32()?;
                let lpcm_frames_per_packet = it.read_u32()?;

                // This is only valid if this is a PCM codec.
                entry.codec_id = lpcm_codec_id(bits_per_sample, lpcm_flags);

                if is_pcm_codec && entry.codec_id != CODEC_ID_NULL_AUDIO {
                    // Like version 1, the new fields describe the PCM sample format and supersede
                    // the original version 0 fields.
                    entry.bits_per_sample = Some(bits_per_sample);
                    entry.bits_per_coded_sample = Some(bits_per_sample);
                    entry.frames_per_packet = Some(u64::from(lpcm_frames_per_packet));
                    entry.channels = Some(pcm_channels(entry.num_channels)?);
                }
            }
            _ => {
                return unsupported_error("isomp4: unknown sample entry version");
            }
        };

        // Samples are big-endian unless an atom says otherwise.
        let mut is_little_endian = false;
        // The speakers of PCM channels. Other codecs have an order of their own.
        let mut speakers = None;

        while let Some(entry_header) = it.next_header()? {
            match entry_header.atom_type {
                AtomType::PcmByteOrder => is_little_endian = it.read_atom::<EndaAtom>()?.is_little,
                AtomType::ChannelLayout if is_pcm_codec => {
                    // One that is cut short states nothing.
                    speakers = it.read_atom::<ChanAtom>().ok().and_then(|atom| atom.speakers);
                }
                AtomType::ChannelLayoutIso if is_pcm_codec => {
                    speakers = it.read_atom::<ChnlAtom>().ok().and_then(|atom| atom.speakers);
                }
                AtomType::PcmConfig => {
                    let atom = it.read_atom::<PcmCAtom>()?;
                    is_little_endian = atom.is_little;
                    pcm_sample_bits = u32::from(atom.sample_bits);
                }
                AtomType::Esds => {
                    let atom = it.read_atom::<EsdsAtom>()?;
                    atom.fill_audio_sample_entry(&mut entry)?;
                }
                AtomType::Ac3Config => {
                    let atom = it.read_atom::<Dac3Atom>()?;
                    atom.fill_audio_sample_entry(&mut entry);
                }
                AtomType::AudioSampleEntryAlac => {
                    let atom = it.read_atom::<AlacAtom>()?;
                    atom.fill_audio_sample_entry(&mut entry);
                }
                AtomType::Eac3Config => {
                    let atom = it.read_atom::<Dec3Atom>()?;
                    atom.fill_audio_sample_entry(&mut entry);
                }
                AtomType::FlacDsConfig => {
                    let atom = it.read_atom::<FlacAtom>()?;
                    atom.fill_audio_sample_entry(&mut entry);
                }
                AtomType::OpusDsConfig => {
                    let atom = it.read_atom::<OpusAtom>()?;
                    atom.fill_audio_sample_entry(&mut entry);
                }
                AtomType::AudioSampleEntryQtWave => {
                    // The QuickTime WAVE (aka. siDecompressionParam) atom may contain many
                    // different types of sub-atoms to store decoder parameters.
                    let atom = it.read_atom::<WaveAtom>()?;
                    is_little_endian |= atom.is_little_endian;
                    atom.fill_audio_sample_entry(&mut entry)?;
                }
                _ => {
                    debug!("unknown audio sample entry sub-atom: {:?}.", entry_header.atom_type());
                }
            }
        }

        if is_pcm_codec && version < 2 {
            entry.codec_id = pcm_codec_id(header.atom_type, pcm_sample_bits, is_little_endian);
            let bits_per_sample = 8 * bytes_per_pcm_sample(entry.codec_id)?;
            entry.bits_per_sample = Some(bits_per_sample);
            entry.bits_per_coded_sample = Some(bits_per_sample);
            entry.frames_per_packet = Some(1);
            entry.channels = Some(pcm_channels(entry.num_channels)?);
        }

        // One or two channels are always in their usual order.
        if let Some(speakers) = speakers
            && entry.num_channels > 2
            && speakers.len() == entry.num_channels as usize
            && let Some(channels) = channels_of_speakers(&speakers)
        {
            entry.channels = Some(channels);
        }

        // These sample entries have no codec-specific atom.
        match header.atom_type {
            AtomType::AudioSampleEntryMp3 => entry.codec_id = CODEC_ID_MP3,
            AtomType::AudioSampleEntryALaw => entry.codec_id = CODEC_ID_PCM_ALAW,
            AtomType::AudioSampleEntryMuLaw => entry.codec_id = CODEC_ID_PCM_MULAW,
            _ => (),
        }

        Ok(entry)
    }
}

/// Gets if the sample entry atom is for a PCM codec.
fn is_pcm_codec(atype: AtomType) -> bool {
    // PCM data in version 0 and 1 is signalled by the sample entry atom type. In version 2, the
    // atom type for PCM data is always LPCM.
    matches!(
        atype,
        AtomType::AudioSampleEntryLpcm
            | AtomType::AudioSampleEntryU8
            | AtomType::AudioSampleEntryS16Le
            | AtomType::AudioSampleEntryS16Be
            | AtomType::AudioSampleEntryS24
            | AtomType::AudioSampleEntryS32
            | AtomType::AudioSampleEntryF32
            | AtomType::AudioSampleEntryF64
            | AtomType::AudioSampleEntryIsoInt
            | AtomType::AudioSampleEntryIsoFloat
    )
}

/// Gets the PCM codec from the sample entry atom type for version 0 and 1 sample entries.
fn pcm_codec_id(atype: AtomType, bits: u32, is_little_endian: bool) -> AudioCodecId {
    let signed = |bits, is_little_endian| match bits {
        8 => CODEC_ID_PCM_S8,
        16 if is_little_endian => CODEC_ID_PCM_S16LE,
        24 if is_little_endian => CODEC_ID_PCM_S24LE,
        32 if is_little_endian => CODEC_ID_PCM_S32LE,
        16 => CODEC_ID_PCM_S16BE,
        24 => CODEC_ID_PCM_S24BE,
        32 => CODEC_ID_PCM_S32BE,
        _ => CODEC_ID_NULL_AUDIO,
    };
    let float = |bits| match bits {
        32 if is_little_endian => CODEC_ID_PCM_F32LE,
        64 if is_little_endian => CODEC_ID_PCM_F64LE,
        32 => CODEC_ID_PCM_F32BE,
        64 => CODEC_ID_PCM_F64BE,
        _ => CODEC_ID_NULL_AUDIO,
    };

    match atype {
        AtomType::AudioSampleEntryU8 if bits == 16 => CODEC_ID_PCM_S16BE,
        AtomType::AudioSampleEntryU8 => CODEC_ID_PCM_U8,
        AtomType::AudioSampleEntryS16Le => signed(bits, true),
        AtomType::AudioSampleEntryS16Be => signed(bits, false),
        AtomType::AudioSampleEntryIsoInt => signed(bits, is_little_endian),
        AtomType::AudioSampleEntryIsoFloat => float(bits),
        // The type tells the size of these.
        AtomType::AudioSampleEntryS24 => signed(24, is_little_endian),
        AtomType::AudioSampleEntryS32 => signed(32, is_little_endian),
        AtomType::AudioSampleEntryF32 => float(32),
        AtomType::AudioSampleEntryF64 => float(64),
        _ => CODEC_ID_NULL_AUDIO,
    }
}

/// Determines the number of bytes per PCM sample for a PCM codec ID.
fn bytes_per_pcm_sample(pcm_codec_id: AudioCodecId) -> Result<u32> {
    let len = match pcm_codec_id {
        CODEC_ID_PCM_S8 | CODEC_ID_PCM_U8 => 1,
        CODEC_ID_PCM_S16BE | CODEC_ID_PCM_S16LE => 2,
        CODEC_ID_PCM_U16BE | CODEC_ID_PCM_U16LE => 2,
        CODEC_ID_PCM_S24BE | CODEC_ID_PCM_S24LE => 3,
        CODEC_ID_PCM_U24BE | CODEC_ID_PCM_U24LE => 3,
        CODEC_ID_PCM_S32BE | CODEC_ID_PCM_S32LE => 4,
        CODEC_ID_PCM_U32BE | CODEC_ID_PCM_U32LE => 4,
        CODEC_ID_PCM_F32BE | CODEC_ID_PCM_F32LE => 4,
        CODEC_ID_PCM_F64BE | CODEC_ID_PCM_F64LE => 8,
        // An LPCM sample entry only describes its samples in version 2.
        _ => return unsupported_error("isomp4 (stsd): unknown pcm sample format"),
    };

    Ok(len)
}

/// Gets the PCM codec from the LPCM parameters in the version 2 sample entry atom.
fn lpcm_codec_id(bits_per_sample: u32, lpcm_flags: u32) -> AudioCodecId {
    let is_floating_point = lpcm_flags & 0x1 != 0;
    let is_big_endian = lpcm_flags & 0x2 != 0;
    let is_signed = lpcm_flags & 0x4 != 0;

    if is_floating_point {
        // Floating-point sample format.
        match bits_per_sample {
            32 if is_big_endian => CODEC_ID_PCM_F32BE,
            64 if is_big_endian => CODEC_ID_PCM_F64BE,
            32 => CODEC_ID_PCM_F32LE,
            64 => CODEC_ID_PCM_F64LE,
            _ => CODEC_ID_NULL_AUDIO,
        }
    }
    else {
        // Integer sample format.
        if is_signed {
            // Signed-integer sample format.
            match bits_per_sample {
                8 => CODEC_ID_PCM_S8,
                16 if is_big_endian => CODEC_ID_PCM_S16BE,
                24 if is_big_endian => CODEC_ID_PCM_S24BE,
                32 if is_big_endian => CODEC_ID_PCM_S32BE,
                16 => CODEC_ID_PCM_S16LE,
                24 => CODEC_ID_PCM_S24LE,
                32 => CODEC_ID_PCM_S32LE,
                _ => CODEC_ID_NULL_AUDIO,
            }
        }
        else {
            // Unsigned-integer sample format.
            match bits_per_sample {
                8 => CODEC_ID_PCM_U8,
                16 if is_big_endian => CODEC_ID_PCM_U16BE,
                24 if is_big_endian => CODEC_ID_PCM_U24BE,
                32 if is_big_endian => CODEC_ID_PCM_U32BE,
                16 => CODEC_ID_PCM_U16LE,
                24 => CODEC_ID_PCM_U24LE,
                32 => CODEC_ID_PCM_U32LE,
                _ => CODEC_ID_NULL_AUDIO,
            }
        }
    }
}

/// Gets the audio channels for a PCM sample entry.
fn pcm_channels(num_channels: u32) -> Result<Channels> {
    if num_channels < 1 {
        return decode_error("isomp4: invalid number of channels");
    }

    if num_channels > 32 {
        return unsupported_error("isomp4: maximum 32 channels");
    }

    // The channels do not have a speaker assignment. Symphonia does not have a way to represent this
    // yet, so they get their usual places.
    let positions = match num_channels {
        1 => Some(Position::FRONT_LEFT),
        _ => Position::usual_for_count(num_channels)
            .or_else(|| Position::from_bits(!((!0 << 1) << (num_channels - 1)))),
    };

    match positions {
        Some(positions) => Ok(Channels::Positioned(positions)),
        _ => unsupported_error("isomp4: unsupported number of channels"),
    }
}

/// Gets the audio channels for the speaker of each channel, in the order of the samples.
fn channels_of_speakers(speakers: &[Position]) -> Option<Channels> {
    let all = speakers.iter().fold(Position::empty(), |all, speaker| all | *speaker);

    // Two channels for one speaker are not a layout.
    if all.bits().count_ones() as usize != speakers.len() {
        return None;
    }

    if speakers.is_sorted_by_key(|speaker| speaker.bits()) {
        return Some(Channels::Positioned(all));
    }

    Some(Channels::Custom(speakers.iter().copied().map(ChannelLabel::Positioned).collect()))
}

/// Visual sample entry.
#[allow(dead_code)]
#[derive(Debug, Default)]
pub struct VisualSampleEntry {
    pub width: u16,
    pub height: u16,
    pub horiz_res: f64,
    pub vert_res: f64,
    /// Frame count per sample.
    pub frame_count: u16,
    pub compressor: Option<String>,
    pub codec_id: VideoCodecId,
    pub profile: Option<CodecProfile>,
    pub level: Option<u32>,
    pub extra_data: Vec<VideoExtraData>,
    pub pixel_aspect_ratio: Option<(u32, u32)>,
    pub color: VideoColor,
    pub light: VideoLight,
}

impl VisualSampleEntry {
    pub(crate) fn make_codec_params(&self) -> VideoCodecParameters {
        let mut codec_params = VideoCodecParameters {
            width: Some(self.width),
            height: Some(self.height),
            codec: self.codec_id,
            extra_data: self.extra_data.clone(),
            sample_aspect_ratio: self.pixel_aspect_ratio,
            color: self.color,
            light: self.light,
            ..Default::default()
        };

        if let Some(profile) = self.profile {
            codec_params.with_profile(profile);
        }
        if let Some(level) = self.level {
            codec_params.with_level(level);
        }

        codec_params
    }
}

impl Atom for VisualSampleEntry {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, header: &AtomHeader) -> Result<Self> {
        // SampleEntry portion

        // Reserved. All 0.
        it.ignore_bytes(6)?;

        // Sample entry data reference.
        let _ = it.read_u16()?;

        // VisualSampleEntry portion

        // Reserved.
        it.ignore_bytes(16)?;

        let mut entry = VisualSampleEntry {
            width: it.read_u16()?,
            height: it.read_u16()?,
            horiz_res: f64::from(FpU16::parse_raw(it.read_u32()?)),
            vert_res: f64::from(FpU16::parse_raw(it.read_u32()?)),
            // The type of the entry says it for these. For the others, the settings do.
            codec_id: match header.atom_type() {
                AtomType::VisualSampleEntryAv1 => CODEC_ID_AV1,
                AtomType::VisualSampleEntryJpeg => CODEC_ID_MJPEG,
                AtomType::VisualSampleEntryVp8 => CODEC_ID_VP8,
                AtomType::VisualSampleEntryVp9 => CODEC_ID_VP9,
                _ => Default::default(),
            },
            ..Default::default()
        };

        // Reserved.
        let _ = it.read_u32()?;

        entry.frame_count = it.read_u16()?;

        entry.compressor = {
            let len = usize::from(it.read_u8()?);

            let mut name = [0u8; 31];
            it.read_buf_exact(&mut name)?;

            if len > 31 {
                return decode_error("isomp4 (stsd): compressor name length exceeds 31 bytes");
            }

            match str::from_utf8(&name[..len]) {
                Ok(name) => Some(name.to_string()),
                _ => None,
            }
        };

        let _depth = it.read_u16()?;

        // Reserved.
        it.read_u16()?;

        while let Some(entry_header) = it.next_header()? {
            match entry_header.atom_type {
                AtomType::Esds => {
                    let atom = it.read_atom::<EsdsAtom>()?;
                    atom.fill_video_sample_entry(&mut entry)?;
                }
                AtomType::Av1Configuration => {
                    let atom = it.read_atom::<Av1CAtom>()?;
                    atom.fill_video_sample_entry(&mut entry);
                }
                AtomType::AvcConfiguration => {
                    let atom = it.read_atom::<AvcCAtom>()?;
                    atom.fill_video_sample_entry(&mut entry);
                }
                AtomType::HevcConfiguration => {
                    let atom = it.read_atom::<HvcCAtom>()?;
                    atom.fill_video_sample_entry(&mut entry);
                }
                AtomType::DolbyVisionConfiguration => {
                    let atom = it.read_atom::<DoviAtom>()?;
                    atom.fill_video_sample_entry(&mut entry);
                }
                AtomType::ColorInformation => {
                    // One that is cut short states nothing.
                    if let Ok(atom) = it.read_atom::<ColrAtom>() {
                        atom.fill_video_sample_entry(&mut entry);
                    }
                }
                AtomType::VpConfiguration => {
                    if let Ok(atom) = it.read_atom::<VpcCAtom>() {
                        atom.fill_video_sample_entry(&mut entry);
                    }
                }
                AtomType::ContentLightLevel | AtomType::ContentLightLevelVp => {
                    if let Ok(atom) = it.read_atom::<ContentLightAtom>() {
                        atom.fill_video_sample_entry(&mut entry);
                    }
                }
                AtomType::MasteringDisplay | AtomType::MasteringDisplayVp => {
                    if let Ok(atom) = it.read_atom::<MasteringDisplayAtom>() {
                        atom.fill_video_sample_entry(&mut entry);
                    }
                }
                AtomType::PixelAspectRatio => {
                    if let Ok(atom) = it.read_atom::<PaspAtom>() {
                        atom.fill_video_sample_entry(&mut entry);
                    }
                }
                _ => {
                    debug!("unknown visual sample entry sub-atom: {:?}.", entry_header.atom_type());
                }
            }
        }

        Ok(entry)
    }
}

#[derive(Debug)]
pub enum SubtitleCodecSpecific {
    /// MOV_TEXT
    TimedText,
}

/// Subtitle sample entry type.
#[allow(dead_code)]
#[derive(Debug)]
pub struct SubtitleSampleEntry {
    btrt: Option<BtrtAtom>,
    txtc: Option<TxtcAtom>,
    codec_specific: Option<SubtitleCodecSpecific>,
}

impl SubtitleSampleEntry {
    pub(crate) fn make_codec_params(&self) -> SubtitleCodecParameters {
        let mut codec_params = SubtitleCodecParameters::new();

        if let Some(SubtitleCodecSpecific::TimedText) = self.codec_specific {
            codec_params.for_codec(CODEC_ID_MOV_TEXT);
        }

        codec_params
    }
}

impl Atom for SubtitleSampleEntry {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, header: &AtomHeader) -> Result<Self> {
        // SampleEntry portion

        // Reserved. All 0.
        it.ignore_bytes(6)?;

        // Sample entry data reference.
        let _ = it.read_u16()?;

        let mut codec_specific = None;
        // SubtitleSampleEntry portion

        match header.atom_type {
            AtomType::SubtitleSampleEntryText => {
                let _encoding = it.read_null_terminated_utf8()?;
                let _mime_type = it.read_null_terminated_utf8()?;
            }
            AtomType::SubtitleSampleEntryTimedText => {
                // Standard - 3GPP TS 26.245 - TextSampleEntry
                // display flags - 4 bytes
                // horizontal justification - 1 bytes
                // vertical justification - 1 bytes
                // background color rgba - 4 bytes
                // box record - 8 bytes
                // style record - 12 bytes
                it.ignore_bytes(30)?;

                codec_specific = Some(SubtitleCodecSpecific::TimedText);
            }
            AtomType::SubtitleSampleEntryXml => {
                let _namespace = it.read_null_terminated_utf8()?;
                let _schema_location = it.read_null_terminated_utf8()?;
                let _auxiliary_mime_types = it.read_null_terminated_utf8()?;
            }
            _ => {}
        }

        let mut btrt = None;
        let mut txtc = None;

        while let Some(entry_header) = it.next_header()? {
            match entry_header.atom_type {
                AtomType::BitRate => {
                    btrt = Some(it.read_atom::<BtrtAtom>()?);
                }
                AtomType::TextConfig => {
                    txtc = Some(it.read_atom::<TxtcAtom>()?);
                }
                _ => {
                    debug!(
                        "unknown subtitle sample entry sub-atom: {:?}.",
                        entry_header.atom_type()
                    );
                }
            }
        }

        Ok(SubtitleSampleEntry { btrt, txtc, codec_specific })
    }
}

/// Bitrate atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct BtrtAtom {
    /// Size of the decoding buffer for an elementary stream in bytes.
    pub buf_size_db: u32,
    /// Maximum bitrate in bits/second over a window of 1 second.
    pub max_bitrate: u32,
    /// Average bitrate in bits/second.
    pub avg_bitrate: u32,
}

impl Atom for BtrtAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        Ok(BtrtAtom {
            buf_size_db: it.read_u32()?,
            max_bitrate: it.read_u32()?,
            avg_bitrate: it.read_u32()?,
        })
    }
}

/// Text config atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct TxtcAtom {
    /// Initial text to be prepended before the contents of each sync sample.
    pub text_config: String,
}

impl Atom for TxtcAtom {
    fn read<R: ReadAtom>(it: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        let (_, _) = it.read_extended_header()?;
        let text_config = it.read_null_terminated_utf8()?;
        Ok(TxtcAtom { text_config })
    }
}

/// Clean aperture atom.
#[allow(dead_code)]
#[derive(Debug)]
pub struct ClapAtom {
    pub h_spacing: u32,
    pub v_spacing: u32,
}

impl Atom for ClapAtom {
    fn read<R: ReadAtom>(reader: &mut AtomIterator<R>, _header: &AtomHeader) -> Result<Self> {
        Ok(ClapAtom { h_spacing: reader.read_u32()?, v_spacing: reader.read_u32()? })
    }
}
