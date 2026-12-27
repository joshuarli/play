//! What a video stream itself says about its colours and the shape of its pixels.

use crate::hdr;
use crate::video::{AVCOL_RANGE_JPEG, AVCOL_RANGE_MPEG, AVCOL_SPC_BT2020_NCL, AVCOL_SPC_BT470BG, AVCOL_SPC_BT709, AVCOL_SPC_RGB, AVCOL_SPC_SMPTE170M};
use oxideav_mpeg4video::AspectRatio;
use std::ffi::c_int;
use symphonia::core::codecs::video::VideoLight;

/// The matrix number of SMPTE 240M.
const AVCOL_SPC_SMPTE240M: c_int = 7;

/// `None` is not stated. The colours are the numbers of ITU-T H.273, which are ffmpeg's too.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Stated {
    pub range: Option<c_int>,
    pub primaries: Option<c_int>,
    pub transfer: Option<c_int>,
    pub matrix: Option<c_int>,
    pub light: VideoLight,
    pub pixel_aspect: Option<(i32, i32)>,
    /// Where the samples of colour lie between those of brightness, in ffmpeg's numbers.
    pub chroma_location: Option<c_int>,
}

impl Stated {
    /// What `self` leaves open is taken from `other`.
    pub(crate) fn or(self, other: Self) -> Self {
        Self {
            range: self.range.or(other.range),
            primaries: self.primaries.or(other.primaries),
            transfer: self.transfer.or(other.transfer),
            matrix: self.matrix.or(other.matrix),
            light: hdr::joined(self.light, other.light),
            pixel_aspect: self.pixel_aspect.or(other.pixel_aspect),
            chroma_location: self.chroma_location.or(other.chroma_location),
        }
    }

    fn with_color(mut self, primaries: u8, transfer: u8, matrix: u8) -> Self {
        self.primaries = color_number(primaries);
        self.transfer = color_number(transfer);
        self.matrix = color_number(matrix);
        self
    }

    pub(crate) fn with_light(self, light: VideoLight) -> Self {
        Self { light: hdr::believable(light), ..self }
    }

    fn with_aspect(mut self, (num, den): (u16, u16)) -> Self {
        self.pixel_aspect = (num > 0 && den > 0).then(|| (i32::from(num), i32::from(den)));
        self
    }
}

impl From<symphonia::core::codecs::video::VideoColor> for Stated {
    fn from(color: symphonia::core::codecs::video::VideoColor) -> Self {
        Self {
            range: color.full_range.map(color_range),
            primaries: color.primaries.and_then(color_number),
            transfer: color.transfer.and_then(color_number),
            matrix: color.matrix.and_then(color_number),
            light: VideoLight::default(),
            pixel_aspect: None,
            chroma_location: None,
        }
    }
}

/// 2 says that the number is unknown.
fn color_number(number: u8) -> Option<c_int> {
    (number != 2).then(|| c_int::from(number))
}

/// From the number in the settings of H.264 and HEVC, which is 0 if they don't have it. MPEG-4 is always as 0.
fn chroma_location(number: Option<u32>) -> Option<c_int> {
    let number = number.unwrap_or(0);
    (number < 6).then(|| number as c_int + 1)
}

pub(crate) fn color_range(is_full: bool) -> c_int {
    if is_full { AVCOL_RANGE_JPEG } else { AVCOL_RANGE_MPEG }
}

/// Reads the settings of a stream, or a packet that starts with them.
pub(crate) fn stated(codec_name: &str, data: &[u8]) -> Stated {
    match codec_name {
        "h264" => h264(data),
        "hevc" => hevc(data),
        "mpeg4" => mpeg4(data),
        "vp9" => vp9(data),
        _ => None,
    }
    .unwrap_or_default()
}

/// ITU-T H.264, table E-1, which is table E.1 of H.265 too. The first entry is unknown.
fn listed_aspect(index: u8) -> (u16, u16) {
    const LIST: [(u16, u16); 17] = [
        (0, 0), (1, 1), (12, 11), (10, 11), (16, 11), (40, 33), (24, 11), (20, 11), (32, 11),
        (80, 33), (18, 11), (15, 11), (64, 33), (160, 99), (4, 3), (3, 2), (2, 1),
    ];
    LIST.get(usize::from(index)).copied().unwrap_or((0, 0))
}

fn h264(data: &[u8]) -> Option<Stated> {
    use oxideav_h264::{avcc::AvcDecoderConfigurationRecord, nal::{parse_nal_unit, AnnexBSplitter}, sps::Sps};
    let from_nal = |nal: &[u8]| {
        let nal = parse_nal_unit(nal).ok()?;
        Some(Sps::parse(&nal.rbsp).ok()?.vui)
    };
    let vui = if data.first() == Some(&1) {
        from_nal(AvcDecoderConfigurationRecord::parse(data).ok()?.sps.first()?)?
    } else {
        from_nal(AnnexBSplitter::new(data).find(|nal| nal.first().is_some_and(|header| header & 0x1f == 7))?)?
    };
    let location = vui.as_ref().and_then(|vui| vui.chroma_loc_info.as_ref()).map(|info| info.chroma_sample_loc_type_top_field);
    let mut out = Stated { chroma_location: chroma_location(location), ..Stated::default() };
    let Some(vui) = vui else { return Some(out) };
    if let Some(aspect) = &vui.aspect_ratio {
        out = out.with_aspect(aspect.extended_sar.unwrap_or_else(|| listed_aspect(aspect.aspect_ratio_idc)));
    }
    if let Some(signal) = &vui.video_signal_type {
        out.range = Some(color_range(signal.video_full_range_flag));
        if let Some(color) = &signal.colour_description {
            out = out.with_color(color.colour_primaries, color.transfer_characteristics, color.matrix_coefficients);
        }
    }
    Some(out)
}

/// Whether the picture in an H.264 packet is a B-frame, or `None` if there is no picture. Each unit has its length in so
/// many bytes in front, or a start code.
pub(crate) fn h264_is_b_frame(data: &[u8], length_size: Option<u8>) -> Option<bool> {
    use oxideav_h264::nal::{AnnexBSplitter, AvccSplitter};
    let slice = |nal: &[u8]| {
        let (header, slice) = nal.split_first()?;
        if !matches!(header & 0x1f, 1 | 2 | 5) {
            return None;
        }
        // Two numbers in Exp-Golomb code: the first macroblock, and the type.
        let mut bits = slice.iter().take(8).fold(0u64, |bits, byte| bits << 8 | u64::from(*byte));
        bits <<= 64 - 8 * slice.len().clamp(1, 8);
        bits = bits.checked_shl(2 * bits.leading_zeros() + 1).unwrap_or(0);
        let zeros = bits.leading_zeros();
        let kind = bits.checked_shr(63 - (2 * zeros).min(63)).unwrap_or(0).saturating_sub(1);
        Some(kind % 5 == 1)
    };
    match length_size {
        Some(size) => AvccSplitter::new(data, size).ok()?.map_while(Result::ok).find_map(slice),
        None => AnnexBSplitter::new(data).find_map(slice),
    }
}

fn hevc(data: &[u8]) -> Option<Stated> {
    use oxideav_h265::{hvcc::{extradata_is_hvcc, parse_hvcc}, nal::NalIter, sps::SeqParameterSet};
    const SPS: u8 = 33;
    let nal = if extradata_is_hvcc(data) {
        parse_hvcc(data).ok()?.nal_units.into_iter().find(|nal| nal.header.nal_unit_type == SPS)?
    } else {
        NalIter::new(data).filter_map(Result::ok).find(|nal| nal.header.nal_unit_type == SPS)?
    };
    let vui = SeqParameterSet::parse(&nal.rbsp).ok()?.vui_parameters;
    let location = vui.as_ref().and_then(|vui| vui.chroma_loc_info_present_flag.then_some(vui.chroma_sample_loc_type_top_field));
    let mut out = Stated { chroma_location: chroma_location(location), light: hdr::hevc_light(data), ..Stated::default() };
    let Some(vui) = vui else { return Some(out) };
    out = out.with_aspect(vui.sar_width.zip(vui.sar_height).unwrap_or(listed_aspect(vui.aspect_ratio_idc)));
    if let Some(signal) = &vui.video_signal_type {
        out.range = Some(color_range(signal.video_full_range_flag));
        if let Some(color) = &signal.colour_description {
            out = out.with_color(color.colour_primaries, color.transfer_characteristics, color.matrix_coeffs);
        }
    }
    Some(out)
}

fn mpeg4(data: &[u8]) -> Option<Stated> {
    use oxideav_mpeg4video::{parse_video_object_layer, parse_visual_object_header};
    let mut out = Stated { chroma_location: chroma_location(None), ..Stated::default() };
    let starts = data.windows(4).enumerate().filter(|(_, bytes)| bytes.starts_with(&[0, 0, 1]));
    for (at, code) in starts {
        match code[3] {
            0xb5 => {
                if let Ok(object) = parse_visual_object_header(&data[at..])
                    && let Some(signal) = object.video_signal_type
                {
                    out.range = Some(color_range(signal.video_range));
                    if let Some(color) = signal.colour {
                        out = out.with_color(color.colour_primaries, color.transfer_characteristics, color.matrix_coefficients);
                    }
                }
            }
            0x20..=0x2f => {
                return Some(out.with_aspect(match parse_video_object_layer(&data[at..], 0).ok()?.aspect_ratio {
                    AspectRatio::Square => (1, 1),
                    AspectRatio::Par12x11 => (12, 11),
                    AspectRatio::Par10x11 => (10, 11),
                    AspectRatio::Par16x11 => (16, 11),
                    AspectRatio::Par40x33 => (40, 33),
                    AspectRatio::Extended { par_width, par_height } => (par_width.into(), par_height.into()),
                    AspectRatio::Reserved(_) => (0, 0),
                }));
            }
            // A picture. The settings are before it.
            0xb6 => break,
            _ => {}
        }
    }
    Some(out)
}

/// `data` is a packet. Only a keyframe says it.
fn vp9(data: &[u8]) -> Option<Stated> {
    use oxideav_vp9::{parse_uncompressed_header, ColorSpace, FrameType};
    let header = parse_uncompressed_header(data).ok()?;
    if header.show_existing_frame || header.frame_type != FrameType::KeyFrame {
        return None;
    }
    let color = header.color_config;
    Some(Stated {
        range: Some(color_range(color.color_range_full)),
        matrix: match color.color_space {
            ColorSpace::Bt601 => Some(AVCOL_SPC_BT470BG),
            ColorSpace::Bt709 => Some(AVCOL_SPC_BT709),
            ColorSpace::Smpte170 => Some(AVCOL_SPC_SMPTE170M),
            ColorSpace::Smpte240 => Some(AVCOL_SPC_SMPTE240M),
            ColorSpace::Bt2020 => Some(AVCOL_SPC_BT2020_NCL),
            ColorSpace::Rgb => Some(AVCOL_SPC_RGB),
            ColorSpace::Unknown | ColorSpace::Reserved => None,
        },
        ..Default::default()
    })
}
