/*
 * Register all the formats and protocols
 * Copyright (c) 2000, 2001, 2002 Fabrice Bellard
 *
 * This file is part of FFmpeg.
 *
 * FFmpeg is free software; you can redistribute it and/or
 * modify it under the terms of the GNU Lesser General Public
 * License as published by the Free Software Foundation; either
 * version 2.1 of the License, or (at your option) any later version.
 *
 * FFmpeg is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 * Lesser General Public License for more details.
 *
 * You should have received a copy of the GNU Lesser General Public
 * License along with FFmpeg; if not, write to the Free Software
 * Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA
 */

#include <stdatomic.h>
#include <stddef.h>
#include <stdint.h>

#include "libavformat/internal.h"
#include "avformat.h"
#include "avformat_internal.h"
#include "demux.h"
#include "mux.h"

/* (de)muxers */
extern const FFInputFormat  ff_avi_demuxer;
extern const FFInputFormat  ff_flac_demuxer;
extern const FFInputFormat  ff_matroska_demuxer;
extern const FFInputFormat  ff_mov_demuxer;
extern const FFInputFormat  ff_mp3_demuxer;
extern const FFInputFormat  ff_ogg_demuxer;
extern const FFInputFormat  ff_wav_demuxer;
/* image demuxers */

/* external libraries */

#include "libavformat/muxer_list.c"
#include "libavformat/demuxer_list.c"

static const FFInputFormat  * const *_Atomic indev_list  = NULL;
static const FFOutputFormat * const *_Atomic outdev_list = NULL;

const AVOutputFormat *av_muxer_iterate(void **opaque)
{
    static const uintptr_t size = sizeof(muxer_list)/sizeof(muxer_list[0]) - 1;
    uintptr_t i = (uintptr_t)*opaque;
    const FFOutputFormat *const *outdevs;
    const FFOutputFormat *f = NULL;

    if (i < size) {
        f = muxer_list[i];
    } else if (outdevs = atomic_load_explicit(&outdev_list, memory_order_relaxed)) {
        f = outdevs[i - size];
    }

    if (f) {
        *opaque = (void*)(i + 1);
        return &f->p;
    }
    return NULL;
}

const AVInputFormat *av_demuxer_iterate(void **opaque)
{
    static const uintptr_t size = sizeof(demuxer_list)/sizeof(demuxer_list[0]) - 1;
    uintptr_t i = (uintptr_t)*opaque;
    const FFInputFormat *const *indevs;
    const FFInputFormat *f = NULL;

    if (i < size) {
        f = demuxer_list[i];
    } else if (indevs = atomic_load_explicit(&indev_list, memory_order_relaxed)) {
        f = indevs[i - size];
    }

    if (f) {
        *opaque = (void*)(i + 1);
        return &f->p;
    }
    return NULL;
}

void avpriv_register_devices(const FFOutputFormat * const o[], const FFInputFormat * const i[])
{
    atomic_store_explicit(&outdev_list, o, memory_order_relaxed);
    atomic_store_explicit(&indev_list,  i, memory_order_relaxed);
}
