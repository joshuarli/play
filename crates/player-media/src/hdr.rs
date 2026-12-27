//! What a stream says about a picture with high dynamic range.

use crate::session::StreamInfo;
use oxideav_h265::{hvcc::{extradata_is_hvcc, parse_hvcc}, nal::{strip_emulation_prevention, NalHeader}, sei::{SeiMessage, SeiNalType, SeiPayload}};
use std::ffi::c_int;
use symphonia::core::codecs::video::VideoLight;

pub const AVCOL_TRC_SMPTE2084: c_int = 16;
pub const AVCOL_TRC_ARIB_STD_B67: c_int = 18;

/// The brightest light that the PQ curve can say.
const MOST_LIGHT: f32 = 10_000.0;

/// The colours are the numbers of ITU-T H.273, and 2 is unknown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrColor {
    pub primaries: c_int,
    pub transfer: c_int,
    pub light: VideoLight,
}

impl Default for HdrColor {
    fn default() -> Self {
        Self { primaries: 2, transfer: 2, light: VideoLight::default() }
    }
}

impl HdrColor {
    pub(crate) fn has_high_range(&self) -> bool {
        self.transfer == AVCOL_TRC_SMPTE2084 || self.transfer == AVCOL_TRC_ARIB_STD_B67
    }
}

/// What a stream has said so far. An HEVC stream can say its light in any packet.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StreamHdr {
    pub color: HdrColor,
    /// The bytes of a length before each unit, while some light of an HEVC stream is unknown.
    unit_length: Option<usize>,
}

impl StreamHdr {
    pub(crate) fn of(info: &StreamInfo) -> Self {
        let color = HdrColor { primaries: info.color_primaries, transfer: info.color_trc, light: info.light };
        let is_searched = info.codec_name == "hevc" && color.has_high_range();
        let sizes = info.extradata.get(21).filter(|_| is_searched);
        Self { color, unit_length: sizes.map(|sizes| usize::from(sizes & 3) + 1) }
    }

    pub(crate) fn read_packet(&mut self, data: &[u8]) {
        let Some(unit_length) = self.unit_length else { return };
        if has_display(self.color.light) && has_content(self.color.light) {
            self.unit_length = None;
        } else {
            self.color.light = joined(self.color.light, packet_light(data, unit_length));
        }
    }

    pub(crate) fn read_av1(&mut self, picture: &rav1d::rust_api::Picture) {
        let (primaries, transfer) = (picture.color_primaries() as c_int, picture.transfer_characteristic() as c_int);
        if primaries != 2 {
            self.color.primaries = primaries;
        }
        if transfer != 2 {
            self.color.transfer = transfer;
        }
        let mut light = self.color.light;
        if let Some(level) = picture.content_light() {
            light.max_content = f32::from(level.max_content_light_level);
            light.max_average = f32::from(level.max_frame_average_light_level);
        }
        if let Some(display) = picture.mastering_display() {
            let point = |[x, y]: [u16; 2]| [f32::from(x) / 65536.0, f32::from(y) / 65536.0];
            let [red, green, blue] = display.primaries;
            light.primaries = [red, green, blue, display.white_point].map(point);
            light.max_luminance = display.max_luminance as f32 / 256.0;
            light.min_luminance = display.min_luminance as f32 / 16384.0;
        }
        self.color.light = believable(light);
    }
}

/// Leaves out what no display and no picture can have.
pub(crate) fn believable(light: VideoLight) -> VideoLight {
    let luminance = |value: f32| if value > 0.0 && value <= MOST_LIGHT { value } else { 0.0 };
    let mut light = VideoLight {
        primaries: light.primaries,
        min_luminance: luminance(light.min_luminance),
        max_luminance: luminance(light.max_luminance),
        max_content: luminance(light.max_content),
        max_average: luminance(light.max_average),
    };
    if light.max_luminance <= light.min_luminance {
        light.min_luminance = 0.0;
        light.max_luminance = 0.0;
    }
    // All of x, y and z are parts of 1, and three colours on a line hold none between them.
    let is_point = |[x, y]: [f32; 2]| x > 0.0 && y > 0.0 && x + y <= 1.0;
    let [[red_x, red_y], [green_x, green_y], [blue_x, blue_y], _] = light.primaries;
    let area = (green_x - red_x) * (blue_y - red_y) - (blue_x - red_x) * (green_y - red_y);
    if !light.primaries.into_iter().all(is_point) || area.abs() < 0.01 {
        light.primaries = [[0.0; 2]; 4];
    }
    light
}

fn has_display(light: VideoLight) -> bool {
    light.max_luminance > 0.0 || light.primaries[0][0] > 0.0
}

fn has_content(light: VideoLight) -> bool {
    light.max_content > 0.0 || light.max_average > 0.0
}

/// What `light` leaves open about the display or about the film is taken from `other`.
pub(crate) fn joined(light: VideoLight, other: VideoLight) -> VideoLight {
    let display = if has_display(light) { light } else { other };
    let content = if has_content(light) { light } else { other };
    VideoLight { max_content: content.max_content, max_average: content.max_average, ..display }
}

/// The light in the settings of an HEVC stream.
pub(crate) fn hevc_light(extradata: &[u8]) -> VideoLight {
    let mut light = VideoLight::default();
    let settings = if extradata_is_hvcc(extradata) { parse_hvcc(extradata).ok() } else { None };
    for unit in settings.into_iter().flat_map(|settings| settings.nal_units) {
        if SeiNalType::from_nal_unit_type(unit.header.nal_unit_type) == Some(SeiNalType::Prefix) {
            read_messages(&unit.rbsp, &mut light);
        }
    }
    believable(light)
}

/// The light in a packet of an HEVC stream. It comes before the picture.
fn packet_light(data: &[u8], unit_length: usize) -> VideoLight {
    let mut light = VideoLight::default();
    let mut rest = data;
    while let Some((length, after)) = rest.split_at_checked(unit_length) {
        let length = length.iter().fold(0, |all, byte| all << 8 | usize::from(*byte));
        let Some((unit, after)) = after.split_at_checked(length) else { break };
        let Ok(header) = NalHeader::parse(unit) else { break };
        if header.is_vcl() {
            break;
        }
        if SeiNalType::from_nal_unit_type(header.nal_unit_type) == Some(SeiNalType::Prefix) {
            read_messages(&strip_emulation_prevention(&unit[2..]), &mut light);
        }
        rest = after;
    }
    believable(light)
}

fn read_messages(mut unit: &[u8], light: &mut VideoLight) {
    // The last byte only ends the unit.
    while unit.len() > 2 {
        let mut length = 0;
        let Ok(message) = SeiMessage::parse(unit, &mut length, SeiNalType::Prefix) else { return };
        unit = &unit[length..];
        match message.payload {
            SeiPayload::ContentLightLevelInfo(level) => {
                light.max_content = f32::from(level.max_content_light_level);
                light.max_average = f32::from(level.max_pic_average_light_level);
            }
            SeiPayload::MasteringDisplayColourVolume(display) => {
                let point = |x, y| [f32::from(x) / 50_000.0, f32::from(y) / 50_000.0];
                let ([green_x, blue_x, red_x], [green_y, blue_y, red_y]) = (display.display_primaries_x, display.display_primaries_y);
                light.primaries = [
                    point(red_x, red_y), point(green_x, green_y), point(blue_x, blue_y),
                    point(display.white_point_x, display.white_point_y),
                ];
                light.max_luminance = display.max_display_mastering_luminance as f32 / 10_000.0;
                light.min_luminance = display.min_display_mastering_luminance as f32 / 10_000.0;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_that_cannot_be_is_left_out() {
        let good = VideoLight {
            primaries: [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06], [0.3127, 0.329]],
            min_luminance: 0.005,
            max_luminance: 1000.0,
            max_content: 900.0,
            max_average: 400.0,
        };
        assert_eq!(believable(good), good);
        let no_display = VideoLight { min_luminance: 0.0, max_luminance: 0.0, ..good };
        for (min_luminance, max_luminance) in [(1000.0, 0.005), (5.0, 5.0), (0.005, f32::NAN), (0.005, -1.0), (0.005, 429_496.7)] {
            assert_eq!(believable(VideoLight { min_luminance, max_luminance, ..good }), no_display, "{min_luminance} to {max_luminance}");
        }
        assert_eq!(believable(VideoLight { max_content: f32::INFINITY, ..good }).max_content, 0.0);
        for primaries in [[[0.3; 2]; 4], [[0.68, 0.32], [0.265, 0.69], [0.15, 0.0], [0.3127, 0.329]], [[0.9; 2], [0.265, 0.69], [0.15, 0.06], [0.3127, 0.329]]] {
            assert_eq!(believable(VideoLight { primaries, ..good }).primaries, [[0.0; 2]; 4], "{primaries:?}");
        }
    }

    #[test]
    fn a_packet_that_is_cut_short_says_no_light() {
        let message = [0x4e, 1, 144, 4, 0x03, 0xe8, 0x01, 0x90, 0x80];
        let mut packet = vec![0, 9];
        packet.extend(message);
        let light = VideoLight { max_content: 1000.0, max_average: 400.0, ..VideoLight::default() };
        assert_eq!(packet_light(&packet, 2), light);
        for length in 0..packet.len() {
            assert_eq!(packet_light(&packet[..length], 2), VideoLight::default(), "{length} bytes");
        }
        // Nothing after the start of a picture is read.
        let picture = [&[0, 3, 0x26, 1, 0][..], &packet[..]].concat();
        assert_eq!(packet_light(&picture, 2), VideoLight::default());
    }
}
