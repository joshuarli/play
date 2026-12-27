mod error;
mod hdr;
mod keyframe;
mod mpa;
mod picture;
mod session;
#[allow(dead_code)]
mod sys;
pub mod video;
#[cfg(target_os = "macos")]
mod vt;

pub use error::MediaError;
pub use hdr::{HdrColor, AVCOL_TRC_ARIB_STD_B67, AVCOL_TRC_SMPTE2084};
pub use keyframe::KeyPictures;
pub use session::{Attachment, ChapterInfo, MediaSession, Packet, StreamInfo, StreamKind};
pub use video::{
    HwRequest, PumpResult, VideoFrame, VideoGeometry, VideoSession, AVCOL_RANGE_JPEG, AVCOL_RANGE_MPEG,
    AVCOL_RANGE_UNSPECIFIED, AVCOL_SPC_BT2020_NCL, AVCOL_SPC_BT470BG, AVCOL_SPC_BT709,
    AVCOL_SPC_SMPTE170M, AVCOL_SPC_UNSPECIFIED, AV_PIX_FMT_GRAY8, AV_PIX_FMT_NV12,
    AV_PIX_FMT_NV21, AV_PIX_FMT_RGB24, AV_PIX_FMT_RGBA, AV_PIX_FMT_YUV420P, AV_PIX_FMT_YUV422P,
    AV_PIX_FMT_YUV444P, AV_PIX_FMT_YUV420P10LE, AV_PIX_FMT_YUV422P10LE, AV_PIX_FMT_YUV444P10LE, AV_PIX_FMT_P010LE,
};
pub use symphonia::core::codecs::video::VideoLight;
