#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/imgutils.h>
#include <libswscale/swscale.h>

typedef struct DexDecoder {
    AVCodecContext *ctx;
    AVBufferRef *hw_device;
    AVPacket *pkt;
    AVFrame *frame;
    AVFrame *sw_frame;
    struct SwsContext *sws;
    int dst_w;
    int dst_h;
    int last_w;
    int last_h;
    int last_fmt;
    int using_d3d11va;
} DexDecoder;

static enum AVPixelFormat get_hw_format(AVCodecContext *ctx, const enum AVPixelFormat *pix_fmts) {
    (void)ctx;
    for (const enum AVPixelFormat *p = pix_fmts; *p != AV_PIX_FMT_NONE; p++) {
        if (*p == AV_PIX_FMT_D3D11) {
            return *p;
        }
    }
    return pix_fmts[0];
}

DexDecoder *dex_dec_create(int is_h264, int dst_w, int dst_h) {
    const AVCodec *codec = avcodec_find_decoder(is_h264 ? AV_CODEC_ID_H264 : AV_CODEC_ID_HEVC);
    if (!codec) return NULL;

    DexDecoder *d = (DexDecoder *)calloc(1, sizeof(DexDecoder));
    if (!d) return NULL;
    d->dst_w = dst_w;
    d->dst_h = dst_h;
    d->last_fmt = -1;

    d->ctx = avcodec_alloc_context3(codec);
    d->pkt = av_packet_alloc();
    d->frame = av_frame_alloc();
    d->sw_frame = av_frame_alloc();
    if (!d->ctx || !d->pkt || !d->frame || !d->sw_frame) {
        goto fail;
    }

    // Try hardware D3D11VA decoding first; fall back cleanly to multi-threaded CPU if unavailable.
    if (av_hwdevice_ctx_create(&d->hw_device, AV_HWDEVICE_TYPE_D3D11VA, NULL, NULL, 0) == 0) {
        d->ctx->hw_device_ctx = av_buffer_ref(d->hw_device);
        d->ctx->get_format = get_hw_format;
        d->using_d3d11va = 1;
    } else {
        d->ctx->thread_count = 4;
        d->using_d3d11va = 0;
    }

    d->ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
    if (avcodec_open2(d->ctx, codec, NULL) < 0) {
        // Retry pure software if hardware open failed on this GPU/driver.
        if (d->hw_device) {
            av_buffer_unref(&d->ctx->hw_device_ctx);
            av_buffer_unref(&d->hw_device);
            d->ctx->get_format = NULL;
            d->using_d3d11va = 0;
            d->ctx->thread_count = 4;
            if (avcodec_open2(d->ctx, codec, NULL) < 0) {
                goto fail;
            }
        } else {
            goto fail;
        }
    }
    return d;

fail:
    if (d->sw_frame) av_frame_free(&d->sw_frame);
    if (d->frame) av_frame_free(&d->frame);
    if (d->pkt) av_packet_free(&d->pkt);
    if (d->ctx) avcodec_free_context(&d->ctx);
    if (d->hw_device) av_buffer_unref(&d->hw_device);
    free(d);
    return NULL;
}

/* Returns 1 if a BGRA frame was written to out_bgra, 0 if no frame yet, -1 on error. */
int dex_dec_decode(DexDecoder *d, const uint8_t *nal, int nal_len, uint8_t *out_bgra) {
    if (!d || !nal || nal_len <= 0 || !out_bgra) return -1;
    if (av_new_packet(d->pkt, nal_len) < 0) return -1;
    memcpy(d->pkt->data, nal, (size_t)nal_len);

    int ret = avcodec_send_packet(d->ctx, d->pkt);
    av_packet_unref(d->pkt);
    if (ret < 0) return 0;

    int produced = 0;
    while (avcodec_receive_frame(d->ctx, d->frame) == 0) {
        AVFrame *src = d->frame;
        if (d->frame->format == AV_PIX_FMT_D3D11) {
            av_frame_unref(d->sw_frame);
            if (av_hwframe_transfer_data(d->sw_frame, d->frame, 0) < 0) {
                continue;
            }
            src = d->sw_frame;
        }
        if (src->width <= 0 || src->height <= 0) continue;

        if (!d->sws || src->width != d->last_w || src->height != d->last_h || src->format != d->last_fmt) {
            if (d->sws) sws_freeContext(d->sws);
            d->sws = sws_getContext(
                src->width, src->height, (enum AVPixelFormat)src->format,
                d->dst_w, d->dst_h, AV_PIX_FMT_BGRA,
                SWS_FAST_BILINEAR, NULL, NULL, NULL
            );
            d->last_w = src->width;
            d->last_h = src->height;
            d->last_fmt = src->format;
        }
        if (d->sws) {
            uint8_t *dst_ptrs[1] = { out_bgra };
            int dst_strides[1] = { d->dst_w * 4 };
            sws_scale(d->sws, (const uint8_t *const *)src->data, src->linesize, 0, src->height, dst_ptrs, dst_strides);
            produced = 1;
        }
    }
    return produced;
}

void dex_dec_free(DexDecoder *d) {
    if (!d) return;
    if (d->sws) sws_freeContext(d->sws);
    if (d->sw_frame) av_frame_free(&d->sw_frame);
    if (d->frame) av_frame_free(&d->frame);
    if (d->pkt) av_packet_free(&d->pkt);
    if (d->ctx) avcodec_free_context(&d->ctx);
    if (d->hw_device) av_buffer_unref(&d->hw_device);
    free(d);
}
