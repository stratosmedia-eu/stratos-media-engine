// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//
// VID-02b: prints the sizes and offsets of the x264 structs sme-x264-sys declares by hand, as Rust constants. build.rs
// compiles and runs it against the pinned x264.h (build 165); src/lib.rs asserts its declarations against them at
// compile time.
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <x264.h>

#define OFF(t, f, name) printf("pub const %s: usize = %zu;\n", name, offsetof(t, f))
#define SIZE(t, name) printf("pub const %s: usize = %zu;\n", name, sizeof(t))

int main(void)
{
    SIZE(x264_param_t, "PARAM_SIZE");
    OFF(x264_param_t, i_threads, "PARAM_THREADS");
    OFF(x264_param_t, i_width, "PARAM_WIDTH");
    OFF(x264_param_t, i_csp, "PARAM_CSP");
    OFF(x264_param_t, i_bitdepth, "PARAM_BITDEPTH");
    OFF(x264_param_t, i_level_idc, "PARAM_LEVEL_IDC");
    OFF(x264_param_t, vui.i_sar_height, "PARAM_VUI");
    OFF(x264_param_t, vui.i_chroma_loc, "PARAM_VUI_CHROMA_LOC");
    OFF(x264_param_t, i_frame_reference, "PARAM_FRAME_REFERENCE");
    OFF(x264_param_t, i_bframe, "PARAM_BFRAME");
    OFF(x264_param_t, i_bframe_pyramid, "PARAM_BFRAME_PYRAMID");
    OFF(x264_param_t, b_deblocking_filter, "PARAM_DEBLOCKING_FILTER");
    OFF(x264_param_t, psz_cqm_file, "PARAM_CQM_FILE");
    OFF(x264_param_t, pf_log, "PARAM_PF_LOG");
    OFF(x264_param_t, i_log_level, "PARAM_LOG_LEVEL");
    OFF(x264_param_t, analyse, "PARAM_ANALYSE");
    OFF(x264_param_t, analyse.b_ssim, "PARAM_ANALYSE_SSIM");
    OFF(x264_param_t, rc, "PARAM_RC");
    OFF(x264_param_t, rc.i_bitrate, "PARAM_RC_BITRATE");
    OFF(x264_param_t, rc.i_vbv_buffer_size, "PARAM_RC_VBV_BUFFER_SIZE");
    OFF(x264_param_t, rc.psz_zones, "PARAM_RC_ZONES");
    OFF(x264_param_t, crop_rect, "PARAM_CROP_RECT");
    OFF(x264_param_t, mastering_display.i_display_max, "PARAM_MASTERING_DISPLAY_MAX");
    OFF(x264_param_t, content_light_level, "PARAM_CLL");
    OFF(x264_param_t, b_repeat_headers, "PARAM_REPEAT_HEADERS");
    OFF(x264_param_t, b_annexb, "PARAM_ANNEXB");
    OFF(x264_param_t, i_fps_num, "PARAM_FPS_NUM");
    OFF(x264_param_t, i_timebase_den, "PARAM_TIMEBASE_DEN");
    OFF(x264_param_t, opencl_device_id, "PARAM_OPENCL_DEVICE_ID");
    OFF(x264_param_t, i_slice_count, "PARAM_SLICE_COUNT");
    OFF(x264_param_t, param_free, "PARAM_PARAM_FREE");
    OFF(x264_param_t, opaque, "PARAM_OPAQUE");
    SIZE(x264_picture_t, "PICTURE_SIZE");
    OFF(x264_picture_t, i_type, "PICTURE_TYPE");
    OFF(x264_picture_t, b_keyframe, "PICTURE_KEYFRAME");
    OFF(x264_picture_t, i_pts, "PICTURE_PTS");
    OFF(x264_picture_t, i_dts, "PICTURE_DTS");
    OFF(x264_picture_t, img, "PICTURE_IMG");
    OFF(x264_picture_t, prop, "PICTURE_PROP");
    SIZE(x264_image_t, "IMAGE_SIZE");
    OFF(x264_image_t, plane, "IMAGE_PLANE");
    SIZE(x264_nal_t, "NAL_SIZE");
    OFF(x264_nal_t, i_type, "NAL_TYPE");
    OFF(x264_nal_t, i_payload, "NAL_PAYLOAD_SIZE");
    OFF(x264_nal_t, p_payload, "NAL_PAYLOAD");
    SIZE(x264_level_t, "LEVEL_SIZE");
    OFF(x264_level_t, dpb, "LEVEL_DPB");
    printf("pub const X264_BUILD: u32 = %d;\n", X264_BUILD);
    printf("pub const X264_CSP_I420: i32 = %d;\n", X264_CSP_I420);
    return 0;
}
