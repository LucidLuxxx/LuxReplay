// A small, flat C API over the FFmpeg libraries. Compiling against FFmpeg's own headers means the
// Rust side (src/ffmpeg.rs) never has to know the layout of an FFmpeg struct.
//
// Conventions: functions returning int give >= 0 for success and a negative AVERROR otherwise.

#define COBJMACROS
#include <windows.h>
#include <d3d11.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/channel_layout.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_d3d11va.h>
#include <libavutil/log.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>

// ---- logging ------------------------------------------------------------------------------------

typedef void (*lux_log_fn)(int level, const char *msg);
static lux_log_fn g_log;
static SRWLOCK g_err_lock = SRWLOCK_INIT;
static char g_err[512]; // the first error FFmpeg reported since clear_error(); it is the useful one

static void clear_error(void) {
    AcquireSRWLockExclusive(&g_err_lock);
    g_err[0] = 0;
    ReleaseSRWLockExclusive(&g_err_lock);
}

static void log_cb(void *ptr, int level, const char *fmt, va_list args) {
    if (level > AV_LOG_WARNING)
        return;
    char line[512];
    int prefix = 0; // no "[h264_nvenc @ 0x...]" prefix
    (void)ptr;
    av_log_format_line2(NULL, level, fmt, args, line, sizeof line, &prefix);
    size_t n = strlen(line);
    while (n && (line[n - 1] == '\n' || line[n - 1] == '\r' || line[n - 1] == ' '))
        line[--n] = 0;
    if (!n)
        return;
    if (level <= AV_LOG_ERROR) {
        AcquireSRWLockExclusive(&g_err_lock);
        if (!g_err[0])
            snprintf(g_err, sizeof g_err, "%s", line);
        ReleaseSRWLockExclusive(&g_err_lock);
    }
    if (g_log)
        g_log(level, line);
}

void lux_init(lux_log_fn log) {
    g_log = log;
    av_log_set_callback(log_cb);
}

static void explain(char *err, int errlen, const char *what, int code) {
    char detail[512], generic[AV_ERROR_MAX_STRING_SIZE] = {0};
    AcquireSRWLockExclusive(&g_err_lock);
    memcpy(detail, g_err, sizeof detail);
    ReleaseSRWLockExclusive(&g_err_lock);
    if (!detail[0] && code < 0) {
        av_strerror(code, generic, sizeof generic);
        snprintf(detail, sizeof detail, "%s", generic);
    }
    snprintf(err, errlen, "%s: %s", what, detail);
}

// ---- encoders -----------------------------------------------------------------------------------

typedef struct LuxKV {
    const char *key;
    const char *value;
} LuxKV;

typedef struct LuxEnc {
    AVCodecContext *ctx;
    AVBufferRef *frames; // D3D11 frames context, only for zero-copy GPU input
    AVFrame *frame;
    AVPacket *pkt;
    // audio: input is collected here until a whole encoder frame is available
    float *acc;
    int acc_frames, acc_cap;
    int64_t acc_pts;
} LuxEnc;

typedef struct LuxPacket {
    const uint8_t *data;
    int size;
    int key;
    int64_t pts, dts, duration;
} LuxPacket;

void lux_enc_free(LuxEnc *e) {
    if (!e)
        return;
    avcodec_free_context(&e->ctx);
    av_buffer_unref(&e->frames);
    av_frame_free(&e->frame);
    av_packet_free(&e->pkt);
    av_free(e->acc);
    av_free(e);
}

static LuxEnc *enc_alloc(const char *codec, char *err, int errlen) {
    const AVCodec *c = avcodec_find_encoder_by_name(codec);
    if (!c) {
        snprintf(err, errlen, "this FFmpeg build has no %s encoder", codec);
        return NULL;
    }
    LuxEnc *e = av_mallocz(sizeof *e);
    if (e) {
        e->ctx = avcodec_alloc_context3(c);
        e->frame = av_frame_alloc();
        e->pkt = av_packet_alloc();
    }
    if (!e || !e->ctx || !e->frame || !e->pkt) {
        snprintf(err, errlen, "out of memory");
        lux_enc_free(e);
        return NULL;
    }
    return e;
}

static int enc_open(LuxEnc *e, const LuxKV *opts, int nopts, char *err, int errlen) {
    AVDictionary *d = NULL;
    const char *name = e->ctx->codec->name; // ctx->codec is NULL after a failed open
    for (int i = 0; i < nopts; i++)
        av_dict_set(&d, opts[i].key, opts[i].value, 0);
    int r = avcodec_open2(e->ctx, e->ctx->codec, &d);
    const AVDictionaryEntry *left = r >= 0 ? av_dict_iterate(d, NULL) : NULL;
    if (r < 0) {
        explain(err, errlen, name, r);
    } else if (left) {
        snprintf(err, errlen, "%s has no option called \"%s\"", name, left->key);
        r = AVERROR_OPTION_NOT_FOUND;
    }
    av_dict_free(&d);
    return r;
}

// device == NULL: frames come from system memory (NV12 or planar 4:2:0, whichever the codec takes).
LuxEnc *lux_venc_open(const char *codec, int w, int h, int fps, ID3D11Device *device, const LuxKV *opts,
                      int nopts, char *err, int errlen) {
    clear_error();
    LuxEnc *e = enc_alloc(codec, err, errlen);
    if (!e)
        return NULL;
    AVCodecContext *c = e->ctx;
    c->width = w;
    c->height = h;
    c->time_base = (AVRational){1, fps};
    c->framerate = (AVRational){fps, 1};
    c->sample_aspect_ratio = (AVRational){1, 1};
    c->thread_count = 0; // CPU encoders: as many threads as they find useful (the default is one)
    c->flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
    c->color_range = AVCOL_RANGE_MPEG;
    c->colorspace = AVCOL_SPC_BT709;
    c->color_primaries = AVCOL_PRI_BT709;
    c->color_trc = AVCOL_TRC_BT709;
    c->pix_fmt = AV_PIX_FMT_YUV420P;
    if (strstr(codec, "nvenc") || strstr(codec, "amf") || strstr(codec, "qsv") || !strcmp(codec, "libx264"))
        c->pix_fmt = AV_PIX_FMT_NV12;

    if (device) {
        AVBufferRef *dev = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA);
        int r = dev ? 0 : AVERROR(ENOMEM);
        if (r >= 0) {
            AVD3D11VADeviceContext *hw = ((AVHWDeviceContext *)dev->data)->hwctx;
            hw->device = device;
            ID3D11Device_AddRef(device); // released by FFmpeg together with the context
            r = av_hwdevice_ctx_init(dev);
        }
        if (r >= 0 && !(e->frames = av_hwframe_ctx_alloc(dev)))
            r = AVERROR(ENOMEM);
        if (r >= 0) {
            AVHWFramesContext *f = (AVHWFramesContext *)e->frames->data;
            f->format = AV_PIX_FMT_D3D11;
            f->sw_format = AV_PIX_FMT_NV12;
            f->width = w;
            f->height = h;
            f->initial_pool_size = 0; // the textures are ours, see Nv12Pool in capture.rs
            r = av_hwframe_ctx_init(e->frames);
        }
        av_buffer_unref(&dev);
        if (r >= 0 && !(c->hw_frames_ctx = av_buffer_ref(e->frames)))
            r = AVERROR(ENOMEM);
        if (r < 0) {
            explain(err, errlen, "D3D11 setup", r);
            lux_enc_free(e);
            return NULL;
        }
        c->pix_fmt = AV_PIX_FMT_D3D11;
        c->sw_pix_fmt = AV_PIX_FMT_NV12;
    }
    if (enc_open(e, opts, nopts, err, errlen) < 0) {
        lux_enc_free(e);
        return NULL;
    }
    return e;
}

static void release_nothing(void *opaque, uint8_t *data) {
    (void)opaque;
    (void)data;
}

// Returns 1 when the encoder is full (receive packets, then try again), 0 when it took the frame.
static int send(LuxEnc *e) {
    int r = avcodec_send_frame(e->ctx, e->frame);
    return r == AVERROR(EAGAIN) ? 1 : r;
}

// `release(opaque)` runs exactly once, when the encoder no longer needs the texture - unless this
// returns non-zero, in which case it has already run by the time we return.
int lux_venc_send_texture(LuxEnc *e, ID3D11Texture2D *tex, int64_t pts, void *opaque,
                          void (*release)(void *opaque, uint8_t *data)) {
    AVFrame *f = e->frame;
    av_frame_unref(f);
    f->buf[0] = av_buffer_create((uint8_t *)tex, 1, release ? release : release_nothing, opaque, 0);
    if (!f->buf[0]) {
        if (release)
            release(opaque, NULL);
        return AVERROR(ENOMEM);
    }
    f->format = AV_PIX_FMT_D3D11;
    f->width = e->ctx->width;
    f->height = e->ctx->height;
    f->data[0] = (uint8_t *)tex;
    f->data[1] = (uint8_t *)(intptr_t)0; // array slice
    f->hw_frames_ctx = av_buffer_ref(e->frames);
    f->color_range = e->ctx->color_range;
    f->colorspace = e->ctx->colorspace;
    f->color_primaries = e->ctx->color_primaries;
    f->color_trc = e->ctx->color_trc;
    f->pts = pts;
    f->duration = 1;
    int r = f->hw_frames_ctx ? send(e) : AVERROR(ENOMEM);
    av_frame_unref(f);
    return r;
}

int lux_venc_send_nv12(LuxEnc *e, const uint8_t *y, const uint8_t *uv, int pitch, int64_t pts) {
    AVFrame *f = e->frame;
    const int w = e->ctx->width, h = e->ctx->height;
    av_frame_unref(f);
    f->format = e->ctx->pix_fmt;
    f->width = w;
    f->height = h;
    int r = av_frame_get_buffer(f, 0);
    if (r < 0)
        return r;
    for (int i = 0; i < h; i++)
        memcpy(f->data[0] + (ptrdiff_t)i * f->linesize[0], y + (ptrdiff_t)i * pitch, w);
    if (f->format == AV_PIX_FMT_NV12) {
        for (int i = 0; i < h / 2; i++)
            memcpy(f->data[1] + (ptrdiff_t)i * f->linesize[1], uv + (ptrdiff_t)i * pitch, w);
    } else {
        for (int i = 0; i < h / 2; i++) {
            const uint8_t *s = uv + (ptrdiff_t)i * pitch;
            uint8_t *u = f->data[1] + (ptrdiff_t)i * f->linesize[1];
            uint8_t *v = f->data[2] + (ptrdiff_t)i * f->linesize[2];
            for (int x = 0; x < w / 2; x++) {
                u[x] = s[2 * x];
                v[x] = s[2 * x + 1];
            }
        }
    }
    f->color_range = e->ctx->color_range;
    f->colorspace = e->ctx->colorspace;
    f->color_primaries = e->ctx->color_primaries;
    f->color_trc = e->ctx->color_trc;
    f->pts = pts;
    f->duration = 1;
    r = send(e);
    av_frame_unref(f);
    return r;
}

LuxEnc *lux_aenc_open(const char *codec, int rate, int64_t bitrate, char *err, int errlen) {
    clear_error();
    LuxEnc *e = enc_alloc(codec, err, errlen);
    if (!e)
        return NULL;
    AVCodecContext *c = e->ctx;
    const char *name = c->codec->name;
    c->sample_rate = rate;
    c->time_base = (AVRational){1, rate};
    av_channel_layout_default(&c->ch_layout, 2);
    c->flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
    if (bitrate > 0)
        c->bit_rate = bitrate;
    if (!strcmp(name, "aac")) {
        c->sample_fmt = AV_SAMPLE_FMT_FLTP;
    } else if (!strcmp(name, "alac")) {
        c->sample_fmt = AV_SAMPLE_FMT_S32P; // = 24-bit ALAC
        c->bits_per_raw_sample = 24;
    } else if (!strcmp(name, "flac") || !strcmp(name, "pcm_s16le")) {
        c->sample_fmt = AV_SAMPLE_FMT_S16;
    } else if (!strcmp(name, "pcm_s24le")) {
        c->sample_fmt = AV_SAMPLE_FMT_S32;
    } else { // libopus, pcm_f32le
        c->sample_fmt = AV_SAMPLE_FMT_FLT;
    }
    if (enc_open(e, NULL, 0, err, errlen) < 0) {
        lux_enc_free(e);
        return NULL;
    }
    return e;
}

static int32_t to_int(float v, float scale, int32_t lo, int32_t hi) {
    double s = (double)v * scale;
    s += s >= 0 ? 0.5 : -0.5;
    return s >= hi ? hi : s <= lo ? lo : (int32_t)s;
}

// Interleaved stereo float in, at sample position `pts`. A jump in `pts` drops the partial frame.
int lux_aenc_send(LuxEnc *e, const float *pcm, int frames, int64_t pts) {
    const int want = e->ctx->frame_size > 0 ? e->ctx->frame_size : 1024;
    if (e->acc_pts + e->acc_frames != pts || !e->acc_frames) {
        e->acc_frames = 0;
        e->acc_pts = pts;
    }
    if (e->acc_frames + frames > e->acc_cap) {
        int cap = e->acc_frames + frames + want;
        float *p = av_realloc_array(e->acc, cap, 2 * sizeof(float));
        if (!p)
            return AVERROR(ENOMEM);
        e->acc = p;
        e->acc_cap = cap;
    }
    memcpy(e->acc + 2 * e->acc_frames, pcm, (size_t)frames * 2 * sizeof(float));
    e->acc_frames += frames;
    return 0;
}

// Encodes one collected frame. 1 = a frame was handed over, 0 = not enough input yet.
int lux_aenc_step(LuxEnc *e) {
    const int n = e->ctx->frame_size > 0 ? e->ctx->frame_size : 1024;
    if (e->acc_frames < n)
        return 0;
    AVFrame *f = e->frame;
    av_frame_unref(f);
    f->format = e->ctx->sample_fmt;
    f->sample_rate = e->ctx->sample_rate;
    f->nb_samples = n;
    av_channel_layout_copy(&f->ch_layout, &e->ctx->ch_layout);
    int r = av_frame_get_buffer(f, 0);
    if (r < 0)
        return r;
    const float *s = e->acc;
    switch (e->ctx->sample_fmt) {
    case AV_SAMPLE_FMT_FLT:
        memcpy(f->data[0], s, (size_t)n * 2 * sizeof(float));
        break;
    case AV_SAMPLE_FMT_FLTP:
        for (int i = 0; i < n; i++) {
            ((float *)f->data[0])[i] = s[2 * i];
            ((float *)f->data[1])[i] = s[2 * i + 1];
        }
        break;
    case AV_SAMPLE_FMT_S16:
        for (int i = 0; i < 2 * n; i++)
            ((int16_t *)f->data[0])[i] = (int16_t)to_int(s[i], 32768.0f, INT16_MIN, INT16_MAX);
        break;
    case AV_SAMPLE_FMT_S32: // 24 significant bits in the high part
        for (int i = 0; i < 2 * n; i++)
            ((int32_t *)f->data[0])[i] = to_int(s[i], 8388608.0f, -8388608, 8388607) * 256;
        break;
    default: // S32P
        for (int i = 0; i < n; i++) {
            ((int32_t *)f->data[0])[i] = to_int(s[2 * i], 8388608.0f, -8388608, 8388607) * 256;
            ((int32_t *)f->data[1])[i] = to_int(s[2 * i + 1], 8388608.0f, -8388608, 8388607) * 256;
        }
    }
    f->pts = e->acc_pts;
    r = send(e);
    av_frame_unref(f);
    if (r > 0)
        return AVERROR(EAGAIN); // cannot happen: the caller drains after every step
    if (r < 0)
        return r;
    e->acc_frames -= n;
    e->acc_pts += n;
    memmove(e->acc, e->acc + 2 * n, (size_t)e->acc_frames * 2 * sizeof(float));
    return 1;
}

// ---- decoder (only for the optimizer, which compares clips with what was recorded) ---------------

typedef struct LuxDec {
    AVCodecContext *ctx;
    AVFrame *frame;
    AVPacket *pkt;
    uint8_t *low; // the brightness of a 10-bit picture, brought down to 8 bits
    size_t low_size;
} LuxDec;

void lux_dec_free(LuxDec *d) {
    if (!d)
        return;
    avcodec_free_context(&d->ctx);
    av_frame_free(&d->frame);
    av_packet_free(&d->pkt);
    av_free(d->low);
    av_free(d);
}

// `codecs`: names to try, separated by spaces.
LuxDec *lux_dec_open(const char *codecs, const AVCodecParameters *par) {
    char name[64];
    while (sscanf(codecs, "%63s", name) == 1) {
        codecs += strlen(name);
        while (*codecs == ' ')
            codecs++;
        const AVCodec *c = avcodec_find_decoder_by_name(name);
        LuxDec *d = c ? av_mallocz(sizeof *d) : NULL;
        if (!d)
            continue;
        d->ctx = avcodec_alloc_context3(c);
        d->frame = av_frame_alloc();
        d->pkt = av_packet_alloc();
        if (d->ctx && d->frame && d->pkt && avcodec_parameters_to_context(d->ctx, par) >= 0) {
            d->ctx->thread_count = 0;
            if (avcodec_open2(d->ctx, c, NULL) >= 0)
                return d;
        }
        lux_dec_free(d);
    }
    return NULL;
}

// size 0 = that was the last one. Take out all frames before the next call.
int lux_dec_send(LuxDec *d, const uint8_t *data, int size, int64_t pts) {
    if (!size)
        return avcodec_send_packet(d->ctx, NULL);
    int r = av_new_packet(d->pkt, size); // (decoders read a little beyond the end, so a copy with padding)
    if (r < 0)
        return r;
    memcpy(d->pkt->data, data, size);
    d->pkt->pts = d->pkt->dts = pts;
    r = avcodec_send_packet(d->ctx, d->pkt);
    av_packet_unref(d->pkt);
    return r;
}

// The brightness of the next picture, 8 bits per pixel. 1 = valid until the next call, 0 = none ready.
int lux_dec_receive(LuxDec *d, const uint8_t **y, int *pitch, int *w, int *h, int64_t *pts) {
    av_frame_unref(d->frame);
    int r = avcodec_receive_frame(d->ctx, d->frame);
    if (r == AVERROR(EAGAIN) || r == AVERROR_EOF)
        return 0;
    if (r < 0)
        return r;
    const AVFrame *f = d->frame;
    if (f->format == AV_PIX_FMT_YUV420P10LE || f->format == AV_PIX_FMT_P010LE) {
        const int shift = f->format == AV_PIX_FMT_P010LE ? 8 : 2, half = 1 << (shift - 1);
        const size_t size = (size_t)f->width * f->height;
        if (size > d->low_size) {
            av_free(d->low);
            d->low = av_mallocz(size);
            d->low_size = d->low ? size : 0;
        }
        if (!d->low)
            return AVERROR(ENOMEM);
        for (int i = 0; i < f->height; i++) {
            const uint16_t *from = (const uint16_t *)(f->data[0] + (ptrdiff_t)i * f->linesize[0]);
            uint8_t *to = d->low + (ptrdiff_t)i * f->width;
            for (int x = 0; x < f->width; x++) {
                int v = (from[x] + half) >> shift;
                to[x] = v > 255 ? 255 : v;
            }
        }
        *y = d->low;
        *pitch = f->width;
    } else if (f->format == AV_PIX_FMT_YUV420P || f->format == AV_PIX_FMT_YUVJ420P || f->format == AV_PIX_FMT_NV12) {
        *y = f->data[0];
        *pitch = f->linesize[0];
    } else {
        return AVERROR(ENOSYS);
    }
    *w = d->frame->width;
    *h = d->frame->height;
    *pts = d->frame->pts;
    return 1;
}

int lux_enc_flush(LuxEnc *e) {
    return avcodec_send_frame(e->ctx, NULL);
}

// 1 = *out is valid until the next call on this encoder, 0 = nothing ready.
int lux_enc_receive(LuxEnc *e, LuxPacket *out) {
    av_packet_unref(e->pkt);
    int r = avcodec_receive_packet(e->ctx, e->pkt);
    if (r == AVERROR(EAGAIN) || r == AVERROR_EOF)
        return 0;
    if (r < 0)
        return r;
    out->data = e->pkt->data;
    out->size = e->pkt->size;
    out->key = !!(e->pkt->flags & AV_PKT_FLAG_KEY);
    out->pts = e->pkt->pts;
    out->dts = e->pkt->dts == AV_NOPTS_VALUE ? e->pkt->pts : e->pkt->dts;
    out->duration = e->pkt->duration;
    return 1;
}

// A copy of everything a muxer needs to know, independent of the encoder's lifetime.
AVCodecParameters *lux_enc_params(LuxEnc *e) {
    AVCodecParameters *p = avcodec_parameters_alloc();
    if (p && avcodec_parameters_from_context(p, e->ctx) < 0)
        avcodec_parameters_free(&p);
    return p;
}

void lux_params_free(AVCodecParameters *p) {
    avcodec_parameters_free(&p);
}

// Does this encoder know the option, and is the value acceptable? (used by the tests)
int lux_check_option(const char *codec, const char *key, const char *value) {
    const AVCodec *c = avcodec_find_encoder_by_name(codec);
    AVCodecContext *ctx = c ? avcodec_alloc_context3(c) : NULL;
    if (!ctx)
        return AVERROR_ENCODER_NOT_FOUND;
    int r = ctx->priv_data ? av_opt_set(ctx->priv_data, key, value, 0) : AVERROR_OPTION_NOT_FOUND;
    if (r == AVERROR_OPTION_NOT_FOUND)
        r = av_opt_set(ctx, key, value, 0);
    avcodec_free_context(&ctx);
    return r;
}

// ---- writing files ------------------------------------------------------------------------------

typedef struct LuxMux {
    AVFormatContext *fmt;
    AVPacket *pkt;
    AVRational tb[3];
    int header_done;
    int inline_headers; // MPEG-TS has no global header: repeat it in front of every keyframe
} LuxMux;

int lux_mux_close(LuxMux *m, char *err, int errlen) {
    int r = 0;
    if (!m)
        return 0;
    if (m->fmt) {
        if (m->header_done) {
            clear_error();
            r = av_write_trailer(m->fmt);
        }
        if (!(m->fmt->oformat->flags & AVFMT_NOFILE)) {
            int c = avio_closep(&m->fmt->pb);
            if (r >= 0)
                r = c;
        }
        avformat_free_context(m->fmt);
    }
    if (r < 0)
        explain(err, errlen, "could not finish the file", r);
    av_packet_free(&m->pkt);
    av_free(m);
    return r;
}

typedef struct LuxAudio {
    const AVCodecParameters *par;
    const char *title; // shown by editors and players that name tracks; may be NULL
} LuxAudio;

// At most two audio tracks. Players that play only one take the first.
LuxMux *lux_mux_open(const char *path, const char *format, const AVCodecParameters *video, int fps,
                     const LuxAudio *audio, int naudio, const LuxKV *opts, int nopts, char *err, int errlen) {
    clear_error();
    char ignored[8];
    AVDictionary *d = NULL;
    LuxMux *m = av_mallocz(sizeof *m);
    int r = m ? avformat_alloc_output_context2(&m->fmt, NULL, format, path) : AVERROR(ENOMEM);
    if (r >= 0 && !(m->pkt = av_packet_alloc()))
        r = AVERROR(ENOMEM);
    const AVCodecParameters *par[3] = {video};
    if (r >= 0 && naudio > 2)
        r = AVERROR(EINVAL);
    for (int i = 0; i < naudio && r >= 0; i++)
        par[i + 1] = audio[i].par;
    for (int i = 0; i < 3 && r >= 0 && par[i]; i++) {
        AVStream *st = avformat_new_stream(m->fmt, NULL);
        if (!st) {
            r = AVERROR(ENOMEM);
            break;
        }
        r = avcodec_parameters_copy(st->codecpar, par[i]);
        st->codecpar->codec_tag = 0;
        m->tb[i] = i ? (AVRational){1, par[i]->sample_rate} : (AVRational){1, fps};
        st->time_base = m->tb[i];
        if (naudio > 1 && i < 2)
            st->disposition |= AV_DISPOSITION_DEFAULT;
        if (i && audio[i - 1].title) {
            av_dict_set(&st->metadata, "title", audio[i - 1].title, 0);
            if (!strcmp(format, "mp4") || !strcmp(format, "mov"))
                av_dict_set(&st->metadata, "handler_name", audio[i - 1].title, 0);
        }
        if (!i) {
            st->avg_frame_rate = st->r_frame_rate = (AVRational){fps, 1};
            // Apple and Windows players only recognise HEVC under this tag.
            if (par[i]->codec_id == AV_CODEC_ID_HEVC && (!strcmp(format, "mp4") || !strcmp(format, "mov")))
                st->codecpar->codec_tag = MKTAG('h', 'v', 'c', '1');
        }
    }
    if (r >= 0) {
        m->inline_headers = (!strcmp(format, "mpegts") || !strcmp(format, "hls")) && video->extradata_size > 0;
        m->fmt->strict_std_compliance = FF_COMPLIANCE_EXPERIMENTAL;
        for (int i = 0; i < nopts; i++)
            av_dict_set(&d, opts[i].key, opts[i].value, 0);
        if (!(m->fmt->oformat->flags & AVFMT_NOFILE))
            r = avio_open(&m->fmt->pb, path, AVIO_FLAG_WRITE);
        if (r >= 0)
            r = avformat_write_header(m->fmt, &d);
        if (r >= 0)
            m->header_done = 1;
    }
    av_dict_free(&d);
    if (r < 0) {
        explain(err, errlen, "could not create the file", r);
        lux_mux_close(m, ignored, sizeof ignored);
        return NULL;
    }
    return m;
}

// Timestamps: frames for video, samples for audio.
int lux_mux_write(LuxMux *m, int stream, const uint8_t *data, int size, int64_t pts, int64_t dts,
                  int64_t duration, int key, char *err, int errlen) {
    AVPacket *p = m->pkt;
    AVStream *st = m->fmt->streams[stream];
    const AVCodecParameters *par = st->codecpar;
    int head = !stream && key && m->inline_headers ? par->extradata_size : 0;
    clear_error();
    int r = av_new_packet(p, head + size);
    if (r >= 0) {
        if (head)
            memcpy(p->data, par->extradata, head);
        memcpy(p->data + head, data, size);
        p->stream_index = stream;
        p->pts = pts;
        p->dts = dts;
        p->duration = duration;
        p->flags = key ? AV_PKT_FLAG_KEY : 0;
        av_packet_rescale_ts(p, m->tb[stream], st->time_base);
        r = av_interleaved_write_frame(m->fmt, p); // takes the packet, also on failure
    }
    if (r < 0)
        explain(err, errlen, "could not write the clip", r);
    return r;
}
