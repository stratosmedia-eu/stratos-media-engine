// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (c) 2003-2025 x264 project
// Copyright (c) Stratos Contributors. Declarations transcribed by hand from x264.h at X264_BUILD 165, 2026-11-06.

//! libx264 (commit `0480cb05`, `X264_BUILD` 165; E-11 D1/D2) for the GPL build: hand-written declarations of the
//! structs and functions `sme` uses (D6), and leaf functions (D5) wrapped in owning handles: [`Param`] owns an
//! `x264_param_t` (and the strings x264 duplicates into it), [`Encoder`] owns an `x264_t`. The option mapping built on
//! top (FFmpeg's `libx264.c`) is in `sme-x264`, which forbids unsafe code.
//!
//! **Layouts.** `x264_param_t` has no accessor API, so it is declared whole, in the order of the header; its size and
//! the offsets of its parts are asserted at compile time against the real header (build.rs compiles `probe/layout.c`).
//! The struct stays private: [`Param`] reads and writes the few number fields FFmpeg's mapping sets directly (which
//! `x264_encoder_open` validates), everything else goes through `x264_param_parse`, and no pointer is ever handed to
//! x264 from safe code.
//!
//! x264 never sees hostile bytes: it encodes pictures the engine decoded (security.md).

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::mem::{offset_of, size_of};
use std::ptr::{self, NonNull};

mod layout {
    include!(concat!(env!("OUT_DIR"), "/layout.rs"));
}

/// `X264_BUILD` of the header these declarations were checked against.
pub const X264_BUILD: u32 = layout::X264_BUILD;
/// `X264_CSP_I420`: planar 4:2:0.
pub const X264_CSP_I420: c_int = layout::X264_CSP_I420;
/// `X264_TYPE_AUTO`: x264 chooses the frame type.
pub const X264_TYPE_AUTO: c_int = 0;
/// `X264_TYPE_IDR`.
pub const X264_TYPE_IDR: c_int = 1;
/// `X264_TYPE_I`.
pub const X264_TYPE_I: c_int = 2;
/// `X264_TYPE_P`.
pub const X264_TYPE_P: c_int = 3;
/// `X264_TYPE_BREF`: a B-frame other frames refer to.
pub const X264_TYPE_BREF: c_int = 4;
/// `X264_TYPE_B`.
pub const X264_TYPE_B: c_int = 5;
/// `X264_TYPE_KEYFRAME`: IDR or I, depending on `b_open_gop`.
pub const X264_TYPE_KEYFRAME: c_int = 6;
/// `NAL_SEI`.
pub const NAL_SEI: c_int = 6;
/// `NAL_SPS`.
pub const NAL_SPS: c_int = 7;
/// `NAL_PPS`.
pub const NAL_PPS: c_int = 8;
/// `X264_PARAM_BAD_NAME`, from `x264_param_parse`.
pub const X264_PARAM_BAD_NAME: c_int = -1;
/// `X264_PARAM_ALLOC_FAILED`, from `x264_param_parse`.
pub const X264_PARAM_ALLOC_FAILED: c_int = -3;
/// Returned by the methods here for an argument x264 cannot take (a NUL in a string, a short plane).
pub const ERR_ARGUMENT: c_int = -100;

#[repr(C)]
#[derive(Clone, Copy)]
struct Vui {
    i_sar_height: c_int,
    i_sar_width: c_int,
    i_overscan: c_int,
    i_vidformat: c_int,
    b_fullrange: c_int,
    i_colorprim: c_int,
    i_transfer: c_int,
    i_colmatrix: c_int,
    i_chroma_loc: c_int,
}

#[repr(C)]
struct Analyse {
    intra: c_uint,
    inter: c_uint,
    b_transform_8x8: c_int,
    i_weighted_pred: c_int,
    b_weighted_bipred: c_int,
    i_direct_mv_pred: c_int,
    i_chroma_qp_offset: c_int,
    i_me_method: c_int,
    i_me_range: c_int,
    i_mv_range: c_int,
    i_mv_range_thread: c_int,
    i_subpel_refine: c_int,
    b_chroma_me: c_int,
    b_mixed_references: c_int,
    i_trellis: c_int,
    b_fast_pskip: c_int,
    b_dct_decimate: c_int,
    i_noise_reduction: c_int,
    f_psy_rd: f32,
    f_psy_trellis: f32,
    b_psy: c_int,
    b_mb_info: c_int,
    b_mb_info_update: c_int,
    i_luma_deadzone: [c_int; 2],
    b_psnr: c_int,
    b_ssim: c_int,
}

#[repr(C)]
struct Rc {
    i_rc_method: c_int,
    i_qp_constant: c_int,
    i_qp_min: c_int,
    i_qp_max: c_int,
    i_qp_step: c_int,
    i_bitrate: c_int,
    f_rf_constant: f32,
    f_rf_constant_max: f32,
    f_rate_tolerance: f32,
    i_vbv_max_bitrate: c_int,
    i_vbv_buffer_size: c_int,
    f_vbv_buffer_init: f32,
    f_ip_factor: f32,
    f_pb_factor: f32,
    b_filler: c_int,
    i_aq_mode: c_int,
    f_aq_strength: f32,
    b_mb_tree: c_int,
    i_lookahead: c_int,
    b_stat_write: c_int,
    psz_stat_out: *mut c_char,
    b_stat_read: c_int,
    psz_stat_in: *mut c_char,
    f_qcompress: f32,
    f_qblur: f32,
    f_complexity_blur: f32,
    zones: *mut c_void,
    i_zones: c_int,
    psz_zones: *mut c_char,
}

#[repr(C)]
struct CropRect {
    i_left: c_int,
    i_top: c_int,
    i_right: c_int,
    i_bottom: c_int,
}

#[repr(C)]
struct MasteringDisplay {
    b_mastering_display: c_int,
    i_green_x: c_int,
    i_green_y: c_int,
    i_blue_x: c_int,
    i_blue_y: c_int,
    i_red_x: c_int,
    i_red_y: c_int,
    i_white_x: c_int,
    i_white_y: c_int,
    i_display_max: i64,
    i_display_min: i64,
}

#[repr(C)]
struct ContentLightLevel {
    b_cll: c_int,
    i_max_cll: c_int,
    i_max_fall: c_int,
}

/// `x264_param_t` (build 165), whole.
#[repr(C)]
struct RawParam {
    cpu: u32,
    i_threads: c_int,
    i_lookahead_threads: c_int,
    b_sliced_threads: c_int,
    b_deterministic: c_int,
    b_cpu_independent: c_int,
    i_sync_lookahead: c_int,
    i_width: c_int,
    i_height: c_int,
    i_csp: c_int,
    i_bitdepth: c_int,
    i_level_idc: c_int,
    i_frame_total: c_int,
    i_nal_hrd: c_int,
    vui: Vui,
    i_frame_reference: c_int,
    i_dpb_size: c_int,
    i_keyint_max: c_int,
    i_keyint_min: c_int,
    i_scenecut_threshold: c_int,
    b_intra_refresh: c_int,
    i_bframe: c_int,
    i_bframe_adaptive: c_int,
    i_bframe_bias: c_int,
    i_bframe_pyramid: c_int,
    b_open_gop: c_int,
    b_bluray_compat: c_int,
    i_avcintra_class: c_int,
    i_avcintra_flavor: c_int,
    b_deblocking_filter: c_int,
    i_deblocking_filter_alphac0: c_int,
    i_deblocking_filter_beta: c_int,
    b_cabac: c_int,
    i_cabac_init_idc: c_int,
    b_interlaced: c_int,
    b_constrained_intra: c_int,
    i_cqm_preset: c_int,
    psz_cqm_file: *mut c_char,
    cqm_4iy: [u8; 16],
    cqm_4py: [u8; 16],
    cqm_4ic: [u8; 16],
    cqm_4pc: [u8; 16],
    cqm_8iy: [u8; 64],
    cqm_8py: [u8; 64],
    cqm_8ic: [u8; 64],
    cqm_8pc: [u8; 64],
    pf_log: *mut c_void,
    p_log_private: *mut c_void,
    i_log_level: c_int,
    b_full_recon: c_int,
    psz_dump_yuv: *mut c_char,
    analyse: Analyse,
    rc: Rc,
    crop_rect: CropRect,
    i_frame_packing: c_int,
    mastering_display: MasteringDisplay,
    content_light_level: ContentLightLevel,
    i_alternative_transfer: c_int,
    b_aud: c_int,
    b_repeat_headers: c_int,
    b_annexb: c_int,
    i_sps_id: c_int,
    b_vfr_input: c_int,
    b_pulldown: c_int,
    i_fps_num: u32,
    i_fps_den: u32,
    i_timebase_num: u32,
    i_timebase_den: u32,
    b_tff: c_int,
    b_pic_struct: c_int,
    b_fake_interlaced: c_int,
    b_stitchable: c_int,
    b_opencl: c_int,
    i_opencl_device: c_int,
    opencl_device_id: *mut c_void,
    psz_clbin_file: *mut c_char,
    i_slice_max_size: c_int,
    i_slice_max_mbs: c_int,
    i_slice_min_mbs: c_int,
    i_slice_count: c_int,
    i_slice_count_max: c_int,
    param_free: *mut c_void,
    nalu_process: *mut c_void,
    opaque: *mut c_void,
}

/// `x264_image_t`.
#[repr(C)]
struct RawImage {
    i_csp: c_int,
    i_plane: c_int,
    i_stride: [c_int; 4],
    plane: [*mut u8; 4],
}

/// `x264_picture_t`: the fields `sme` uses, then the rest (`prop`, `hrd_timing`, `extra_sei`, `opaque`) as bytes that
/// only `x264_picture_init` and x264 touch.
#[repr(C)]
struct RawPicture {
    i_type: c_int,
    i_qpplus1: c_int,
    i_pic_struct: c_int,
    b_keyframe: c_int,
    i_pts: i64,
    i_dts: i64,
    param: *mut RawParam,
    img: RawImage,
    rest: [u64; (layout::PICTURE_SIZE - layout::PICTURE_PROP) / 8],
}

/// `x264_nal_t`.
#[repr(C)]
struct RawNal {
    i_ref_idc: c_int,
    i_type: c_int,
    b_long_startcode: c_int,
    i_first_mb: c_int,
    i_last_mb: c_int,
    i_payload: c_int,
    p_payload: *mut u8,
    i_padding: c_int,
}

/// `x264_level_t`.
#[repr(C)]
struct RawLevel {
    level_idc: u8,
    mbps: i32,
    frame_size: i32,
    dpb: i32,
    bitrate: i32,
    cpb: i32,
    mv_range: u16,
    mvs_per_2mb: u8,
    slice_rate: u8,
    mincr: u8,
    bipred8x8: u8,
    direct8x8: u8,
    frame_only: u8,
}

/// `x264_t` is only passed around by pointer.
#[repr(C)]
struct RawEncoder {
    _opaque: [u8; 0],
}

const _: () = {
    assert!(size_of::<RawParam>() == layout::PARAM_SIZE);
    assert!(offset_of!(RawParam, i_threads) == layout::PARAM_THREADS);
    assert!(offset_of!(RawParam, i_width) == layout::PARAM_WIDTH);
    assert!(offset_of!(RawParam, i_csp) == layout::PARAM_CSP);
    assert!(offset_of!(RawParam, i_bitdepth) == layout::PARAM_BITDEPTH);
    assert!(offset_of!(RawParam, i_level_idc) == layout::PARAM_LEVEL_IDC);
    assert!(offset_of!(RawParam, vui) == layout::PARAM_VUI);
    assert!(offset_of!(RawParam, vui) + offset_of!(Vui, i_chroma_loc) == layout::PARAM_VUI_CHROMA_LOC);
    assert!(offset_of!(RawParam, i_frame_reference) == layout::PARAM_FRAME_REFERENCE);
    assert!(offset_of!(RawParam, i_bframe) == layout::PARAM_BFRAME);
    assert!(offset_of!(RawParam, i_bframe_pyramid) == layout::PARAM_BFRAME_PYRAMID);
    assert!(offset_of!(RawParam, b_deblocking_filter) == layout::PARAM_DEBLOCKING_FILTER);
    assert!(offset_of!(RawParam, psz_cqm_file) == layout::PARAM_CQM_FILE);
    assert!(offset_of!(RawParam, pf_log) == layout::PARAM_PF_LOG);
    assert!(offset_of!(RawParam, i_log_level) == layout::PARAM_LOG_LEVEL);
    assert!(offset_of!(RawParam, analyse) == layout::PARAM_ANALYSE);
    assert!(offset_of!(RawParam, analyse) + offset_of!(Analyse, b_ssim) == layout::PARAM_ANALYSE_SSIM);
    assert!(offset_of!(RawParam, rc) == layout::PARAM_RC);
    assert!(offset_of!(RawParam, rc) + offset_of!(Rc, i_bitrate) == layout::PARAM_RC_BITRATE);
    assert!(offset_of!(RawParam, rc) + offset_of!(Rc, i_vbv_buffer_size) == layout::PARAM_RC_VBV_BUFFER_SIZE);
    assert!(offset_of!(RawParam, rc) + offset_of!(Rc, psz_zones) == layout::PARAM_RC_ZONES);
    assert!(offset_of!(RawParam, crop_rect) == layout::PARAM_CROP_RECT);
    assert!(
        offset_of!(RawParam, mastering_display) + offset_of!(MasteringDisplay, i_display_max)
            == layout::PARAM_MASTERING_DISPLAY_MAX
    );
    assert!(offset_of!(RawParam, content_light_level) == layout::PARAM_CLL);
    assert!(offset_of!(RawParam, b_repeat_headers) == layout::PARAM_REPEAT_HEADERS);
    assert!(offset_of!(RawParam, b_annexb) == layout::PARAM_ANNEXB);
    assert!(offset_of!(RawParam, i_fps_num) == layout::PARAM_FPS_NUM);
    assert!(offset_of!(RawParam, i_timebase_den) == layout::PARAM_TIMEBASE_DEN);
    assert!(offset_of!(RawParam, opencl_device_id) == layout::PARAM_OPENCL_DEVICE_ID);
    assert!(offset_of!(RawParam, i_slice_count) == layout::PARAM_SLICE_COUNT);
    assert!(offset_of!(RawParam, param_free) == layout::PARAM_PARAM_FREE);
    assert!(offset_of!(RawParam, opaque) == layout::PARAM_OPAQUE);
    assert!(size_of::<RawPicture>() == layout::PICTURE_SIZE);
    assert!(offset_of!(RawPicture, i_type) == layout::PICTURE_TYPE);
    assert!(offset_of!(RawPicture, b_keyframe) == layout::PICTURE_KEYFRAME);
    assert!(offset_of!(RawPicture, i_pts) == layout::PICTURE_PTS);
    assert!(offset_of!(RawPicture, i_dts) == layout::PICTURE_DTS);
    assert!(offset_of!(RawPicture, img) == layout::PICTURE_IMG);
    assert!(offset_of!(RawPicture, rest) == layout::PICTURE_PROP);
    assert!(size_of::<RawImage>() == layout::IMAGE_SIZE);
    assert!(offset_of!(RawImage, plane) == layout::IMAGE_PLANE);
    assert!(size_of::<RawNal>() == layout::NAL_SIZE);
    assert!(offset_of!(RawNal, i_type) == layout::NAL_TYPE);
    assert!(offset_of!(RawNal, i_payload) == layout::NAL_PAYLOAD_SIZE);
    assert!(offset_of!(RawNal, p_payload) == layout::NAL_PAYLOAD);
    assert!(size_of::<RawLevel>() == layout::LEVEL_SIZE);
    assert!(offset_of!(RawLevel, dpb) == layout::LEVEL_DPB);
};

unsafe extern "C" {
    static x264_levels: [RawLevel; 0];
    fn x264_param_default(param: *mut RawParam);
    fn x264_param_default_preset(param: *mut RawParam, preset: *const c_char, tune: *const c_char) -> c_int;
    fn x264_param_parse(param: *mut RawParam, name: *const c_char, value: *const c_char) -> c_int;
    fn x264_param_apply_fastfirstpass(param: *mut RawParam);
    fn x264_param_apply_profile(param: *mut RawParam, profile: *const c_char) -> c_int;
    fn x264_param_cleanup(param: *mut RawParam);
    fn x264_picture_init(pic: *mut RawPicture);
    fn x264_encoder_open_165(param: *mut RawParam) -> *mut RawEncoder;
    fn x264_encoder_headers(enc: *mut RawEncoder, nals: *mut *mut RawNal, count: *mut c_int) -> c_int;
    fn x264_encoder_encode(
        enc: *mut RawEncoder,
        nals: *mut *mut RawNal,
        count: *mut c_int,
        pic_in: *mut RawPicture,
        pic_out: *mut RawPicture,
    ) -> c_int;
    fn x264_encoder_delayed_frames(enc: *mut RawEncoder) -> c_int;
    fn x264_encoder_maximum_delayed_frames(enc: *mut RawEncoder) -> c_int;
    fn x264_encoder_close(enc: *mut RawEncoder);
}

/// The `dpb` (in macroblocks) of `x264_levels[]`'s entry for `level_idc`, as `libx264.c` looks it up; `None` when the
/// table has no such level.
pub fn level_dpb(level_idc: c_int) -> Option<i32> {
    // The table ends with an entry whose level_idc is 0; it has about twenty entries, a bound keeps the walk finite.
    const MAX_LEVELS: usize = 64;
    // Taking the address of the extern static reads nothing; x264.h declares it a constant array terminated by an entry
    // whose `level_idc` is 0, valid for the program's life.
    let base = (&raw const x264_levels).cast::<RawLevel>();
    for i in 0..MAX_LEVELS {
        // SAFETY: entries before the terminator are in bounds, and the walk stops at the terminator; `i` never passes
        // it because the loop returns there.
        let entry = unsafe { &*base.add(i) };
        if entry.level_idc == 0 {
            return None;
        }
        if c_int::from(entry.level_idc) == level_idc {
            return Some(entry.dpb);
        }
    }
    None
}

/// An `x264_param_t`, cleaned up (`x264_param_cleanup`) on drop.
pub struct Param {
    raw: Box<RawParam>,
}

/// The number fields of an `x264_param_t` that FFmpeg's mapping reads back or sets directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParamFields {
    /// `i_width`.
    pub width: c_int,
    /// `i_height`.
    pub height: c_int,
    /// `i_csp`.
    pub csp: c_int,
    /// `i_bitdepth`.
    pub bitdepth: c_int,
    /// `i_level_idc`.
    pub level_idc: c_int,
    /// `i_frame_reference`.
    pub frame_reference: c_int,
    /// `i_bframe`.
    pub bframe: c_int,
    /// `i_bframe_pyramid`.
    pub bframe_pyramid: c_int,
    /// `vui.i_sar_width`, `vui.i_sar_height`.
    pub sar: (c_int, c_int),
    /// `vui.b_fullrange`.
    pub fullrange: c_int,
    /// `vui.i_colorprim`.
    pub colorprim: c_int,
    /// `vui.i_transfer`.
    pub transfer: c_int,
    /// `vui.i_colmatrix`.
    pub colmatrix: c_int,
    /// `vui.i_chroma_loc`.
    pub chroma_loc: c_int,
    /// `i_timebase_num`, `i_timebase_den`.
    pub timebase: (u32, u32),
    /// `i_fps_num`, `i_fps_den`.
    pub fps: (u32, u32),
    /// `rc.i_bitrate` (kbit/s).
    pub rc_bitrate: c_int,
    /// `rc.i_vbv_max_bitrate` (kbit/s).
    pub vbv_max_bitrate: c_int,
    /// `rc.i_vbv_buffer_size` (kbit).
    pub vbv_buffer_size: c_int,
    /// `b_annexb`.
    pub annexb: c_int,
}

impl Param {
    /// A zeroed `x264_param_t` filled by `x264_param_default`.
    pub fn new() -> Self {
        // SAFETY: an all-zero RawParam is a valid value (integers, floats and null pointers).
        let mut raw: Box<RawParam> = Box::new(unsafe { std::mem::zeroed() });
        // SAFETY: `raw` is a valid, exclusively owned x264_param_t of the header's size.
        unsafe { x264_param_default(&raw mut *raw) };
        Self { raw }
    }

    /// `x264_param_default_preset` (which starts again from `x264_param_default`).
    pub fn default_preset(&mut self, preset: Option<&CStr>, tune: Option<&CStr>) -> c_int {
        let (p, t) = (
            preset.map_or(ptr::null(), CStr::as_ptr),
            tune.map_or(ptr::null(), CStr::as_ptr),
        );
        // SAFETY: a valid param we own; the strings are NUL-terminated (or null, which x264 accepts) and only read.
        // Strings the param held are not freed by the reset, but none is set before this call in sme's use.
        unsafe { x264_param_default_preset(&raw mut *self.raw, p, t) }
    }

    /// `x264_param_parse(name, value)`: 0, [`X264_PARAM_BAD_NAME`], `X264_PARAM_BAD_VALUE` or
    /// [`X264_PARAM_ALLOC_FAILED`].
    pub fn parse(&mut self, name: &CStr, value: &CStr) -> c_int {
        // SAFETY: a valid param we own; both strings are NUL-terminated and only read (x264 duplicates what it keeps,
        // freed by `x264_param_cleanup` in Drop).
        unsafe { x264_param_parse(&raw mut *self.raw, name.as_ptr(), value.as_ptr()) }
    }

    /// `x264_param_apply_fastfirstpass`.
    pub fn apply_fastfirstpass(&mut self) {
        // SAFETY: a valid param we own.
        unsafe { x264_param_apply_fastfirstpass(&raw mut *self.raw) }
    }

    /// `x264_param_apply_profile`.
    pub fn apply_profile(&mut self, profile: &CStr) -> c_int {
        // SAFETY: a valid param we own; the string is NUL-terminated and only read.
        unsafe { x264_param_apply_profile(&raw mut *self.raw, profile.as_ptr()) }
    }

    /// The number fields.
    pub fn fields(&self) -> ParamFields {
        let r = &*self.raw;
        ParamFields {
            width: r.i_width,
            height: r.i_height,
            csp: r.i_csp,
            bitdepth: r.i_bitdepth,
            level_idc: r.i_level_idc,
            frame_reference: r.i_frame_reference,
            bframe: r.i_bframe,
            bframe_pyramid: r.i_bframe_pyramid,
            sar: (r.vui.i_sar_width, r.vui.i_sar_height),
            fullrange: r.vui.b_fullrange,
            colorprim: r.vui.i_colorprim,
            transfer: r.vui.i_transfer,
            colmatrix: r.vui.i_colmatrix,
            chroma_loc: r.vui.i_chroma_loc,
            timebase: (r.i_timebase_num, r.i_timebase_den),
            fps: (r.i_fps_num, r.i_fps_den),
            rc_bitrate: r.rc.i_bitrate,
            vbv_max_bitrate: r.rc.i_vbv_max_bitrate,
            vbv_buffer_size: r.rc.i_vbv_buffer_size,
            annexb: r.b_annexb,
        }
    }

    /// Sets the number fields `libx264.c` assigns directly (everything in [`ParamFields`] but the read-only rate
    /// figures and `b_annexb`, which only `x264_param_parse` changes).
    pub fn set_fields(&mut self, f: &ParamFields) {
        let r = &mut *self.raw;
        r.i_width = f.width;
        r.i_height = f.height;
        r.i_csp = f.csp;
        r.i_bitdepth = f.bitdepth;
        r.i_level_idc = f.level_idc;
        r.i_frame_reference = f.frame_reference;
        r.i_bframe = f.bframe;
        r.i_bframe_pyramid = f.bframe_pyramid;
        r.vui.i_sar_width = f.sar.0;
        r.vui.i_sar_height = f.sar.1;
        r.vui.b_fullrange = f.fullrange;
        r.vui.i_colorprim = f.colorprim;
        r.vui.i_transfer = f.transfer;
        r.vui.i_colmatrix = f.colmatrix;
        r.vui.i_chroma_loc = f.chroma_loc;
        r.i_timebase_num = f.timebase.0;
        r.i_timebase_den = f.timebase.1;
        r.i_fps_num = f.fps.0;
        r.i_fps_den = f.fps.1;
    }

    /// Sets `i_log_level` (x264's own logger writes to stderr; `-1` is silent).
    pub fn set_log_level(&mut self, level: c_int) {
        self.raw.i_log_level = level;
    }
}

impl Default for Param {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Param {
    fn drop(&mut self) {
        // SAFETY: frees the strings x264 duplicated into the param (it calls `param_free`, set by x264 itself, or
        // nothing); the param is not used afterwards.
        unsafe { x264_param_cleanup(&raw mut *self.raw) }
    }
}

/// One NAL unit copied out of x264.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nal {
    /// `i_type` (`NAL_SPS`, `NAL_PPS`, `NAL_SEI`, slices ...).
    pub kind: c_int,
    /// The payload with its start code (`b_annexb`, x264's default) or length prefix.
    pub bytes: Vec<u8>,
}

/// A picture handed to x264: 8-bit planar 4:2:0, borrowed for the call only (x264 copies it).
#[derive(Debug, Clone, Copy)]
pub struct PictureIn<'a> {
    /// Y, U and V.
    pub planes: [&'a [u8]; 3],
    /// Bytes from one row to the next in each plane.
    pub strides: [usize; 3],
    /// `i_pts`.
    pub pts: i64,
    /// `i_type` (`X264_TYPE_AUTO`, `X264_TYPE_KEYFRAME`, ...).
    pub kind: c_int,
}

/// What `x264_encoder_encode` returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    /// The NAL units of one frame, in order (empty while x264 holds frames back).
    pub nals: Vec<Nal>,
    /// `pic_out`'s `i_pts`, `i_dts`, `b_keyframe` and `i_type`; meaningful only when `nals` is not empty.
    pub pts: i64,
    /// Decode time.
    pub dts: i64,
    /// A random access point.
    pub keyframe: bool,
    /// The coded frame type.
    pub kind: c_int,
}

/// An open x264 encoder, closed on drop.
pub struct Encoder {
    ptr: NonNull<RawEncoder>,
    width: usize,
    height: usize,
}

impl Encoder {
    /// `x264_encoder_open` (x264 copies the parameters and validates them); `None` when x264 refuses them. Only 8-bit
    /// `X264_CSP_I420` is opened: [`encode`](Self::encode) checks plane sizes for that layout.
    pub fn open(param: &mut Param) -> Option<Self> {
        let f = param.fields();
        if f.csp != X264_CSP_I420 || f.bitdepth != 8 {
            return None;
        }
        let width = usize::try_from(f.width).ok().filter(|&w| w > 0)?;
        let height = usize::try_from(f.height).ok().filter(|&h| h > 0)?;
        // SAFETY: a valid param we own; x264 copies what it needs and keeps no pointer to it.
        let ptr = NonNull::new(unsafe { x264_encoder_open_165(&raw mut *param.raw) })?;
        Some(Self { ptr, width, height })
    }

    /// `x264_encoder_headers`: SPS, PPS and the SEI with x264's version and options, copied out.
    pub fn headers(&mut self) -> Result<Vec<Nal>, c_int> {
        let mut nals: *mut RawNal = ptr::null_mut();
        let mut count: c_int = 0;
        // SAFETY: an open encoder we own exclusively; x264 writes an array pointer and its length.
        let status = unsafe { x264_encoder_headers(self.ptr.as_ptr(), &raw mut nals, &raw mut count) };
        if status < 0 {
            return Err(status);
        }
        copy_nals(nals, count)
    }

    /// `x264_encoder_encode` with `input` (or `None` to drain delayed frames); the NAL units are copied out before the
    /// next call can reuse x264's buffer.
    pub fn encode(&mut self, input: Option<&PictureIn<'_>>) -> Result<Encoded, c_int> {
        // SAFETY: an all-zero RawPicture is a valid value; `x264_picture_init` then sets x264's defaults.
        let mut pic_in: RawPicture = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        let mut pic_out: RawPicture = unsafe { std::mem::zeroed() };
        // SAFETY: both point to owned, writable pictures of the header's size.
        unsafe {
            x264_picture_init(&raw mut pic_in);
            x264_picture_init(&raw mut pic_out);
        }
        let with_input = if let Some(input) = input {
            self.check_planes(input)?;
            pic_in.img.i_csp = X264_CSP_I420;
            pic_in.img.i_plane = 3;
            for (i, (plane, stride)) in input.planes.iter().zip(input.strides).enumerate() {
                pic_in.img.plane[i] = plane.as_ptr().cast_mut();
                pic_in.img.i_stride[i] = c_int::try_from(stride).map_err(|_| ERR_ARGUMENT)?;
            }
            pic_in.i_pts = input.pts;
            pic_in.i_type = input.kind;
            true
        } else {
            false
        };
        let mut nals: *mut RawNal = ptr::null_mut();
        let mut count: c_int = 0;
        let pic_in_ptr = if with_input { &raw mut pic_in } else { ptr::null_mut() };
        // SAFETY: an open encoder we own exclusively. The input planes were checked to cover `height` rows of `width`
        // (chroma: half, rounded up) bytes at their strides, they are only read, and x264 copies the picture into its
        // own frame before returning (it keeps no pointer into them). `pic_out` is owned and writable.
        let status = unsafe {
            x264_encoder_encode(
                self.ptr.as_ptr(),
                &raw mut nals,
                &raw mut count,
                pic_in_ptr,
                &raw mut pic_out,
            )
        };
        if status < 0 {
            return Err(status);
        }
        Ok(Encoded {
            nals: copy_nals(nals, count)?,
            pts: pic_out.i_pts,
            dts: pic_out.i_dts,
            keyframe: pic_out.b_keyframe != 0,
            kind: pic_out.i_type,
        })
    }

    /// `x264_encoder_delayed_frames`: frames x264 still holds.
    pub fn delayed_frames(&mut self) -> c_int {
        // SAFETY: an open encoder we own exclusively.
        unsafe { x264_encoder_delayed_frames(self.ptr.as_ptr()) }
    }

    /// `x264_encoder_maximum_delayed_frames`.
    pub fn maximum_delayed_frames(&mut self) -> c_int {
        // SAFETY: an open encoder we own exclusively.
        unsafe { x264_encoder_maximum_delayed_frames(self.ptr.as_ptr()) }
    }

    fn check_planes(&self, input: &PictureIn<'_>) -> Result<(), c_int> {
        let sizes = [
            (self.width, self.height),
            (self.width.div_ceil(2), self.height.div_ceil(2)),
            (self.width.div_ceil(2), self.height.div_ceil(2)),
        ];
        for ((plane, stride), (row_bytes, rows)) in input.planes.iter().zip(input.strides).zip(sizes) {
            let need = stride
                .checked_mul(rows - 1)
                .and_then(|n| n.checked_add(row_bytes))
                .ok_or(ERR_ARGUMENT)?;
            if stride < row_bytes || plane.len() < need {
                return Err(ERR_ARGUMENT);
            }
        }
        Ok(())
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: the encoder is ours and closed exactly once.
        unsafe { x264_encoder_close(self.ptr.as_ptr()) }
    }
}

/// Copies `count` NAL units from x264's array (valid until the next call on the encoder).
fn copy_nals(nals: *mut RawNal, count: c_int) -> Result<Vec<Nal>, c_int> {
    let count = usize::try_from(count).map_err(|_| ERR_ARGUMENT)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    if nals.is_null() {
        return Err(ERR_ARGUMENT);
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        // SAFETY: x264 returned an array of `count` NAL descriptors at `nals`, valid until the next encoder call;
        // `i < count`.
        let nal = unsafe { &*nals.add(i) };
        let len = usize::try_from(nal.i_payload).map_err(|_| ERR_ARGUMENT)?;
        if nal.p_payload.is_null() && len > 0 {
            return Err(ERR_ARGUMENT);
        }
        let bytes = if len == 0 {
            Vec::new()
        } else {
            // SAFETY: x264 guarantees `i_payload` bytes at `p_payload` until the next encoder call; copied now.
            unsafe { std::slice::from_raw_parts(nal.p_payload, len) }.to_vec()
        };
        out.push(Nal {
            kind: nal.i_type,
            bytes,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_table_has_level_4_1() {
        // x264's table: level 4.1 allows a DPB of 32768 macroblocks (H.264 Table A-1).
        assert_eq!(level_dpb(41), Some(32768));
        assert_eq!(level_dpb(7), None);
    }

    fn small_param() -> Param {
        let mut p = Param::new();
        assert_eq!(p.default_preset(Some(c"veryfast"), None), 0);
        p.set_log_level(-1);
        let mut f = p.fields();
        f.width = 64;
        f.height = 48;
        f.csp = X264_CSP_I420;
        f.bitdepth = 8;
        f.timebase = (1, 25);
        f.fps = (25, 1);
        p.set_fields(&f);
        assert_eq!(p.parse(c"threads", c"1"), 0);
        p
    }

    #[test]
    fn parse_reports_bad_names() {
        let mut p = Param::new();
        assert_eq!(p.parse(c"no-such-option", c"1"), X264_PARAM_BAD_NAME);
        assert_eq!(p.parse(c"crf", c"23"), 0);
    }

    #[test]
    fn encoder_round_trip_gives_headers_and_frames() {
        let mut p = small_param();
        let mut enc = Encoder::open(&mut p).expect("open");
        let headers = enc.headers().expect("headers");
        let kinds: Vec<c_int> = headers.iter().map(|n| n.kind).collect();
        assert_eq!(kinds, [NAL_SPS, NAL_PPS, NAL_SEI]);
        let (y, c) = (vec![128u8; 64 * 48], vec![128u8; 32 * 24]);
        let mut frames = 0;
        for pts in 0..5 {
            let pic = PictureIn {
                planes: [&y, &c, &c],
                strides: [64, 32, 32],
                pts,
                kind: X264_TYPE_AUTO,
            };
            frames += usize::from(!enc.encode(Some(&pic)).expect("encode").nals.is_empty());
        }
        while enc.delayed_frames() > 0 {
            frames += usize::from(!enc.encode(None).expect("drain").nals.is_empty());
        }
        assert_eq!(frames, 5);
    }

    #[test]
    fn short_planes_are_refused() {
        let mut p = small_param();
        let mut enc = Encoder::open(&mut p).expect("open");
        let (y, c) = (vec![0u8; 64 * 47], vec![0u8; 32 * 24]);
        let pic = PictureIn {
            planes: [&y, &c, &c],
            strides: [64, 32, 32],
            pts: 0,
            kind: X264_TYPE_AUTO,
        };
        assert_eq!(enc.encode(Some(&pic)), Err(ERR_ARGUMENT));
    }
}
