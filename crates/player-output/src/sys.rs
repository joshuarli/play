use core::ffi::{c_char, c_int, c_uint, c_void};

pub(crate) const PLACEBO_VERSION: &str = "v7.387.0";
pub(crate) const PLACEBO_API_VERSION: c_int = 387;

pub(crate) const PL_FMT_UNORM: c_int = 1;

pub(crate) const PL_FMT_CAP_SAMPLEABLE: c_int = 1;
pub(crate) const PL_FMT_CAP_RENDERABLE: c_int = 1 << 3;
#[cfg(test)]
pub(crate) const PL_FMT_CAP_HOST_READABLE: c_int = 1 << 9;

pub(crate) type PlLog = *const c_void;
pub(crate) type PlGpu = *mut c_void;
pub(crate) type PlTex = *mut c_void;
pub(crate) type PlFmt = *const c_void;
pub(crate) type PlRenderer = *mut c_void;

pub const PL_COLOR_SYSTEM_BT_601: c_int = 1;
pub const PL_COLOR_SYSTEM_BT_709: c_int = 2;
pub const PL_COLOR_SYSTEM_BT_2020_NC: c_int = 4;
pub(crate) const PL_COLOR_SYSTEM_RGB: c_int = 12;
pub const PL_COLOR_LEVELS_LIMITED: c_int = 1;
pub const PL_COLOR_LEVELS_FULL: c_int = 2;
pub const PL_COLOR_PRIM_BT_709: c_int = 3;
pub const PL_COLOR_PRIM_BT_2020: c_int = 6;
pub const PL_COLOR_PRIM_DCI_P3: c_int = 11;
pub const PL_COLOR_PRIM_DISPLAY_P3: c_int = 12;
pub(crate) const PL_COLOR_TRC_SRGB: c_int = 2;
pub const PL_COLOR_TRC_PQ: c_int = 12;
pub const PL_COLOR_TRC_HLG: c_int = 13;
pub(crate) const PL_ALPHA_INDEPENDENT: c_int = 1;

pub(crate) const PL_TEX_ADDRESS_CLAMP: c_int = 0;
pub(crate) const PL_FIELD_NONE: c_int = 0;
pub(crate) const PL_ROTATION_0: c_int = 0;

#[repr(C)]
pub struct PlPlane {
    pub texture: PlTex,
    pub address_mode: c_int,
    pub flipped: bool,
    pub components: c_int,
    pub component_mapping: [c_int; 4],
    pub shift_x: f32,
    pub shift_y: f32,
}

#[repr(C)]
pub struct PlBitEncoding {
    pub sample_depth: c_int,
    pub color_depth: c_int,
    pub bit_shift: c_int,
}

#[repr(C)]
pub struct PlColorRepr {
    pub sys: c_int,
    pub levels: c_int,
    pub alpha: c_int,
    pub bits: PlBitEncoding,
    pub dovi: *const c_void,
}

#[repr(C)]
pub struct PlHdrMetadata {
    /// x and y of red, green, blue and white.
    pub prim: [[f32; 2]; 4],
    pub min_luma: f32,
    pub max_luma: f32,
    pub max_cll: f32,
    pub max_fall: f32,
    pub opaque: [u8; 100],
}

impl PlHdrMetadata {
    pub const NONE: Self = Self {
        prim: [[0.0; 2]; 4],
        min_luma: 0.0,
        max_luma: 0.0,
        max_cll: 0.0,
        max_fall: 0.0,
        opaque: [0; 100],
    };
}

#[repr(C)]
pub struct PlColorSpace {
    pub primaries: c_int,
    pub transfer: c_int,
    pub hdr: PlHdrMetadata,
}

#[repr(C)]
pub struct PlIccProfile {
    pub data: *const c_void,
    pub len: usize,
    pub signature: u64,
}

#[derive(Clone, Copy)]
#[repr(C, align(8))]
pub struct PlFilmGrain {
    pub opaque: [u8; 208],
}

#[repr(C)]
pub struct PlRect2df {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

pub(crate) const PL_OVERLAY_NORMAL: c_int = 0;
pub(crate) const PL_OVERLAY_COORDS_DST_FRAME: c_int = 3;

#[repr(C)]
pub struct PlOverlayPart {
    pub src: PlRect2df,
    pub dst: PlRect2df,
    pub color: [f32; 4],
}

#[repr(C)]
pub struct PlOverlay {
    pub tex: PlTex,
    pub mode: c_int,
    pub coords: c_int,
    pub repr: PlColorRepr,
    pub color: PlColorSpace,
    pub parts: *const PlOverlayPart,
    pub num_parts: c_int,
}

#[repr(C)]
pub struct PlFrame {
    pub num_planes: c_int,
    pub planes: [PlPlane; 4],
    pub enhancement_layer: *const PlFrame,
    pub field: c_int,
    pub first_field: c_int,
    pub prev: *const PlFrame,
    pub next: *const PlFrame,
    pub acquire: Option<unsafe extern "C" fn(PlGpu, *mut PlFrame) -> bool>,
    pub release: Option<unsafe extern "C" fn(PlGpu, *mut PlFrame)>,
    pub repr: PlColorRepr,
    pub color: PlColorSpace,
    pub icc: *mut c_void,
    pub profile: PlIccProfile,
    pub lut: *const c_void,
    pub lut_type: c_int,
    pub crop: PlRect2df,
    pub rotation: c_int,
    pub pixel_aspect_ratio: f32,
    pub overlays: *const PlOverlay,
    pub num_overlays: c_int,
    pub film_grain: PlFilmGrain,
    pub user_data: *mut c_void,
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct PlRenderParams {
    pub opaque: [u8; 288],
}

#[repr(C)]
pub(crate) struct PlVulkanParams {
    pub instance: VkInstance,
    pub get_proc_addr: *mut c_void,
    pub instance_params: *const c_void,
    pub surface: VkSurfaceKHR,
    pub device: *mut c_void,
    pub device_name: *const c_char,
    pub device_uuid: [u8; 16],
    pub allow_software: bool,
    pub async_transfer: bool,
    pub async_compute: bool,
    pub queue_count: c_int,
    pub no_compute: bool,
    pub extra_queues: u32,
    pub extensions: *const *const c_char,
    pub num_extensions: c_int,
    pub opt_extensions: *const *const c_char,
    pub num_opt_extensions: c_int,
    pub features: *const c_void,
    pub max_glsl_version: c_int,
    pub max_api_version: u32,
}

#[repr(C)]
pub(crate) struct PlVulkanHead {
    pub gpu: PlGpu,
}

pub(crate) type PlVulkan = *mut PlVulkanHead;

#[cfg(target_os = "macos")]
#[repr(C)]
pub(crate) struct PlMetalT {
    pub gpu: PlGpu,
    pub device: *mut c_void,
    pub queue: *mut c_void,
}

#[cfg(target_os = "macos")]
pub(crate) type PlMetal = *const PlMetalT;

#[cfg(target_os = "macos")]
#[repr(C)]
pub(crate) struct PlMetalParams {
    pub device: *mut c_void,
    pub queue: *mut c_void,
}

#[cfg(target_os = "macos")]
#[repr(C)]
pub(crate) struct PlMetalSwapchainParams {
    pub layer: *mut c_void,
}

pub(crate) type PlSwapchain = *mut c_void;

pub(crate) type VkInstance = *mut c_void;
pub(crate) type VkSurfaceKHR = u64;
pub(crate) type VkFlags = u32;

pub(crate) const VK_SUCCESS: c_int = 0;

pub(crate) const VK_STRUCTURE_TYPE_APPLICATION_INFO: c_int = 0;
pub(crate) const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: c_int = 1;
pub(crate) const VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR: c_int = 1000006000;
#[cfg(target_os = "macos")]
pub(crate) const VK_STRUCTURE_TYPE_METAL_SURFACE_CREATE_INFO_EXT: c_int = 1000217000;
#[cfg(target_os = "macos")]
pub(crate) const VK_INSTANCE_CREATE_ENUMERATE_PORTABILITY_BIT_KHR: VkFlags = 0x00000001;

pub(crate) const VK_PRESENT_MODE_MAILBOX_KHR: c_int = 1;

pub(crate) const VK_API_VERSION_1_2: u32 = 4202496;

#[repr(C)]
pub(crate) struct PlHandle {
    pub ptr: *mut c_void,
}

#[repr(C)]
pub(crate) struct PlSharedMem {
    pub handle: PlHandle,
    pub size: usize,
    pub offset: usize,
    pub drm_format_mod: u64,
    pub stride_w: usize,
    pub stride_h: usize,
    pub plane: c_uint,
}

#[repr(C)]
pub(crate) struct PlTexParams {
    pub w: c_int,
    pub h: c_int,
    pub d: c_int,
    pub format: PlFmt,
    pub sampleable: bool,
    pub renderable: bool,
    pub storable: bool,
    pub blit_src: bool,
    pub blit_dst: bool,
    pub host_writable: bool,
    pub host_readable: bool,
    pub export_handle: c_int,
    pub import_handle: c_int,
    pub shared_mem: PlSharedMem,
    pub initial_data: *const c_void,
    pub user_data: *mut c_void,
    pub debug_tag: *const c_char,
}

#[repr(C)]
pub(crate) struct PlRect3d {
    pub x0: c_int,
    pub y0: c_int,
    pub z0: c_int,
    pub x1: c_int,
    pub y1: c_int,
    pub z1: c_int,
}

#[repr(C)]
pub(crate) struct PlTexTransferParams {
    pub tex: PlTex,
    pub rc: PlRect3d,
    pub row_pitch: usize,
    pub depth_pitch: usize,
    pub timer: *mut c_void,
    pub callback: Option<unsafe extern "C" fn(*mut c_void)>,
    pub priv_data: *mut c_void,
    pub buf: *mut c_void,
    pub buf_offset: usize,
    pub ptr: *mut c_void,
    pub no_import: bool,
}

unsafe extern "C" {
    pub(crate) fn pl_version() -> *const c_char;

    #[link_name = "pl_log_create_387"]
    pub(crate) fn pl_log_create(api_ver: c_int, params: *const c_void) -> PlLog;
    pub(crate) fn pl_log_destroy(log: *mut PlLog);

    pub(crate) fn pl_vulkan_create(log: PlLog, params: *const PlVulkanParams) -> PlVulkan;
    pub(crate) fn pl_vulkan_destroy(vk: *mut PlVulkan);

    pub(crate) fn pl_renderer_create(log: PlLog, gpu: PlGpu) -> PlRenderer;
    pub(crate) fn pl_renderer_destroy(rr: *mut PlRenderer);

    pub(crate) fn pl_find_fmt(
        gpu: PlGpu,
        typ: c_int,
        num_components: c_int,
        min_depth: c_int,
        host_bits: c_int,
        caps: c_int,
    ) -> PlFmt;

    pub(crate) fn pl_tex_create(gpu: PlGpu, params: *const PlTexParams) -> PlTex;
    pub(crate) fn pl_tex_destroy(gpu: PlGpu, tex: *mut PlTex);
    #[cfg(target_os = "macos")]
    pub(crate) fn pl_tex_poll(gpu: PlGpu, tex: PlTex, timeout: u64) -> bool;
    pub(crate) fn pl_tex_upload(gpu: PlGpu, params: *const PlTexTransferParams) -> bool;
    pub(crate) fn pl_tex_download(gpu: PlGpu, params: *const PlTexTransferParams) -> bool;

    pub(crate) static pl_render_default_params: PlRenderParams;

    pub(crate) fn pl_frames_infer(rr: PlRenderer, image: *mut PlFrame, target: *mut PlFrame);
    pub(crate) fn pl_render_image(
        rr: PlRenderer,
        image: *const PlFrame,
        target: *const PlFrame,
        params: *const PlRenderParams,
    ) -> bool;

    pub(crate) fn pl_vulkan_create_swapchain(
        vk: PlVulkan,
        params: *const PlVulkanSwapchainParams,
    ) -> PlSwapchain;
    pub(crate) fn pl_swapchain_destroy(sw: *mut PlSwapchain);
    pub(crate) fn pl_swapchain_resize(sw: PlSwapchain, width: *mut c_int, height: *mut c_int) -> bool;
    pub(crate) fn pl_swapchain_start_frame(sw: PlSwapchain, frame: *mut PlSwapchainFrame) -> bool;
    pub(crate) fn pl_swapchain_submit_frame(sw: PlSwapchain) -> bool;
    pub(crate) fn pl_swapchain_swap_buffers(sw: PlSwapchain);

    pub(crate) fn vkCreateInstance(
        create_info: *const VkInstanceCreateInfo,
        allocator: *const c_void,
        instance: *mut VkInstance,
    ) -> c_int;
    pub(crate) fn vkDestroyInstance(instance: VkInstance, allocator: *const c_void);
    pub(crate) fn vkCreateWaylandSurfaceKHR(
        instance: VkInstance,
        create_info: *const VkWaylandSurfaceCreateInfoKHR,
        allocator: *const c_void,
        surface: *mut VkSurfaceKHR,
    ) -> c_int;
    pub(crate) fn vkDestroySurfaceKHR(
        instance: VkInstance,
        surface: VkSurfaceKHR,
        allocator: *const c_void,
    );
    #[cfg(target_os = "macos")]
    pub(crate) fn vkCreateMetalSurfaceEXT(
        instance: VkInstance,
        create_info: *const VkMetalSurfaceCreateInfoEXT,
        allocator: *const c_void,
        surface: *mut VkSurfaceKHR,
    ) -> c_int;
}

#[cfg(target_os = "macos")]
#[repr(C)]
pub(crate) struct VkMetalSurfaceCreateInfoEXT {
    pub s_type: c_int,
    pub next: *const c_void,
    pub flags: VkFlags,
    pub layer: *mut c_void,
}

#[repr(C)]
pub(crate) struct VkApplicationInfo {
    pub s_type: c_int,
    pub next: *const c_void,
    pub app_name: *const c_char,
    pub app_version: u32,
    pub engine_name: *const c_char,
    pub engine_version: u32,
    pub api_version: u32,
}

#[repr(C)]
pub(crate) struct VkInstanceCreateInfo {
    pub s_type: c_int,
    pub next: *const c_void,
    pub flags: VkFlags,
    pub app_info: *const VkApplicationInfo,
    pub layer_count: u32,
    pub layers: *const *const c_char,
    pub extension_count: u32,
    pub extensions: *const *const c_char,
}

#[repr(C)]
pub(crate) struct VkWaylandSurfaceCreateInfoKHR {
    pub s_type: c_int,
    pub next: *const c_void,
    pub flags: VkFlags,
    pub display: *mut c_void,
    pub surface: *mut c_void,
}

#[repr(C)]
pub(crate) struct PlVulkanSwapchainParams {
    pub surface: VkSurfaceKHR,
    pub present_mode: c_int,
    pub swapchain_depth: c_int,
    pub allow_suboptimal: bool,
    pub disable_10bit_sdr: bool,
    pub alpha_bits: u8,
    pub color_bits: u8,
}

#[repr(C)]
pub(crate) struct PlSwapchainFrame {
    pub fbo: PlTex,
    pub flipped: bool,
    pub color_repr: PlColorRepr,
    pub color_space: PlColorSpace,
}

#[cfg(target_os = "macos")]
#[link(name = "objc")]
unsafe extern "C" {
    pub(crate) fn objc_autoreleasePoolPush() -> *mut c_void;
    pub(crate) fn objc_autoreleasePoolPop(pool: *mut c_void);
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    pub(crate) fn pl_metal_wrap_iosurface(metal: PlMetal, surface: *mut c_void, plane: c_int, width: c_int, height: c_int, fmt: PlFmt) -> PlTex;
    pub(crate) fn pl_metal_create(log: PlLog, params: *const PlMetalParams) -> PlMetal;
    pub(crate) fn pl_metal_destroy(metal: *mut PlMetal);
    pub(crate) fn pl_metal_create_swapchain(
        metal: PlMetal,
        params: *const PlMetalSwapchainParams,
    ) -> PlSwapchain;
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, offset_of, size_of};

    unsafe extern "C" {
        static pl_color_space_hdr10: PlColorSpace;
        static pl_color_space_bt2020_hlg: PlColorSpace;
        static pl_hdr_metadata_hdr10: PlHdrMetadata;
        fn pl_raw_primaries_get(prim: c_int) -> *const [[f32; 2]; 4];
    }

    #[test]
    fn hdr_numbers_match_linked_library() {
        // SAFETY: the library never changes these.
        let (pq, hlg, light) = unsafe { (&pl_color_space_hdr10, &pl_color_space_bt2020_hlg, &pl_hdr_metadata_hdr10) };
        assert_eq!((pq.primaries, pq.transfer), (PL_COLOR_PRIM_BT_2020, PL_COLOR_TRC_PQ));
        assert_eq!((hlg.primaries, hlg.transfer), (PL_COLOR_PRIM_BT_2020, PL_COLOR_TRC_HLG));
        assert_eq!((light.prim[0], light.max_luma, light.max_cll), ([0.708, 0.292], 10_000.0, 10_000.0));
        assert!(light.min_luma < 0.001 && light.max_fall == 0.0);
        for (primaries, red, white) in [
            (PL_COLOR_PRIM_BT_709, [0.64, 0.33], [0.3127, 0.329]),
            (PL_COLOR_PRIM_BT_2020, [0.708, 0.292], [0.3127, 0.329]),
            (PL_COLOR_PRIM_DCI_P3, [0.68, 0.32], [0.314, 0.351]),
            (PL_COLOR_PRIM_DISPLAY_P3, [0.68, 0.32], [0.3127, 0.329]),
        ] {
            // SAFETY: the library returns a table entry that is never freed.
            let points = unsafe { *pl_raw_primaries_get(primaries) };
            assert_eq!(points[0], red, "primaries {primaries}");
            assert!((0..2).all(|axis| (points[3][axis] - white[axis]).abs() < 0.0001), "primaries {primaries}: {points:?}");
        }
    }

    #[test]
    fn transcribed_layouts_match_pinned_headers() {
        assert_eq!(size_of::<PlTexParams>(), 120);
        assert_eq!(offset_of!(PlTexParams, w), 0);
        assert_eq!(offset_of!(PlTexParams, h), 4);
        assert_eq!(offset_of!(PlTexParams, d), 8);
        assert_eq!(offset_of!(PlTexParams, format), 16);
        assert_eq!(offset_of!(PlTexParams, sampleable), 24);
        assert_eq!(offset_of!(PlTexParams, host_readable), 30);
        assert_eq!(offset_of!(PlTexParams, export_handle), 32);
        assert_eq!(offset_of!(PlTexParams, import_handle), 36);
        assert_eq!(offset_of!(PlTexParams, shared_mem), 40);
        assert_eq!(offset_of!(PlTexParams, initial_data), 96);
        assert_eq!(offset_of!(PlTexParams, user_data), 104);
        assert_eq!(offset_of!(PlTexParams, debug_tag), 112);

        assert_eq!(size_of::<PlSharedMem>(), 56);
        assert_eq!(offset_of!(PlSharedMem, size), 8);
        assert_eq!(offset_of!(PlSharedMem, drm_format_mod), 24);
        assert_eq!(offset_of!(PlSharedMem, plane), 48);

        assert_eq!(size_of::<PlTexTransferParams>(), 104);
        assert_eq!(offset_of!(PlTexTransferParams, tex), 0);
        assert_eq!(offset_of!(PlTexTransferParams, rc), 8);
        assert_eq!(offset_of!(PlTexTransferParams, ptr), 88);

        assert_eq!(size_of::<PlRect3d>(), 24);
        assert_eq!(align_of::<PlVulkanHead>(), align_of::<*mut c_void>());
        assert_eq!(offset_of!(PlVulkanHead, gpu), 0);

        #[cfg(target_os = "macos")]
        {
            assert_eq!(size_of::<PlMetalT>(), 24);
            assert_eq!(offset_of!(PlMetalT, gpu), 0);
            assert_eq!(offset_of!(PlMetalT, device), 8);
            assert_eq!(offset_of!(PlMetalT, queue), 16);
            assert_eq!(size_of::<PlMetalParams>(), 16);
            assert_eq!(offset_of!(PlMetalParams, device), 0);
            assert_eq!(offset_of!(PlMetalParams, queue), 8);
            assert_eq!(size_of::<PlMetalSwapchainParams>(), 8);
            assert_eq!(offset_of!(PlMetalSwapchainParams, layer), 0);
        }

        assert_eq!(PL_COLOR_SYSTEM_RGB, 12);
        assert_eq!(PL_COLOR_LEVELS_FULL, 2);
        assert_eq!(PL_COLOR_SYSTEM_BT_601, 1);
        assert_eq!(PL_COLOR_SYSTEM_BT_709, 2);
        assert_eq!(PL_COLOR_SYSTEM_BT_2020_NC, 4);
        assert_eq!(PL_COLOR_LEVELS_LIMITED, 1);
        assert_eq!(PL_COLOR_PRIM_BT_709, 3);
        assert_eq!(PL_COLOR_TRC_SRGB, 2);

        assert_eq!(size_of::<PlPlane>(), 48);
        assert_eq!(offset_of!(PlPlane, texture), 0);
        assert_eq!(offset_of!(PlPlane, components), 16);
        assert_eq!(offset_of!(PlPlane, component_mapping), 20);
        assert_eq!(offset_of!(PlPlane, shift_x), 36);

        assert_eq!(size_of::<PlColorRepr>(), 32);
        assert_eq!(size_of::<PlColorSpace>(), 156);
        assert_eq!(offset_of!(PlColorSpace, primaries), 0);
        assert_eq!(offset_of!(PlColorSpace, hdr), 8);

        assert_eq!(size_of::<PlVulkanParams>(), 128);
        assert_eq!(offset_of!(PlVulkanParams, instance), 0);
        assert_eq!(offset_of!(PlVulkanParams, get_proc_addr), 8);
        assert_eq!(offset_of!(PlVulkanParams, surface), 24);
        assert_eq!(offset_of!(PlVulkanParams, device), 32);

        assert_eq!(size_of::<PlVulkanSwapchainParams>(), 24);
        assert_eq!(offset_of!(PlVulkanSwapchainParams, surface), 0);
        assert_eq!(offset_of!(PlVulkanSwapchainParams, present_mode), 8);
        assert_eq!(offset_of!(PlVulkanSwapchainParams, swapchain_depth), 12);
        assert_eq!(offset_of!(PlVulkanSwapchainParams, allow_suboptimal), 16);
        assert_eq!(offset_of!(PlVulkanSwapchainParams, disable_10bit_sdr), 17);
        assert_eq!(offset_of!(PlVulkanSwapchainParams, alpha_bits), 18);
        assert_eq!(offset_of!(PlVulkanSwapchainParams, color_bits), 19);

        assert_eq!(size_of::<PlSwapchainFrame>(), 208);
        assert_eq!(offset_of!(PlSwapchainFrame, fbo), 0);
        assert_eq!(offset_of!(PlSwapchainFrame, flipped), 8);
        assert_eq!(offset_of!(PlSwapchainFrame, color_repr), 16);
        assert_eq!(offset_of!(PlSwapchainFrame, color_space), 48);

        assert_eq!(size_of::<VkApplicationInfo>(), 48);
        assert_eq!(offset_of!(VkApplicationInfo, api_version), 44);
        assert_eq!(size_of::<VkInstanceCreateInfo>(), 64);
        assert_eq!(offset_of!(VkInstanceCreateInfo, extensions), 56);
        assert_eq!(size_of::<VkWaylandSurfaceCreateInfoKHR>(), 40);
        assert_eq!(offset_of!(VkWaylandSurfaceCreateInfoKHR, surface), 32);

        #[cfg(target_os = "macos")]
        {
            assert_eq!(VK_STRUCTURE_TYPE_METAL_SURFACE_CREATE_INFO_EXT, 1000217000);
            assert_eq!(size_of::<VkMetalSurfaceCreateInfoEXT>(), 32);
            assert_eq!(offset_of!(VkMetalSurfaceCreateInfoEXT, s_type), 0);
            assert_eq!(offset_of!(VkMetalSurfaceCreateInfoEXT, next), 8);
            assert_eq!(offset_of!(VkMetalSurfaceCreateInfoEXT, flags), 16);
            assert_eq!(offset_of!(VkMetalSurfaceCreateInfoEXT, layer), 24);
        }

        assert_eq!(VK_SUCCESS, 0);
        assert_eq!(VK_STRUCTURE_TYPE_APPLICATION_INFO, 0);
        assert_eq!(VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, 1);
        assert_eq!(VK_STRUCTURE_TYPE_WAYLAND_SURFACE_CREATE_INFO_KHR, 1000006000);
        assert_eq!(VK_PRESENT_MODE_MAILBOX_KHR, 1);
        assert_eq!(VK_API_VERSION_1_2, 4202496);
        assert_eq!(size_of::<PlHdrMetadata>(), 148);
        assert_eq!(offset_of!(PlHdrMetadata, min_luma), 32);
        assert_eq!(offset_of!(PlHdrMetadata, max_cll), 40);
        assert_eq!(size_of::<PlIccProfile>(), 24);

        assert_eq!(size_of::<PlFrame>(), 744);
        assert_eq!(offset_of!(PlFrame, num_planes), 0);
        assert_eq!(offset_of!(PlFrame, planes), 8);
        assert_eq!(offset_of!(PlFrame, repr), 248);
        assert_eq!(offset_of!(PlFrame, color), 280);
        assert_eq!(offset_of!(PlFrame, icc), 440);
        assert_eq!(offset_of!(PlFrame, profile), 448);
        assert_eq!(offset_of!(PlFrame, lut), 472);
        assert_eq!(offset_of!(PlFrame, lut_type), 480);
        assert_eq!(offset_of!(PlFrame, crop), 484);
        assert_eq!(offset_of!(PlFrame, rotation), 500);
        assert_eq!(offset_of!(PlFrame, pixel_aspect_ratio), 504);
        assert_eq!(offset_of!(PlFrame, overlays), 512);
        assert_eq!(offset_of!(PlFrame, num_overlays), 520);
        assert_eq!(offset_of!(PlFrame, film_grain), 528);
        assert_eq!(offset_of!(PlFrame, user_data), 736);

        assert_eq!(PL_OVERLAY_NORMAL, 0);
        assert_eq!(PL_OVERLAY_COORDS_DST_FRAME, 3);

        assert_eq!(size_of::<PlOverlayPart>(), 48);
        assert_eq!(offset_of!(PlOverlayPart, src), 0);
        assert_eq!(offset_of!(PlOverlayPart, dst), 16);
        assert_eq!(offset_of!(PlOverlayPart, color), 32);

        assert_eq!(size_of::<PlOverlay>(), 224);
        assert_eq!(offset_of!(PlOverlay, tex), 0);
        assert_eq!(offset_of!(PlOverlay, mode), 8);
        assert_eq!(offset_of!(PlOverlay, coords), 12);
        assert_eq!(offset_of!(PlOverlay, repr), 16);
        assert_eq!(offset_of!(PlOverlay, color), 48);
        assert_eq!(offset_of!(PlOverlay, parts), 208);
        assert_eq!(offset_of!(PlOverlay, num_parts), 216);

        assert_eq!(size_of::<PlRenderParams>(), 288);

        assert_eq!(size_of::<PlVulkanParams>(), 128);
        assert_eq!(offset_of!(PlVulkanParams, instance), 0);
        assert_eq!(offset_of!(PlVulkanParams, device_uuid), 48);
        assert_eq!(offset_of!(PlVulkanParams, allow_software), 64);
        assert_eq!(offset_of!(PlVulkanParams, queue_count), 68);
        assert_eq!(offset_of!(PlVulkanParams, extra_queues), 76);
        assert_eq!(offset_of!(PlVulkanParams, features), 112);
        assert_eq!(offset_of!(PlVulkanParams, max_api_version), 124);
    }
}
