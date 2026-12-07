// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//
// VID-02b: prints the offsets of the libavcodec/libavutil struct fields sme-avcodec-sys declares by hand, as Rust
// constants. build.rs compiles and runs it against the pinned headers; src/lib.rs asserts its declarations against
// them at compile time, so a header that does not match the declarations fails the build instead of reading the
// wrong bytes.
#include <stddef.h>
#include <stdio.h>
#include <libavcodec/avcodec.h>
#include <libavcodec/packet.h>
#include <libavutil/frame.h>

#define OFF(t, f, name) printf("pub const %s: usize = %zu;\n", name, offsetof(t, f))

int main(void)
{
    OFF(AVFrame, data, "FRAME_DATA");
    OFF(AVFrame, linesize, "FRAME_LINESIZE");
    OFF(AVFrame, width, "FRAME_WIDTH");
    OFF(AVFrame, height, "FRAME_HEIGHT");
    OFF(AVFrame, format, "FRAME_FORMAT");
    OFF(AVFrame, sample_aspect_ratio, "FRAME_SAR");
    OFF(AVFrame, pts, "FRAME_PTS");
    OFF(AVFrame, flags, "FRAME_FLAGS");
    OFF(AVFrame, color_range, "FRAME_COLOR_RANGE");
    OFF(AVFrame, color_primaries, "FRAME_COLOR_PRIMARIES");
    OFF(AVFrame, color_trc, "FRAME_COLOR_TRC");
    OFF(AVFrame, colorspace, "FRAME_COLORSPACE");
    OFF(AVFrame, chroma_location, "FRAME_CHROMA_LOCATION");
    OFF(AVFrame, best_effort_timestamp, "FRAME_BEST_EFFORT_TIMESTAMP");
    OFF(AVFrame, duration, "FRAME_DURATION");
    OFF(AVPacket, pts, "PACKET_PTS");
    OFF(AVPacket, dts, "PACKET_DTS");
    OFF(AVPacket, data, "PACKET_DATA");
    OFF(AVPacket, size, "PACKET_SIZE");
    OFF(AVPacket, flags, "PACKET_FLAGS");
    OFF(AVPacket, duration, "PACKET_DURATION");
    OFF(AVCodecContext, extradata, "CONTEXT_EXTRADATA");
    OFF(AVCodecContext, extradata_size, "CONTEXT_EXTRADATA_SIZE");
    printf("pub const LIBAVCODEC_VERSION_INT: u32 = %u;\n", (unsigned)LIBAVCODEC_VERSION_INT);
    printf("pub const AV_INPUT_BUFFER_PADDING_SIZE: usize = %d;\n", AV_INPUT_BUFFER_PADDING_SIZE);
    printf("pub const AV_CODEC_ID_H264: i32 = %d;\n", (int)AV_CODEC_ID_H264);
    printf("pub const AV_FRAME_DATA_A53_CC: i32 = %d;\n", (int)AV_FRAME_DATA_A53_CC);
    printf("pub const AV_FRAME_DATA_MASTERING_DISPLAY_METADATA: i32 = %d;\n", (int)AV_FRAME_DATA_MASTERING_DISPLAY_METADATA);
    printf("pub const AV_FRAME_DATA_CONTENT_LIGHT_LEVEL: i32 = %d;\n", (int)AV_FRAME_DATA_CONTENT_LIGHT_LEVEL);
    printf("pub const AV_FRAME_DATA_DOVI_METADATA: i32 = %d;\n", (int)AV_FRAME_DATA_DOVI_METADATA);
    printf("pub const AV_FRAME_DATA_DYNAMIC_HDR_PLUS: i32 = %d;\n", (int)AV_FRAME_DATA_DYNAMIC_HDR_PLUS);
    printf("pub const AV_FRAME_DATA_ICC_PROFILE: i32 = %d;\n", (int)AV_FRAME_DATA_ICC_PROFILE);
    printf("pub const AV_FRAME_DATA_SPHERICAL: i32 = %d;\n", (int)AV_FRAME_DATA_SPHERICAL);
    printf("pub const AV_FRAME_DATA_STEREO3D: i32 = %d;\n", (int)AV_FRAME_DATA_STEREO3D);
    printf("pub const AV_FRAME_DATA_DISPLAYMATRIX: i32 = %d;\n", (int)AV_FRAME_DATA_DISPLAYMATRIX);
    printf("pub const AV_FRAME_DATA_AMBIENT_VIEWING_ENVIRONMENT: i32 = %d;\n", (int)AV_FRAME_DATA_AMBIENT_VIEWING_ENVIRONMENT);
    printf("pub const AV_FRAME_DATA_LCEVC: i32 = %d;\n", (int)AV_FRAME_DATA_LCEVC);
    printf("pub const AV_PIX_FMT_YUV420P: i32 = %d;\n", (int)AV_PIX_FMT_YUV420P);
    printf("pub const AVERROR_EOF: i32 = %d;\n", AVERROR_EOF);
    printf("pub const AVERROR_EAGAIN: i32 = %d;\n", AVERROR(EAGAIN));
    printf("pub const AV_PKT_FLAG_KEY: i32 = %d;\n", AV_PKT_FLAG_KEY);
    printf("pub const AV_FRAME_FLAG_KEY: i32 = %d;\n", AV_FRAME_FLAG_KEY);
    printf("pub const AV_FRAME_FLAG_INTERLACED: i32 = %d;\n", AV_FRAME_FLAG_INTERLACED);
    printf("pub const AV_FRAME_FLAG_CORRUPT: i32 = %d;\n", AV_FRAME_FLAG_CORRUPT);
    printf("pub const AV_NOPTS_VALUE: i64 = %lld;\n", (long long)AV_NOPTS_VALUE);
    printf("pub const AV_LOG_ERROR: i32 = %d;\n", AV_LOG_ERROR);
    return 0;
}
