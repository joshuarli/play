;******************************************************************************
;* x86-optimized vertical line scaling functions
;* Copyright (c) 2011 Ronald S. Bultje <rsbultje@gmail.com>
;*                    Kieran Kunhya <kieran@kunhya.com>
;*           (c) 2020 Nelson Gomez <nelson.gomez@microsoft.com>
;*
;* This file is part of FFmpeg.
;*
;* FFmpeg is free software; you can redistribute it and/or
;* modify it under the terms of the GNU Lesser General Public
;* License as published by the Free Software Foundation; either
;* version 2.1 of the License, or (at your option) any later version.
;*
;* FFmpeg is distributed in the hope that it will be useful,
;* but WITHOUT ANY WARRANTY; without even the implied warranty of
;* MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
;* Lesser General Public License for more details.
;*
;* You should have received a copy of the GNU Lesser General Public
;* License along with FFmpeg; if not, write to the Free Software
;* Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA
;******************************************************************************

%include "libavutil/x86/x86util.asm"

SECTION_RODATA 32

minshort:      times 8 dw 0x8000
yuv2yuvX_16_start:  times 4 dd 0x4000 - 0x40000000
yuv2yuvX_10_start:  times 4 dd 0x10000
yuv2yuvX_9_start:   times 4 dd 0x20000
yuv2yuvX_10_upper:  times 8 dw 0x3ff
yuv2yuvX_9_upper:   times 8 dw 0x1ff
pd_4:          times 4 dd 4
pd_4min0x40000:times 4 dd 4 - (0x40000)
pw_16:         times 8 dw 16
pw_32:         times 8 dw 32
pd_255:        times 8 dd 255
pw_512:        times 8 dw 512
pw_1024:       times 8 dw 1024
pd_65535_invf:             times 8 dd 0x37800080 ;1.0/65535.0
pd_yuv2gbrp16_start:       times 8 dd -0x40000000
pd_yuv2gbrp_y_start:       times 8 dd  (1 << 9)
pd_yuv2gbrp_uv_start:      times 8 dd  ((1 << 9) - (128 << 19))
pd_yuv2gbrp_a_start:       times 8 dd  (1 << 18)
pd_yuv2gbrp16_offset:      times 8 dd  0x10000  ;(1 << 16)
pd_yuv2gbrp16_round13:     times 8 dd  0xE0002000  ;(1 << 13) - (1 << 29)
pd_yuv2gbrp16_a_offset:    times 8 dd  0x20002000
pd_yuv2gbrp16_upper30:     times 8 dd  0x3FFFFFFF ;(1<<30) - 1
pd_yuv2gbrp16_upper27:     times 8 dd  0x07FFFFFF ;(1<<27) - 1
pd_yuv2gbrp16_upper16:     times 8 dd  0x0000FFFF ;(1<<16) - 1
pd_yuv2gbrp16_upperC:      times 8 dd  0xC0000000
pd_yuv2gbrp_debias:        times 8 dd  0x00008000 ;(1 << 29 - 14)
pb_pack_shuffle8:       db  0,  4,  8, 12, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                            0,  4,  8, 12, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1
pb_pack_shuffle16le:    db  0,  1,  4,  5, \
                            8,  9, 12, 13, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                            0,  1,  4,  5, \
                            8,  9, 12, 13
pb_pack_shuffle16be:    db  1,  0,  5,  4, \
                            9,  8, 13, 12, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                           -1, -1, -1, -1, \
                            1,  0,  5,  4, \
                            9,  8, 13, 12
pb_shuffle32be:         db  3,  2,  1,  0, \
                            7,  6,  5,  4, \
                           11, 10,  9,  8, \
                           15, 14, 13, 12, \
                            3,  2,  1,  0, \
                            7,  6,  5,  4, \
                           11, 10,  9,  8, \
                           15, 14, 13, 12
yuv2nv12_shuffle_mask: times 2 db 0,  4,  8, 12, \
                                 -1, -1, -1, -1, \
                                 -1, -1, -1, -1, \
                                 -1, -1, -1, -1
yuv2nv21_shuffle_mask: times 2 db 4,  0, 12,  8, \
                                 -1, -1, -1, -1, \
                                 -1, -1, -1, -1, \
                                 -1, -1, -1, -1
yuv2nv12_permute_mask: dd 0, 4, 1, 2, 3, 5, 6, 7
ALIGN 32
pd_ff000000:           times 8 dd 0xFF000000
pd_1shl21:             times 8 dd (1 << 21)
pd_1shl18:             times 8 dd (1 << 18)
pd_65536:              times 8 dd 65536
pd_1023:               times 8 dd 1023
pw_1023:               times 16 dw 1023
pw_16_ymm:             times 16 dw 16
pd_neg_128shl19:       times 8 dd -(128 << 19)
pd_128shl7:            times 8 dd (128 << 7)
pb_yuv2nv12_interleave: times 2 db 0,  8, 1,  9, 2, 10, 3, 11, \
                                   4, 12, 5, 13, 6, 14, 7, 15
pb_yuv2nv21_interleave: times 2 db 8,  0, 9,  1, 10, 2, 11, 3, \
                                  12,  4, 13, 5, 14, 6, 15, 7

SECTION .text

;-----------------------------------------------------------------------------
; vertical line scaling
;
; void yuv2plane1_<output_size>_<opt>(const int16_t *src, uint8_t *dst, int dstW,
;                                     const uint8_t *dither, int offset)
; and
; void yuv2planeX_<output_size>_<opt>(const int16_t *filter, int filterSize,
;                                     const int16_t **src, uint8_t *dst, int dstW,
;                                     const uint8_t *dither, int offset)
;
; Scale one or $filterSize lines of source data to generate one line of output
; data. The input is 15 bits in int16_t if $output_size is [8,10] and 19 bits in
; int32_t if $output_size is 16. $filter is 12 bits. $filterSize is a multiple
; of 2. $offset is either 0 or 3. $dither holds 8 values.
;-----------------------------------------------------------------------------
%macro yuv2planeX_mainloop 2
.pixelloop_%2:
%if %1 == 8
%if ARCH_X86_32
    mova            m2, [rsp]
    mova            m1, [rsp+mmsize]
%else ; x86-64
    mova            m2,  m8
    mova            m1,  m_dith
%endif ; x86-32/64
%else ; %1 == 9/10/16
    mova            m1, [yuv2yuvX_%1_start]
    mova            m2,  m1
%endif ; %1 == 8/9/10/16
%if ARCH_X86_32 && !HAVE_ALIGNED_STACK && (%1 == 8)
    mov       cntr_reg, [rsp+32]
%else
    movsx     cntr_reg,  fltsizem
%endif
.filterloop_%2:
    ; input pixels
    mov             r6, [srcq+gprsize*cntr_reg-2*gprsize]
%if %1 == 16
    mova            m3, [r6+r5*4]
    mova            m5, [r6+r5*4+mmsize]
%else ; %1 == 8/9/10
    mova            m3, [r6+r5*2]
%endif ; %1 == 8/9/10/16
    mov             r6, [srcq+gprsize*cntr_reg-gprsize]
%if %1 == 16
    mova            m4, [r6+r5*4]
    mova            m6, [r6+r5*4+mmsize]
%else ; %1 == 8/9/10
    mova            m4, [r6+r5*2]
%endif ; %1 == 8/9/10/16

    ; coefficients
    movd            m0, [filterq+2*cntr_reg-4] ; coeff[0], coeff[1]
%if %1 == 16
    pshuflw         m7,  m0,  0          ; coeff[0]
    pshuflw         m0,  m0,  0x55       ; coeff[1]
    pmovsxwd        m7,  m7              ; word -> dword
    pmovsxwd        m0,  m0              ; word -> dword

    pmulld          m3,  m7
    pmulld          m5,  m7
    pmulld          m4,  m0
    pmulld          m6,  m0

    paddd           m2,  m3
    paddd           m1,  m5
    paddd           m2,  m4
    paddd           m1,  m6
%else ; %1 == 10/9/8
    punpcklwd       m5,  m3,  m4
    punpckhwd       m3,  m4
    SPLATD          m0

    pmaddwd         m5,  m0
    pmaddwd         m3,  m0

    paddd           m2,  m5
    paddd           m1,  m3
%endif ; %1 == 8/9/10/16

    sub       cntr_reg,  2
    jg .filterloop_%2

%if %1 == 16
    psrad           m2,  31 - %1
    psrad           m1,  31 - %1
%else ; %1 == 10/9/8
    psrad           m2,  27 - %1
    psrad           m1,  27 - %1
%endif ; %1 == 8/9/10/16

%if %1 == 8
    packssdw        m2,  m1
    packuswb        m2,  m2
    movh   [dstq+r5*1],  m2
%else ; %1 == 9/10/16
%if %1 == 16
    packssdw        m2,  m1
    paddw           m2, [minshort]
%else ; %1 == 9/10
%if cpuflag(sse4)
    packusdw        m2,  m1
%else ; sse2
    packssdw        m2,  m1
    pmaxsw          m2,  m6
%endif ; sse2/sse4/avx
    pminsw          m2, [yuv2yuvX_%1_upper]
%endif ; %1 == 9/10/16
    mov%2   [dstq+r5*2],  m2
%endif ; %1 == 8/9/10/16

    add             r5,  mmsize/2
    sub             wd,  mmsize/2

    jg .pixelloop_%2
%endmacro

%macro yuv2planeX_fn 3

%if ARCH_X86_32
%define cntr_reg fltsizeq
%define movsx mov
%else
%define cntr_reg r7
%define movsx movsxd
%endif

%if %1 == 8
%assign STACK_SIZE ARCH_X86_32*(32+mmsize*!HAVE_ALIGNED_STACK)
%else
%assign STACK_SIZE 0
%endif

cglobal yuv2planeX_%1, %3, 8, %2, -STACK_SIZE, filter, fltsize, src, dst, w, dither, offset
%if %1 == 8 || %1 == 9 || %1 == 10
    pxor            m6,  m6
%endif ; %1 == 8/9/10

%if %1 == 8
%if ARCH_X86_32
%if !HAVE_ALIGNED_STACK
    ; For 8-bit content on x86-32 we need the stack for both vector and GP regs.
    ; If the stack is not suitably aligned, then x86inc aligns it for us, but
    ; we can then no longer access the original location of fltsize, so copy
    ; it here at a known offset of rsp.
    mov       [rsp+32], fltsized
%endif

%define m_dith m7
%else ; x86-64
%define m_dith m9
%endif ; x86-32

    ; create registers holding dither
    movq        m_dith, [ditherq]        ; dither
    test        offsetd, offsetd
    jz              .no_rot
    punpcklqdq  m_dith,  m_dith
    psrldq      m_dith,  3
.no_rot:
    punpcklbw   m_dith,  m6
%if ARCH_X86_64
    punpcklwd       m8,  m_dith,  m6
    pslld           m8,  12
%else ; x86-32
    punpcklwd       m5,  m_dith,  m6
    pslld           m5,  12
%endif ; x86-32/64
    punpckhwd   m_dith,  m6
    pslld       m_dith,  12
%if ARCH_X86_32
    mova      [rsp+ 0],  m5
    mova      [rsp+16],  m_dith
%endif
%endif ; %1 == 8

    xor             r5,  r5

%if %1 == 8
    yuv2planeX_mainloop %1, a
%else ; %1 != 8
    test          dstq, 15
    jnz .unaligned
    yuv2planeX_mainloop %1, a
    RET
.unaligned:
    yuv2planeX_mainloop %1, u
%endif ; %1 == 8

    RET
%endmacro

INIT_XMM sse2
yuv2planeX_fn  8, 10, 7
yuv2planeX_fn  9,  7, 5
yuv2planeX_fn 10,  7, 5

INIT_XMM sse4
yuv2planeX_fn  8, 10, 7
yuv2planeX_fn  9,  7, 5
yuv2planeX_fn 10,  7, 5
yuv2planeX_fn 16,  8, 5

%if HAVE_AVX_EXTERNAL
INIT_XMM avx
yuv2planeX_fn  8, 10, 7
yuv2planeX_fn  9,  7, 5
yuv2planeX_fn 10,  7, 5
%endif

%if ARCH_X86_64
%if HAVE_AVX2_EXTERNAL
INIT_YMM avx2
cglobal yuv2planeX_8, 7, 8, 10, filter, fltsize, src, dst, w, dither, offset
    test            wd, wd
    jle .end
    vmovq          xm9, [ditherq]
    test       offsetd, offsetd
    jz .no_rot
    vpunpcklqdq    xm9, xm9, xm9
    vpsrldq        xm9, xm9, 3
.no_rot:
    vpmovzxbd      xm8, xm9              ; d0, d1, d2, d3
    vpsrldq        xm9, xm9, 4
    vpmovzxbd      xm9, xm9              ; d4, d5, d6, d7
    vpslld         xm8, xm8, 12
    vpslld         xm9, xm9, 12
    vinserti128     m8, m8, xm8, 1       ; [d0..d3 | d0..d3] << 12
    vinserti128     m9, m9, xm9, 1       ; [d4..d7 | d4..d7] << 12

    xor             r5, r5
    cmp             wd, 16
    jl .tail8

.pixelloop16:
    vmovdqa         m2, m8
    vmovdqa         m1, m9
    movsxd          r7, fltsized
.filterloop16:
    mov             r6, [srcq + 8*r7 - 16]
    vmovdqu         m3, [r6 + r5*2]
    mov             r6, [srcq + 8*r7 - 8]
    vmovdqu         m4, [r6 + r5*2]
    vpbroadcastd    m0, [filterq + 2*r7 - 4]
    vpunpcklwd      m5, m3, m4
    vpunpckhwd      m3, m3, m4
    vpmaddwd        m5, m5, m0
    vpmaddwd        m3, m3, m0
    vpaddd          m2, m2, m5
    vpaddd          m1, m1, m3
    sub             r7, 2
    jg .filterloop16

    vpsrad          m2, m2, 19
    vpsrad          m1, m1, 19
    vpackssdw       m2, m2, m1
    vpackuswb       m2, m2, m2
    vpermq          m2, m2, 0xD8
    vmovdqu [dstq + r5], xm2
    add             r5, 16
    sub             wd, 16
    cmp             wd, 16
    jge .pixelloop16

.tail8:
    test            wd, wd
    jle .end
    vmovdqa        xm2, xm8
    vmovdqa        xm1, xm9
    movsxd          r7, fltsized
.filterloop8:
    mov             r6, [srcq + 8*r7 - 16]
    vmovdqu        xm3, [r6 + r5*2]
    mov             r6, [srcq + 8*r7 - 8]
    vmovdqu        xm4, [r6 + r5*2]
    vpbroadcastd   xm0, [filterq + 2*r7 - 4]
    vpunpcklwd     xm5, xm3, xm4
    vpunpckhwd     xm3, xm3, xm4
    vpmaddwd       xm5, xm5, xm0
    vpmaddwd       xm3, xm3, xm0
    vpaddd         xm2, xm2, xm5
    vpaddd         xm1, xm1, xm3
    sub             r7, 2
    jg .filterloop8

    vpsrad         xm2, xm2, 19
    vpsrad         xm1, xm1, 19
    vpackssdw      xm2, xm2, xm1
    vpackuswb      xm2, xm2, xm2
    cmp             wd, 8
    jl .tail_lt8
    vmovq  [dstq + r5], xm2
    add             r5, 8
    sub             wd, 8
    jg .tail8
    jmp .end

.tail_lt8:
    test            wd, 4
    jz .tail_lt4
    vmovd  [dstq + r5], xm2
    vpsrldq        xm2, xm2, 4
    add             r5, 4
.tail_lt4:
    test            wd, 2
    jz .tail_lt2
    vpextrw [dstq + r5], xm2, 0
    vpsrldq        xm2, xm2, 2
    add             r5, 2
.tail_lt2:
    test            wd, 1
    jz .end
    vpextrb [dstq + r5], xm2, 0
.end:
    RET
%endif
%endif

; %1=outout-bpc, %2=alignment (u/a)
%macro yuv2plane1_mainloop 2
.loop_%2:
%if %1 == 8
    paddsw          m0, m2, [srcq+wq*2+mmsize*0]
    paddsw          m1, m3, [srcq+wq*2+mmsize*1]
    psraw           m0, 7
    psraw           m1, 7
    packuswb        m0, m1
    mov%2    [dstq+wq], m0
%elif %1 == 16
    paddd           m0, m4, [srcq+wq*4+mmsize*0]
    paddd           m1, m4, [srcq+wq*4+mmsize*1]
    paddd           m2, m4, [srcq+wq*4+mmsize*2]
    paddd           m3, m4, [srcq+wq*4+mmsize*3]
    psrad           m0, 3
    psrad           m1, 3
    psrad           m2, 3
    psrad           m3, 3
%if cpuflag(sse4) ; avx/sse4
    packusdw        m0, m1
    packusdw        m2, m3
%else ; sse2
    packssdw        m0, m1
    packssdw        m2, m3
    paddw           m0, m5
    paddw           m2, m5
%endif ; sse2/sse4/avx
    mov%2    [dstq+wq*2+mmsize*0], m0
    mov%2    [dstq+wq*2+mmsize*1], m2
%else ; %1 == 9/10
    paddsw          m0, m2, [srcq+wq*2+mmsize*0]
    paddsw          m1, m2, [srcq+wq*2+mmsize*1]
    psraw           m0, 15 - %1
    psraw           m1, 15 - %1
    pmaxsw          m0, m4
    pmaxsw          m1, m4
    pminsw          m0, m3
    pminsw          m1, m3
    mov%2    [dstq+wq*2+mmsize*0], m0
    mov%2    [dstq+wq*2+mmsize*1], m1
%endif
    add             wq, mmsize
    jl .loop_%2
%endmacro

%macro yuv2plane1_fn 3
cglobal yuv2plane1_%1, %3, %3, %2, src, dst, w, dither, offset
    movsxdifnidn    wq, wd
    add             wq, mmsize - 1
    and             wq, ~(mmsize - 1)
%if %1 == 8
    add           dstq, wq
%else ; %1 != 8
    lea           dstq, [dstq+wq*2]
%endif ; %1 == 8
%if %1 == 16
    lea           srcq, [srcq+wq*4]
%else ; %1 != 16
    lea           srcq, [srcq+wq*2]
%endif ; %1 == 16
    neg             wq

%if %1 == 8
    pxor            m4, m4               ; zero

    ; create registers holding dither
    movq            m3, [ditherq]        ; dither
    test       offsetd, offsetd
    jz              .no_rot
    punpcklqdq      m3, m3
    PALIGNR         m3, m3, 3, m2
.no_rot:
    punpcklbw       m3, m4
    mova            m2, m3
%elif %1 == 9
    pxor            m4, m4
    mova            m3, [pw_512]
    mova            m2, [pw_32]
%elif %1 == 10
    pxor            m4, m4
    mova            m3, [pw_1024]
    mova            m2, [pw_16]
%else ; %1 == 16
%if cpuflag(sse4) ; sse4/avx
    mova            m4, [pd_4]
%else ; sse2
    mova            m4, [pd_4min0x40000]
    mova            m5, [minshort]
%endif ; sse2/sse4/avx
%endif ; %1 == ..

    ; actual pixel scaling
    test          dstq, 15
    jnz .unaligned
    yuv2plane1_mainloop %1, a
    RET
.unaligned:
    yuv2plane1_mainloop %1, u
    RET
%endmacro

INIT_XMM sse2
yuv2plane1_fn  8, 5, 5
yuv2plane1_fn  9, 5, 3
yuv2plane1_fn 10, 5, 3
yuv2plane1_fn 16, 6, 3

INIT_XMM sse4
yuv2plane1_fn 16, 5, 3

%if HAVE_AVX_EXTERNAL
INIT_XMM avx
yuv2plane1_fn  8, 5, 5
yuv2plane1_fn  9, 5, 3
yuv2plane1_fn 10, 5, 3
yuv2plane1_fn 16, 5, 3
%endif

%undef movsx

;-----------------------------------------------------------------------------
; AVX2 yuv2nv12cX implementation
;
; void ff_yuv2nv12cX_avx2(enum AVPixelFormat format, const uint8_t *dither,
;                         const int16_t *filter, int filterSize,
;                         const int16_t **u, const int16_t **v,
;                         uint8_t *dst, int dstWidth)
;
; void ff_yuv2nv21cX_avx2(enum AVPixelFormat format, const uint8_t *dither,
;                         const int16_t *filter, int filterSize,
;                         const int16_t **u, const int16_t **v,
;                         uint8_t *dst, int dstWidth)
;-----------------------------------------------------------------------------

%if ARCH_X86_64
%macro yuv2nv12cX_fn 1
cglobal %1cX, 8, 12, 13, tmp1, dither, filter, filterSize, u, v, dst, dstWidth, x, j, tmp2, fsize2
    test    dstWidthd, dstWidthd
    jle     .ret

    ; Build 16-wide paired-lane dither vectors matching yuv2nv12cX_c:
    ;   U_lo = [d0,d1,d2,d3 | d0,d1,d2,d3] << 12,  U_hi = [d4,d5,d6,d7 | d4,d5,d6,d7] << 12
    ;   V_lo = [d3,d4,d5,d6 | d3,d4,d5,d6] << 12,  V_hi = [d7,d0,d1,d2 | d7,d0,d1,d2] << 12
    mov     tmp1q, qword [ditherq]
    movq    xm0, tmp1q
    pmovzxbd m0, xm0
    pslld   m0, 12
    vperm2i128 m1, m0, m0, 0x11
    vperm2i128 m0, m0, m0, 0x00

    ror     tmp1q, 24
    movq    xm2, tmp1q
    pmovzxbd m2, xm2
    pslld   m2, 12
    vperm2i128 m3, m2, m2, 0x11
    vperm2i128 m2, m2, m2, 0x00

    mova    m12, [pb_%{1}_interleave]
    mov     fsize2d, filterSized
    and     fsize2d, ~1
    xor     xq, xq

.outer:
    mova    m8,  m0                         ; U_lo: px 0..3 | 8..11
    mova    m9,  m1                         ; U_hi: px 4..7 | 12..15
    mova    m10, m2                         ; V_lo: px 0..3 | 8..11
    mova    m11, m3                         ; V_hi: px 4..7 | 12..15
    xor     jq, jq
    cmp     jd, fsize2d
    jge     .odd_tap

.inner2:
    vpbroadcastd m4, [filterq + jq*2]       ; packed (f_j, f_{j+1})

    mov     tmp1q, [uq + jq*8]
    mov     tmp2q, [uq + jq*8 + 8]
    movu    m5, [tmp1q + xq*2]
    movu    m6, [tmp2q + xq*2]
    punpcklwd m7, m5, m6
    punpckhwd m5, m5, m6
    pmaddwd m7, m4
    pmaddwd m5, m4
    paddd   m8, m7
    paddd   m9, m5

    mov     tmp1q, [vq + jq*8]
    mov     tmp2q, [vq + jq*8 + 8]
    movu    m5, [tmp1q + xq*2]
    movu    m6, [tmp2q + xq*2]
    punpcklwd m7, m5, m6
    punpckhwd m5, m5, m6
    pmaddwd m7, m4
    pmaddwd m5, m4
    paddd   m10, m7
    paddd   m11, m5

    add     jq, 2
    cmp     jd, fsize2d
    jl      .inner2

.odd_tap:
    cmp     jd, filterSized
    jge     .finish_px
    movzx   tmp1d, word [filterq + jq*2]    ; low16 = signed f_last, high16 = 0
    movd    xm4, tmp1d
    vpbroadcastd m4, xm4
    pxor    m6, m6

    mov     tmp1q, [uq + jq*8]
    movu    m5, [tmp1q + xq*2]
    punpcklwd m7, m5, m6
    punpckhwd m5, m5, m6
    pmaddwd m7, m4
    pmaddwd m5, m4
    paddd   m8, m7
    paddd   m9, m5

    mov     tmp1q, [vq + jq*8]
    movu    m5, [tmp1q + xq*2]
    punpcklwd m7, m5, m6
    punpckhwd m5, m5, m6
    pmaddwd m7, m4
    pmaddwd m5, m4
    paddd   m10, m7
    paddd   m11, m5

.finish_px:
    psrad   m8,  19
    psrad   m9,  19
    psrad   m10, 19
    psrad   m11, 19

    ; packssdw (int32 -> int16 sat) + packuswb (int16 -> uint8 sat) clips to [0..255] exactly
    packssdw m8,  m8,  m9                   ; lane0: U0..7 (w), lane1: U8..15 (w)
    packssdw m10, m10, m11                  ; lane0: V0..7 (w), lane1: V8..15 (w)
    packuswb m8,  m8,  m10                  ; lane0: U0..7 V0..7 (b), lane1: U8..15 V8..15 (b)
    pshufb  m8,  m12                        ; lane0: interleaved 0..7, lane1: interleaved 8..15

    lea     tmp1d, [xq + 16]
    cmp     tmp1d, dstWidthd
    jg      .tail
    movu    [dstq], m8
    add     dstq, 32
    add     xq, 16
    cmp     xd, dstWidthd
    jl      .outer
    RET

.tail:
    sub     dstWidthd, xd
    test    dstWidthd, 8
    jz      .rem4
    movu    [dstq], xm8
    vextracti128 xm8, m8, 1
    add     dstq, 16
.rem4:
    test    dstWidthd, 4
    jz      .rem2
    movq    [dstq], xm8
    psrldq  xm8, 8
    add     dstq, 8
.rem2:
    test    dstWidthd, 2
    jz      .rem1
    movd    [dstq], xm8
    psrldq  xm8, 4
    add     dstq, 4
.rem1:
    test    dstWidthd, 1
    jz      .ret
    pextrw  [dstq], xm8, 0
.ret:
    RET
%endmacro

%if HAVE_AVX2_EXTERNAL
INIT_YMM avx2
yuv2nv12cX_fn yuv2nv12
yuv2nv12cX_fn yuv2nv21
%endif
%endif ; ARCH_X86_64

;-----------------------------------------------------------------------------
; planar grb yuv2anyX functions
; void ff_yuv2<gbr_format>_full_X_<opt>(SwsInternal *c, const int16_t *lumFilter,
;                                       const int16_t **lumSrcx, int lumFilterSize,
;                                       const int16_t *chrFilter, const int16_t **chrUSrcx,
;                                       const int16_t **chrVSrcx, int chrFilterSize,
;                                       const int16_t **alpSrcx, uint8_t **dest,
;                                       int dstW, int y)
;-----------------------------------------------------------------------------

%if ARCH_X86_64
struc SwsInternal
    .padding:           resb 40348 ; offsetof(SwsInternal, yuv2rgb_y_offset)
    .yuv2rgb_y_offset:  resd 1
    .yuv2rgb_y_coeff:   resd 1
    .yuv2rgb_v2r_coeff: resd 1
    .yuv2rgb_v2g_coeff: resd 1
    .yuv2rgb_u2g_coeff: resd 1
    .yuv2rgb_u2b_coeff: resd 1
endstruc

%define R m0
%define G m1
%define B m2
%define A m3

%define Y m4
%define U m5
%define V m6

; Clip a signed integer to an unsigned power of two range.
; av_clip_uintp2
; 1 - dest
; 2 - bit position to clip at
%macro CLIPP2 2
    ; (~a) >> 31 & ((1<<p) - 1);
    pcmpeqb m4, m4
    pxor m4, %1
    psrad m4, 31
    movu m5, [pd_yuv2gbrp16_upper%2]
    pand m4, m5

    ; (a & ~((1<<p) - 1)) == 0
    pandn m5, %1
    pxor m6, m6
    pcmpeqd m5, m6
%if cpuflag(avx2)
    vpblendvb %1, m4, %1, m5
%else
    pxor %1, m4
    pand %1, m5
    pxor %1, m4
%endif
%endmacro

; 1 - dest
; 2 - source
%macro LOAD16 2
    %if cpuflag(avx2)
        movu xm%1, %2
        vpmovsxwd m%1, xm%1
    %elif cpuflag(sse4)
        movsd m%1, %2
        pmovsxwd m%1, m%1
    %else
        movsd m%1, %2
        punpcklwd m%1, m%1
        psrad m%1, 16 ; sign extend
    %endif
%endmacro

; 1 - dest
; 2 - source
; 3 - depth
%macro LOAD_PIXELS 3
    mov ptrq, [%2 + jq*8]
%if %3 >= 16
    movu m%1, [ptrq + xq*4]
%else
    LOAD16 %1, [ptrq + xq*2]
%endif
%endmacro

; 1 - dest
; 2 - source
%macro STORE8 2
    mov ptrq, %1
    %if mmsize > 16
        pshufb m%2, [pb_pack_shuffle8]
        vextractf128 xm4, m%2, 1
        por xm%2, xm4
        movq [ptrq + xq], xm%2
    %else
        %if cpuflag(sse4)
            pshufb m%2, [pb_pack_shuffle8]
        %else
            psrldq m4, m%2, 3
            por m%2, m4
            psrldq m4, m%2, 6
            por m%2, m4
        %endif
        movd [ptrq + xq], m%2
    %endif
%endmacro

; 1 - dest
; 2 - source
; 3 - is big endian
%macro STORE16 3
    mov ptrq, %1
    %if mmsize > 16
        %if %3 ; bigendian
            pshufb m%2, [pb_pack_shuffle16be]
        %else
            pshufb m%2, [pb_pack_shuffle16le]
        %endif
        vpermq m%2, m%2, (3 << 6 | 0 << 4 | 3 << 2 | 0 << 0)
        movu [ptrq + xq*2], xm%2
    %else
        %if cpuflag(sse4) && %3 ; bigendian
            pshufb m%2, [pb_pack_shuffle16be]
        %elif cpuflag(sse4)
            pshufb m%2, [pb_pack_shuffle16le]
        %else
            pshuflw m%2, m%2, (1 << 6 | 1 << 4 | 2 << 2 | 0 << 0)
            pshufhw m%2, m%2, (1 << 6 | 1 << 4 | 2 << 2 | 0 << 0)
            pshufd  m%2, m%2, (3 << 6 | 3 << 4 | 2 << 2 | 0 << 0)
            %if %3 ; bigendian
                psrlw  m4, m%2, 8
                psllw  m%2, 8
                por m%2, m4
            %endif
        %endif
        movq [ptrq + xq*2], m%2
    %endif
%endmacro

%macro SWAP32 1
%if mmsize > 16 || cpuflag(sse4)
    pshufb m%1, [pb_shuffle32be]
%else
    psrlw  m4, m%1, 8
    psllw  m%1, 8
    por m%1, m4
    pshuflw m%1, m%1, (2 << 6 | 3 << 4 | 0 << 2 | 1 << 0)
    pshufhw m%1, m%1, (2 << 6 | 3 << 4 | 0 << 2 | 1 << 0)
%endif
%endmacro

; 1 - dest
; 2 - source
; 3 - depth
; 4 - is big endian
%macro STORE_PIXELS 4
%if %3 > 16
    %if %4
        SWAP32 %2
    %endif
    mov ptrq, %1
    movu [ptrq + xq*4], m%2
%elif %3 > 8
    STORE16 %1, %2, %4
%else
    STORE8 %1, %2
%endif
%endmacro

%macro PMULLO 3
%if cpuflag(sse4) || mmsize > 16
    pmulld %1, %2, %3
%else
    %ifidni %1, %2
    %else
        mova %1, %2
    %endif
    pshufd m7, %1, (2 << 6 | 3 << 4 | 0 << 2 | 1 << 0) ; 0xb1
    pshufd m8, %3, (2 << 6 | 3 << 4 | 0 << 2 | 1 << 0) ; 0xb1
    pmuludq m7, m8
    pshufd  m7, m7, (3 << 6 | 1 << 4 | 2 << 2 | 0 << 0) ; 0xd8
    pmuludq %1, %3
    pshufd  %1, %1, (3 << 6 | 1 << 4 | 2 << 2 | 0 << 0) ; 0xd8
    punpckldq %1, m7
%endif
%endmacro

; 1 - name
; 2 - depth
; 3 - has alpha
; 3 - is big endian
; 5 - is float
%macro yuv2gbrp_fn 5
%define DEPTH %2
%define HAS_ALPHA %3
%define IS_BE %4
%define FLOAT %5
%define SH (22 + 8 - DEPTH)

%if DEPTH >= 16
    %define RGB_SHIFT 14
    %define A_SHIFT 14
%elif 22 != SH
    %define RGB_SHIFT SH
    %define A_SHIFT (SH-3)
%else
    %define RGB_SHIFT 22
    %define A_SHIFT 19
%endif

%if DEPTH >= 16
    %define YUV_SHIFT 14
    %define Y_START  m9
    %define Y_ROUND [pd_yuv2gbrp16_round13]
    %define UV_START m9
    %define A_START  m9
    %define A_CLIP2P 30
%else
    %define YUV_SHIFT 10
    %define Y_START  [pd_yuv2gbrp_y_start]
    %define Y_ROUND  m9
    %define UV_START [pd_yuv2gbrp_uv_start]
    %define A_START  [pd_yuv2gbrp_a_start]
    %define A_CLIP2P 27
%endif

cglobal yuv2%1_full_X, 12, 14, 16, ptr, lumFilter, lumSrcx, lumFilterSize, chrFilter, chrUSrcx, chrVSrcx, chrFilterSize, alpSrcx, dest, dstW, y, x, j
    VBROADCASTSS m10, dword [ptrq + SwsInternal.yuv2rgb_y_offset]
    VBROADCASTSS m11, dword [ptrq + SwsInternal.yuv2rgb_y_coeff]
    VBROADCASTSS m12, dword [ptrq + SwsInternal.yuv2rgb_v2r_coeff]
    VBROADCASTSS m13, dword [ptrq + SwsInternal.yuv2rgb_v2g_coeff]
    VBROADCASTSS m14, dword [ptrq + SwsInternal.yuv2rgb_u2g_coeff]
    VBROADCASTSS m15, dword [ptrq + SwsInternal.yuv2rgb_u2b_coeff]

%if DEPTH >= 16
    movu m9, [pd_yuv2gbrp16_start]
%else
    mov xq, (1 << (SH-1))
    movq xm9, xq
    VBROADCASTSS m9, xm9
%endif
    xor xq, xq

    %%loop_x:
        movu Y, Y_START
        movu U, UV_START
        movu V, UV_START

        xor jq, jq
        %%loop_luma:
            movsx ptrd, word [lumFilterq + jq*2]
            movd xm0, ptrd
            VBROADCASTSS m0, xm0
            LOAD_PIXELS 1, lumSrcxq, DEPTH
            PMULLO m1, m1, m0
            paddd Y, m1
            inc jd
            cmp jd, lumFilterSized
            jl %%loop_luma

%if HAS_ALPHA
        cmp alpSrcxq, 0
        je %%skip_alpha_load
            xor jq, jq
            movu A, A_START
            %%loop_alpha:
                movsx ptrd, word [lumFilterq + jq*2]
                movd xm0, ptrd
                VBROADCASTSS m0, xm0
                LOAD_PIXELS 1, alpSrcxq, DEPTH
                PMULLO m1, m1, m0
                paddd A, m1
                inc jd
                cmp jd, lumFilterSized
                jl %%loop_alpha
%if DEPTH >= 16
            psrad A, 1
            paddd A, [pd_yuv2gbrp16_a_offset]
%endif
        %%skip_alpha_load:
%endif
        xor jq, jq
        %%loop_chr:
            movsx ptrd, word [chrFilterq + jq*2]
            movd xm0, ptrd
            VBROADCASTSS m0, xm0
            LOAD_PIXELS 1, chrUSrcxq, DEPTH
            LOAD_PIXELS 2, chrVSrcxq, DEPTH
            PMULLO m1, m1, m0
            PMULLO m2, m2, m0
            paddd U, m1
            paddd V, m2
            inc jd
            cmp jd, chrFilterSized
            jl %%loop_chr

        psrad Y, YUV_SHIFT
%if  DEPTH >= 16
        paddd Y, [pd_yuv2gbrp16_offset]
%endif
        psrad U, YUV_SHIFT
        psrad V, YUV_SHIFT

        psubd  Y, m10    ; yuv2rgb_y_offset
        PMULLO Y, Y, m11 ; yuv2rgb_y_coeff
        paddd  Y, Y_ROUND

        PMULLO R, V, m12 ; yuv2rgb_v2r_coeff
        PMULLO B, U, m15 ; yuv2rgb_u2b_coeff

        PMULLO U, U, m14 ; yuv2rgb_u2g_coeff
        PMULLO V, V, m13 ; yuv2rgb_v2g_coeff
        paddd G, U, V
        paddd R, Y
        paddd G, Y
        paddd B, Y

%if  DEPTH < 16
        CLIPP2 R, 30
        CLIPP2 G, 30
        CLIPP2 B, 30
%endif

        psrad R, RGB_SHIFT
        psrad G, RGB_SHIFT
        psrad B, RGB_SHIFT

%if  DEPTH >= 16
        paddd R, [pd_yuv2gbrp_debias]
        paddd G, [pd_yuv2gbrp_debias]
        paddd B, [pd_yuv2gbrp_debias]

        CLIPP2 R, 16
        CLIPP2 G, 16
        CLIPP2 B, 16
%endif

%if FLOAT
        cvtdq2ps R, R
        cvtdq2ps G, G
        cvtdq2ps B, B
        mulps R, [pd_65535_invf]
        mulps G, [pd_65535_invf]
        mulps B, [pd_65535_invf]
%endif
        STORE_PIXELS [destq +  0], 1, DEPTH, IS_BE ; G
        STORE_PIXELS [destq +  8], 2, DEPTH, IS_BE ; B
        STORE_PIXELS [destq + 16], 0, DEPTH, IS_BE ; R

%if HAS_ALPHA
        cmp alpSrcxq, 0
        je %%skip_alpha_store
            CLIPP2 A, A_CLIP2P
            psrad A, A_SHIFT
%if FLOAT
            cvtdq2ps A, A
            mulps A, [pd_65535_invf]
%endif
            STORE_PIXELS [destq + 24], 3, DEPTH, IS_BE
        %%skip_alpha_store:
%endif
        add xq, mmsize/4
        cmp xd, dstWd
        jl %%loop_x

    RET
%endmacro

%macro yuv2gbrp_fn_decl 2
INIT_%1 %2
yuv2gbrp_fn gbrp,        8, 0, 0, 0
yuv2gbrp_fn gbrap,       8, 1, 0, 0
yuv2gbrp_fn gbrp9le,     9, 0, 0, 0
yuv2gbrp_fn gbrp10le,   10, 0, 0, 0
yuv2gbrp_fn gbrap10le,  10, 1, 0, 0
yuv2gbrp_fn gbrp12le,   12, 0, 0, 0
yuv2gbrp_fn gbrap12le,  12, 1, 0, 0
yuv2gbrp_fn gbrp14le,   14, 0, 0, 0
yuv2gbrp_fn gbrp16le,   16, 0, 0, 0
yuv2gbrp_fn gbrap16le,  16, 1, 0, 0
yuv2gbrp_fn gbrpf32le,  32, 0, 0, 1
yuv2gbrp_fn gbrapf32le, 32, 1, 0, 1

yuv2gbrp_fn gbrp9be,     9, 0, 1, 0
yuv2gbrp_fn gbrp10be,   10, 0, 1, 0
yuv2gbrp_fn gbrap10be,  10, 1, 1, 0
yuv2gbrp_fn gbrp12be,   12, 0, 1, 0
yuv2gbrp_fn gbrap12be,  12, 1, 1, 0
yuv2gbrp_fn gbrp14be,   14, 0, 1, 0
yuv2gbrp_fn gbrp16be,   16, 0, 1, 0
yuv2gbrp_fn gbrap16be,  16, 1, 1, 0
yuv2gbrp_fn gbrpf32be,  32, 0, 1, 1
yuv2gbrp_fn gbrapf32be, 32, 1, 1, 1
%endmacro

yuv2gbrp_fn_decl XMM, sse2
yuv2gbrp_fn_decl XMM, sse4

%if HAVE_AVX2_EXTERNAL
yuv2gbrp_fn_decl YMM, avx2

;-----------------------------------------------------------------------------
; AVX2 full-chroma packed 32-bit RGB writers (opaque alpha, 100% bit-exact
; with yuv2rgb_full_{X,2,1}_c_template, paired-tap vpmaddwd + bounded tail).
;-----------------------------------------------------------------------------
%macro YUV_TO_PACKED32_MATRIX 1 ; format: bgrx | rgbx | xbgr | xrgb
    psubd   m4, m10                         ; Y - y_offset
    pmulld  m4, m4, m11                     ; (Y - y_offset) * y_coeff
    paddd   m4, m9                          ; L = ... + (1 << 21)

    pmulld  m0, m6, m12                     ; V * v2r
    pmulld  m2, m5, m15                     ; U * u2b
    pmulld  m5, m5, m14                     ; U * u2g
    pmulld  m6, m6, m13                     ; V * v2g
    paddd   m1, m5, m6
    paddd   m0, m4                          ; R
    paddd   m1, m4                          ; G
    paddd   m2, m4                          ; B

    pmaxsd  m0, m7
    pminsd  m0, m8
    pmaxsd  m1, m7
    pminsd  m1, m8
    pmaxsd  m2, m7
    pminsd  m2, m8

    psrld   m0, 22                          ; R in 0..255
    psrld   m1, 22                          ; G in 0..255
    psrld   m2, 22                          ; B in 0..255

%ifidni %1, bgrx
    pslld   m1, 8
    pslld   m0, 16
    por     m2, m1
    por     m0, [pd_ff000000]
    por     m0, m2
%elifidni %1, rgbx
    pslld   m1, 8
    pslld   m2, 16
    por     m0, m1
    por     m2, [pd_ff000000]
    por     m0, m2
%elifidni %1, xbgr
    pslld   m2, 8
    pslld   m1, 16
    pslld   m0, 24
    por     m2, [pd_255]
    por     m0, m1
    por     m0, m2
%elifidni %1, xrgb
    pslld   m0, 8
    pslld   m1, 16
    pslld   m2, 24
    por     m0, [pd_255]
    por     m0, m1
    por     m0, m2
%endif
%endmacro

%macro PACKED32_BOUNDED_TAIL 2 ; dest_reg, count_reg (1..7 pixels in m0)
    test    %{2}d, 4
    jz      %%rem2
    movu    [%{1}q], xm0
    vextracti128 xm0, m0, 1
    add     %{1}q, 16
%%rem2:
    test    %{2}d, 2
    jz      %%rem1
    movq    [%{1}q], xm0
    psrldq  xm0, 8
    add     %{1}q, 8
%%rem1:
    test    %{2}d, 1
    jz      %%done
    movd    [%{1}q], xm0
%%done:
    RET
%endmacro

%macro YUV2PACKED32_FULL_X_FN 1 ; bgrx | rgbx | xbgr | xrgb
INIT_YMM avx2
cglobal yuv2%{1}32_full_X, 12, 14, 16, ptr, lumFilter, lumSrcx, lumFilterSize, chrFilter, chrUSrcx, chrVSrcx, chrFilterSize, ptr2, dest, dstW, fsize2, x, j
    test    dstWd, dstWd
    jle     .ret

    VBROADCASTSS m10, dword [ptrq + SwsInternal.yuv2rgb_y_offset]
    VBROADCASTSS m11, dword [ptrq + SwsInternal.yuv2rgb_y_coeff]
    VBROADCASTSS m12, dword [ptrq + SwsInternal.yuv2rgb_v2r_coeff]
    VBROADCASTSS m13, dword [ptrq + SwsInternal.yuv2rgb_v2g_coeff]
    VBROADCASTSS m14, dword [ptrq + SwsInternal.yuv2rgb_u2g_coeff]
    VBROADCASTSS m15, dword [ptrq + SwsInternal.yuv2rgb_u2b_coeff]

    pxor    m7, m7
    mova    m8, [pd_yuv2gbrp16_upper30]
    mova    m9, [pd_1shl21]
    xor     xq, xq

.loop_x:
    mova    m4, [pd_yuv2gbrp_y_start]
    mova    m5, [pd_yuv2gbrp_uv_start]
    mova    m6, m5

    mov     fsize2d, lumFilterSized
    and     fsize2d, ~1
    xor     jq, jq
    cmp     jd, fsize2d
    jge     .lum_odd

.lum_pair:
    vpbroadcastd m0, [lumFilterq + jq*2]
    mov     ptrq,  [lumSrcxq + jq*8]
    mov     ptr2q, [lumSrcxq + jq*8 + 8]
    movu    xm1, [ptrq + xq*2]
    movu    xm2, [ptr2q + xq*2]
    punpckhwd xm3, xm1, xm2
    punpcklwd xm1, xm1, xm2
    vinserti128 m1, m1, xm3, 1
    pmaddwd m1, m0
    paddd   m4, m1
    add     jq, 2
    cmp     jd, fsize2d
    jl      .lum_pair

.lum_odd:
    cmp     jd, lumFilterSized
    jge     .chr_start
    movsx   ptrd, word [lumFilterq + jq*2]
    movd    xm0, ptrd
    vpbroadcastd m0, xm0
    mov     ptrq, [lumSrcxq + jq*8]
    movu    xm1, [ptrq + xq*2]
    vpmovsxwd m1, xm1
    pmulld  m1, m1, m0
    paddd   m4, m1

.chr_start:
    mov     fsize2d, chrFilterSized
    and     fsize2d, ~1
    xor     jq, jq
    cmp     jd, fsize2d
    jge     .chr_odd

.chr_pair:
    vpbroadcastd m0, [chrFilterq + jq*2]
    mov     ptrq,  [chrUSrcxq + jq*8]
    mov     ptr2q, [chrUSrcxq + jq*8 + 8]
    movu    xm1, [ptrq + xq*2]
    movu    xm2, [ptr2q + xq*2]
    punpckhwd xm3, xm1, xm2
    punpcklwd xm1, xm1, xm2
    vinserti128 m1, m1, xm3, 1
    pmaddwd m1, m0
    paddd   m5, m1

    mov     ptrq,  [chrVSrcxq + jq*8]
    mov     ptr2q, [chrVSrcxq + jq*8 + 8]
    movu    xm1, [ptrq + xq*2]
    movu    xm2, [ptr2q + xq*2]
    punpckhwd xm3, xm1, xm2
    punpcklwd xm1, xm1, xm2
    vinserti128 m1, m1, xm3, 1
    pmaddwd m1, m0
    paddd   m6, m1

    add     jq, 2
    cmp     jd, fsize2d
    jl      .chr_pair

.chr_odd:
    cmp     jd, chrFilterSized
    jge     .convert
    movsx   ptrd, word [chrFilterq + jq*2]
    movd    xm0, ptrd
    vpbroadcastd m0, xm0
    mov     ptrq, [chrUSrcxq + jq*8]
    movu    xm1, [ptrq + xq*2]
    vpmovsxwd m1, xm1
    pmulld  m1, m1, m0
    paddd   m5, m1
    mov     ptrq, [chrVSrcxq + jq*8]
    movu    xm2, [ptrq + xq*2]
    vpmovsxwd m2, xm2
    pmulld  m2, m2, m0
    paddd   m6, m2

.convert:
    psrad   m4, 10
    psrad   m5, 10
    psrad   m6, 10
    YUV_TO_PACKED32_MATRIX %1

    lea     ptrd, [xq + 8]
    cmp     ptrd, dstWd
    jg      .tail
    movu    [destq + xq*4], m0
    add     xq, 8
    cmp     xd, dstWd
    jl      .loop_x
.ret:
    RET

.tail:
    lea     destq, [destq + xq*4]
    sub     dstWd, xd
    PACKED32_BOUNDED_TAIL dest, dstW
%endmacro

%macro YUV2PACKED32_FULL_2_FN 1 ; bgrx | rgbx | xbgr | xrgb
INIT_YMM avx2
cglobal yuv2%{1}32_full_2, 9, 13, 16, 16, ptr, lumSrc, chrUSrc, chrVSrc, tmp, dest, dstW, yalpha, uvalpha, x, lum1, u1, v1
    test    dstWd, dstWd
    jle     .ret

    VBROADCASTSS m10, dword [ptrq + SwsInternal.yuv2rgb_y_offset]
    VBROADCASTSS m11, dword [ptrq + SwsInternal.yuv2rgb_y_coeff]
    VBROADCASTSS m12, dword [ptrq + SwsInternal.yuv2rgb_v2r_coeff]
    VBROADCASTSS m13, dword [ptrq + SwsInternal.yuv2rgb_v2g_coeff]
    VBROADCASTSS m14, dword [ptrq + SwsInternal.yuv2rgb_u2g_coeff]
    VBROADCASTSS m15, dword [ptrq + SwsInternal.yuv2rgb_u2b_coeff]

    mov     tmpd, 4096
    sub     tmpd, yalphad
    shl     yalphad, 16
    or      tmpd, yalphad
    mov     [rsp + 0], tmpd                 ; (4096-yalpha) | (yalpha<<16)

    mov     tmpd, 4096
    sub     tmpd, uvalphad
    shl     uvalphad, 16
    or      tmpd, uvalphad
    mov     [rsp + 4], tmpd                 ; (4096-uvalpha) | (uvalpha<<16)

    mov     ptrq,    [lumSrcq]              ; lum0
    mov     lum1q,   [lumSrcq + 8]          ; lum1
    mov     lumSrcq, [chrUSrcq]             ; u0
    mov     u1q,     [chrUSrcq + 8]         ; u1
    mov     chrUSrcq,[chrVSrcq]             ; v0
    mov     v1q,     [chrVSrcq + 8]         ; v1

    pxor    m7, m7
    mova    m8, [pd_yuv2gbrp16_upper30]
    mova    m9, [pd_1shl21]
    xor     xq, xq

.loop_x:
    vpbroadcastd m0, [rsp + 0]
    movu    xm1, [ptrq + xq*2]
    movu    xm2, [lum1q + xq*2]
    punpckhwd xm3, xm1, xm2
    punpcklwd xm1, xm1, xm2
    vinserti128 m1, m1, xm3, 1
    pmaddwd m4, m1, m0
    psrad   m4, 10

    vpbroadcastd m0, [rsp + 4]
    movu    xm1, [lumSrcq + xq*2]
    movu    xm2, [u1q + xq*2]
    punpckhwd xm3, xm1, xm2
    punpcklwd xm1, xm1, xm2
    vinserti128 m1, m1, xm3, 1
    pmaddwd m5, m1, m0
    paddd   m5, [pd_neg_128shl19]
    psrad   m5, 10

    movu    xm1, [chrUSrcq + xq*2]
    movu    xm2, [v1q + xq*2]
    punpckhwd xm3, xm1, xm2
    punpcklwd xm1, xm1, xm2
    vinserti128 m1, m1, xm3, 1
    pmaddwd m6, m1, m0
    paddd   m6, [pd_neg_128shl19]
    psrad   m6, 10

    YUV_TO_PACKED32_MATRIX %1

    lea     tmpd, [xq + 8]
    cmp     tmpd, dstWd
    jg      .tail
    movu    [destq + xq*4], m0
    add     xq, 8
    cmp     xd, dstWd
    jl      .loop_x
.ret:
    RET

.tail:
    lea     destq, [destq + xq*4]
    sub     dstWd, xd
    PACKED32_BOUNDED_TAIL dest, dstW
%endmacro

%macro YUV2PACKED32_FULL_1_FN 1 ; bgrx | rgbx | xbgr | xrgb
INIT_YMM avx2
cglobal yuv2%{1}32_full_1, 8, 12, 16, 16, ptr, lum0, chrUSrc, chrVSrc, v1, dest, dstW, uvalpha, x, u0, v0, u1
    test    dstWd, dstWd
    jle     .ret

    VBROADCASTSS m10, dword [ptrq + SwsInternal.yuv2rgb_y_offset]
    VBROADCASTSS m11, dword [ptrq + SwsInternal.yuv2rgb_y_coeff]
    VBROADCASTSS m12, dword [ptrq + SwsInternal.yuv2rgb_v2r_coeff]
    VBROADCASTSS m13, dword [ptrq + SwsInternal.yuv2rgb_v2g_coeff]
    VBROADCASTSS m14, dword [ptrq + SwsInternal.yuv2rgb_u2g_coeff]
    VBROADCASTSS m15, dword [ptrq + SwsInternal.yuv2rgb_u2b_coeff]

    mov     u0q, [chrUSrcq]
    mov     v0q, [chrVSrcq]
    pxor    m7, m7
    mova    m8, [pd_yuv2gbrp16_upper30]
    mova    m9, [pd_1shl21]
    xor     xq, xq

    test    uvalphad, uvalphad
    jnz     .interp_uv

.loop_x0:
    movu    xm4, [lum0q + xq*2]
    vpmovsxwd m4, xm4
    pslld   m4, 2
    movu    xm5, [u0q + xq*2]
    vpmovsxwd m5, xm5
    psubd   m5, [pd_128shl7]
    pslld   m5, 2
    movu    xm6, [v0q + xq*2]
    vpmovsxwd m6, xm6
    psubd   m6, [pd_128shl7]
    pslld   m6, 2

    YUV_TO_PACKED32_MATRIX %1

    lea     ptrd, [xq + 8]
    cmp     ptrd, dstWd
    jg      .tail
    movu    [destq + xq*4], m0
    add     xq, 8
    cmp     xd, dstWd
    jl      .loop_x0
    RET

.interp_uv:
    mov     u1q, [chrUSrcq + 8]
    mov     v1q, [chrVSrcq + 8]
    mov     ptrd, 4096
    sub     ptrd, uvalphad
    shl     uvalphad, 16
    or      ptrd, uvalphad
    mov     [rsp + 0], ptrd

.loop_x1:
    movu    xm4, [lum0q + xq*2]
    vpmovsxwd m4, xm4
    pslld   m4, 2

    vpbroadcastd m0, [rsp + 0]
    movu    xm1, [u0q + xq*2]
    movu    xm2, [u1q + xq*2]
    punpckhwd xm3, xm1, xm2
    punpcklwd xm1, xm1, xm2
    vinserti128 m1, m1, xm3, 1
    pmaddwd m5, m1, m0
    paddd   m5, [pd_neg_128shl19]
    psrad   m5, 10

    movu    xm1, [v0q + xq*2]
    movu    xm2, [v1q + xq*2]
    punpckhwd xm3, xm1, xm2
    punpcklwd xm1, xm1, xm2
    vinserti128 m1, m1, xm3, 1
    pmaddwd m6, m1, m0
    paddd   m6, [pd_neg_128shl19]
    psrad   m6, 10

    YUV_TO_PACKED32_MATRIX %1

    lea     ptrd, [xq + 8]
    cmp     ptrd, dstWd
    jg      .tail
    movu    [destq + xq*4], m0
    add     xq, 8
    cmp     xd, dstWd
    jl      .loop_x1
.ret:
    RET

.tail:
    lea     destq, [destq + xq*4]
    sub     dstWd, xd
    PACKED32_BOUNDED_TAIL dest, dstW
%endmacro

YUV2PACKED32_FULL_X_FN bgrx
YUV2PACKED32_FULL_X_FN rgbx
YUV2PACKED32_FULL_X_FN xbgr
YUV2PACKED32_FULL_X_FN xrgb

YUV2PACKED32_FULL_2_FN bgrx
YUV2PACKED32_FULL_2_FN rgbx
YUV2PACKED32_FULL_2_FN xbgr
YUV2PACKED32_FULL_2_FN xrgb

YUV2PACKED32_FULL_1_FN bgrx
YUV2PACKED32_FULL_1_FN rgbx
YUV2PACKED32_FULL_1_FN xbgr
YUV2PACKED32_FULL_1_FN xrgb

;-----------------------------------------------------------------------------
; AVX2 P010LE vertical scalers (l1, lX, cX) & unscaled YUV420P10LE->P010LE
;-----------------------------------------------------------------------------
INIT_YMM avx2
cglobal yuv2p010l1_le, 3, 5, 4, src, dst, dstW, x, tmp
    test    dstWd, dstWd
    jle     .ret
    pxor    m1, m1
    mova    m2, [pw_16_ymm]
    mova    m3, [pw_1023]
    xor     xq, xq
.loop:
    movu    m0, [srcq + xq*2]
    paddsw  m0, m2
    psraw   m0, 5
    pmaxsw  m0, m1
    pminsw  m0, m3
    psllw   m0, 6
    lea     tmpd, [xq + 16]
    cmp     tmpd, dstWd
    jg      .tail
    movu    [dstq + xq*2], m0
    add     xq, 16
    cmp     xd, dstWd
    jl      .loop
.ret:
    RET
.tail:
    lea     dstq, [dstq + xq*2]
    sub     dstWd, xd
    test    dstWd, 8
    jz      .rem4
    movu    [dstq], xm0
    vextracti128 xm0, m0, 1
    add     dstq, 16
.rem4:
    test    dstWd, 4
    jz      .rem2
    movq    [dstq], xm0
    psrldq  xm0, 8
    add     dstq, 8
.rem2:
    test    dstWd, 2
    jz      .rem1
    movd    [dstq], xm0
    psrldq  xm0, 4
    add     dstq, 4
.rem1:
    test    dstWd, 1
    jz      .ret
    pextrw  [dstq], xm0, 0
    RET

INIT_YMM avx2
cglobal yuv2p010lX_le, 5, 10, 10, filter, filterSize, src, dst, dstW, x, j, tmp1, tmp2, fsize2
    test    dstWd, dstWd
    jle     .ret
    mova    m0, [pd_65536]
    pxor    m8, m8
    mova    m9, [pd_1023]
    mov     fsize2d, filterSized
    and     fsize2d, ~1
    xor     xq, xq
.outer:
    mova    m2, m0
    xor     jq, jq
    cmp     jd, fsize2d
    jge     .odd
.inner2:
    vpbroadcastd m4, [filterq + jq*2]
    mov     tmp1q, [srcq + jq*8]
    mov     tmp2q, [srcq + jq*8 + 8]
    movu    xm5, [tmp1q + xq*2]
    movu    xm6, [tmp2q + xq*2]
    punpckhwd xm7, xm5, xm6
    punpcklwd xm5, xm5, xm6
    vinserti128 m5, m5, xm7, 1
    pmaddwd m5, m4
    paddd   m2, m5
    add     jq, 2
    cmp     jd, fsize2d
    jl      .inner2
.odd:
    cmp     jd, filterSized
    jge     .finish
    movsx   tmp1d, word [filterq + jq*2]
    movd    xm4, tmp1d
    vpbroadcastd m4, xm4
    mov     tmp1q, [srcq + jq*8]
    movu    xm5, [tmp1q + xq*2]
    vpmovsxwd m5, xm5
    pmulld  m5, m5, m4
    paddd   m2, m5
.finish:
    psrad   m2, 17
    pmaxsd  m2, m8
    pminsd  m2, m9
    pslld   m2, 6
    packusdw m2, m2, m2
    vpermq  m2, m2, 0xD8
    lea     tmp1d, [xq + 8]
    cmp     tmp1d, dstWd
    jg      .tail
    movu    [dstq + xq*2], xm2
    add     xq, 8
    cmp     xd, dstWd
    jl      .outer
.ret:
    RET
.tail:
    lea     dstq, [dstq + xq*2]
    sub     dstWd, xd
    test    dstWd, 4
    jz      .rem2
    movq    [dstq], xm2
    psrldq  xm2, 8
    add     dstq, 8
.rem2:
    test    dstWd, 2
    jz      .rem1
    movd    [dstq], xm2
    psrldq  xm2, 4
    add     dstq, 4
.rem1:
    test    dstWd, 1
    jz      .ret
    pextrw  [dstq], xm2, 0
    RET

INIT_YMM avx2
cglobal yuv2p010cX_le, 8, 12, 11, tmp1, dither, filter, filterSize, u, v, dst, dstW, x, j, tmp2, fsize2
    test    dstWd, dstWd
    jle     .ret
    mova    m0, [pd_65536]
    pxor    m9, m9
    mova    m10, [pd_1023]
    mov     fsize2d, filterSized
    and     fsize2d, ~1
    xor     xq, xq
.outer:
    mova    m2, m0
    mova    m3, m0
    xor     jq, jq
    cmp     jd, fsize2d
    jge     .odd
.inner2:
    vpbroadcastd m4, [filterq + jq*2]
    mov     tmp1q, [uq + jq*8]
    mov     tmp2q, [uq + jq*8 + 8]
    movu    xm5, [tmp1q + xq*2]
    movu    xm6, [tmp2q + xq*2]
    punpckhwd xm7, xm5, xm6
    punpcklwd xm5, xm5, xm6
    vinserti128 m5, m5, xm7, 1
    pmaddwd m5, m4
    paddd   m2, m5

    mov     tmp1q, [vq + jq*8]
    mov     tmp2q, [vq + jq*8 + 8]
    movu    xm5, [tmp1q + xq*2]
    movu    xm6, [tmp2q + xq*2]
    punpckhwd xm7, xm5, xm6
    punpcklwd xm5, xm5, xm6
    vinserti128 m5, m5, xm7, 1
    pmaddwd m5, m4
    paddd   m3, m5

    add     jq, 2
    cmp     jd, fsize2d
    jl      .inner2
.odd:
    cmp     jd, filterSized
    jge     .finish
    movsx   tmp1d, word [filterq + jq*2]
    movd    xm4, tmp1d
    vpbroadcastd m4, xm4
    mov     tmp1q, [uq + jq*8]
    movu    xm5, [tmp1q + xq*2]
    vpmovsxwd m5, xm5
    pmulld  m5, m5, m4
    paddd   m2, m5
    mov     tmp1q, [vq + jq*8]
    movu    xm6, [tmp1q + xq*2]
    vpmovsxwd m6, xm6
    pmulld  m6, m6, m4
    paddd   m3, m6
.finish:
    psrad   m2, 17
    psrad   m3, 17
    pmaxsd  m2, m9
    pminsd  m2, m10
    pmaxsd  m3, m9
    pminsd  m3, m10
    pslld   m2, 6
    pslld   m3, 6
    packusdw m2, m2, m2
    packusdw m3, m3, m3
    vpermq  m2, m2, 0xD8
    vpermq  m3, m3, 0xD8
    punpckhwd xm4, xm2, xm3
    punpcklwd xm2, xm2, xm3
    vinserti128 m2, m2, xm4, 1
    lea     tmp1d, [xq + 8]
    cmp     tmp1d, dstWd
    jg      .tail
    movu    [dstq + xq*4], m2
    add     xq, 8
    cmp     xd, dstWd
    jl      .outer
.ret:
    RET
.tail:
    lea     dstq, [dstq + xq*4]
    sub     dstWd, xd
    test    dstWd, 4
    jz      .rem2
    movu    [dstq], xm2
    vextracti128 xm2, m2, 1
    add     dstq, 16
.rem2:
    test    dstWd, 2
    jz      .rem1
    movq    [dstq], xm2
    psrldq  xm2, 8
    add     dstq, 8
.rem1:
    test    dstWd, 1
    jz      .ret
    movd    [dstq], xm2
    RET

; void ff_p010_shift_y_avx2(uint16_t *dst, const uint16_t *src, int w16, int shift)
INIT_YMM avx2
cglobal p010_shift_y, 4, 5, 2, dst, src, w16, shift, x
    movd    xm1, shiftd
    xor     xq, xq
    cmp     xd, w16d
    jge     .ret
.loop:
    movu    m0, [srcq + xq*2]
    psllw   m0, m0, xm1
    movu    [dstq + xq*2], m0
    add     xq, 16
    cmp     xd, w16d
    jl      .loop
.ret:
    RET

; void ff_p010_interleave_uv_avx2(uint16_t *dst, const uint16_t *srcU,
;                                 const uint16_t *srcV, int w16, int shiftU, int shiftV)
INIT_YMM avx2
cglobal p010_interleave_uv, 6, 7, 6, dst, srcU, srcV, w16, shiftU, shiftV, x
    movd    xm4, shiftUd
    movd    xm5, shiftVd
    xor     xq, xq
    cmp     xd, w16d
    jge     .ret
.loop:
    movu    m0, [srcUq + xq*2]
    movu    m1, [srcVq + xq*2]
    psllw   m0, m0, xm4
    psllw   m1, m1, xm5
    punpcklwd m2, m0, m1                    ; lo0..3 | lo8..11
    punpckhwd m3, m0, m1                    ; lo4..7 | lo12..15
    vperm2i128 m0, m2, m3, 0x20             ; pairs 0..7
    vperm2i128 m1, m2, m3, 0x31             ; pairs 8..15
    movu    [dstq + xq*4], m0
    movu    [dstq + xq*4 + 32], m1
    add     xq, 16
    cmp     xd, w16d
    jl      .loop
.ret:
    RET

;-----------------------------------------------------------------------------
;-----------------------------------------------------------------------------
; Fused pure-AVX2 half-chroma vertical filter + exact RGB32 output (16 px/iter)
; Mirrors ff_yuv2rgb_c_init_tables() y_table32[] integer math bit-for-bit with
; zero LUT memory lookups or intermediate stack buffers.
;-----------------------------------------------------------------------------
%macro PACK_RGB32_FROM_012 1 ; bgrx | rgbx | xbgr | xrgb (m0=R, m1=G, m2=B in 0..255)
%ifidni %1, bgrx
    vpslld  m1, m1, 8
    vpslld  m0, m0, 16
    vpor    m2, m2, m1
    vpor    m0, m0, [pd_ff000000]
    vpor    m0, m0, m2
%elifidni %1, rgbx
    vpslld  m1, m1, 8
    vpslld  m2, m2, 16
    vpor    m0, m0, m1
    vpor    m2, m2, [pd_ff000000]
    vpor    m0, m0, m2
%elifidni %1, xbgr
    vpslld  m2, m2, 8
    vpslld  m1, m1, 16
    vpslld  m0, m0, 24
    vpor    m2, m2, [pd_255]
    vpor    m0, m0, m1
    vpor    m0, m0, m2
%elifidni %1, xrgb
    vpslld  m0, m0, 8
    vpslld  m1, m1, 16
    vpslld  m2, m2, 24
    vpor    m0, m0, [pd_255]
    vpor    m0, m0, m1
    vpor    m0, m0, m2
%endif
%endmacro

%macro YUV2PACKED32_HALF_X_FN 1 ; bgrx | rgbx | xbgr | xrgb
INIT_YMM avx2
cglobal yuv2%{1}32_half_X, 10, 14, 15, lumFilter, lumSrc, lumFilterSize, chrFilter, chrUSrc, chrVSrc, chrFilterSize, dest, pairs, params, x, j, tmp1, tmp2
    xor     xq, xq
    cmp     xd, pairsd
    jge     .ret
    vpxor        m10, m10, m10              ; 0
    vmovdqa      m11, [pd_255]              ; 255
    vpbroadcastd m12, [paramsq + 4]         ; cy
    vpbroadcastd m13, [paramsq + 8]         ; baseY
    vmovdqa      m14, [pd_1shl18]           ; 1 << 18

.outer:
    vmovdqa m8, m14                         ; Y[0..7]
    vmovdqa m9, m14                         ; Y[8..15]
    xor     jq, jq
    lea     tmp1d, [jq + 1]
    cmp     tmp1d, lumFilterSized
    jge     .lum_odd
.lum_pair:
    vpbroadcastd m4, [lumFilterq + jq*2]
    mov     tmp1q, [lumSrcq + jq*8]
    mov     tmp2q, [lumSrcq + jq*8 + 8]
    vmovdqu m5, [tmp1q + xq*4]              ; a[0..7] | a[8..15]
    vmovdqu m6, [tmp2q + xq*4]              ; b[0..7] | b[8..15]
    vpunpcklwd m7, m5, m6                   ; a0,b0..a3,b3 | a8,b8..a11,b11
    vpunpckhwd m5, m5, m6                   ; a4,b4..a7,b7 | a12,b12..a15,b15
    vpmaddwd m7, m7, m4
    vpaddd  m8, m8, m7
    vpmaddwd m5, m5, m4
    vpaddd  m9, m9, m5

    add     jq, 2
    lea     tmp1d, [jq + 1]
    cmp     tmp1d, lumFilterSized
    jl      .lum_pair
    ; Restore contiguous order: m8 = Y[0..7], m9 = Y[8..15]
    vperm2i128 m7, m8, m9, 0x20
    vperm2i128 m9, m8, m9, 0x31
    vmovdqa m8, m7
.lum_odd:
    cmp     jd, lumFilterSized
    jge     .lum_done
    movsx   tmp1d, word [lumFilterq + jq*2]
    vmovd   xm4, tmp1d
    vpbroadcastd m4, xm4
    mov     tmp1q, [lumSrcq + jq*8]
    vmovdqu xm5, [tmp1q + xq*4]
    vpmovsxwd m5, xm5
    vpmulld m5, m5, m4
    vpaddd  m8, m8, m5
    vmovdqu xm6, [tmp1q + xq*4 + 16]
    vpmovsxwd m6, xm6
    vpmulld m6, m6, m4
    vpaddd  m9, m9, m6
.lum_done:
    vpsrad  m8, m8, 19                      ; Y[0..7]
    vpsrad  m9, m9, 19                      ; Y[8..15]

    vmovdqa m2, m14                         ; U[0..7]
    vmovdqa m3, m14                         ; V[0..7]
    xor     jq, jq
    lea     tmp1d, [jq + 1]
    cmp     tmp1d, chrFilterSized
    jge     .chr_odd
.chr_pair:
    vpbroadcastd m4, [chrFilterq + jq*2]
    mov     tmp1q, [chrUSrcq + jq*8]
    mov     tmp2q, [chrUSrcq + jq*8 + 8]
    vmovdqu xm5, [tmp1q + xq*2]
    vmovdqu xm6, [tmp2q + xq*2]
    vpunpckhwd xm7, xm5, xm6
    vpunpcklwd xm5, xm5, xm6
    vinserti128 m5, m5, xm7, 1
    vpmaddwd m5, m5, m4
    vpaddd  m2, m2, m5

    mov     tmp1q, [chrVSrcq + jq*8]
    mov     tmp2q, [chrVSrcq + jq*8 + 8]
    vmovdqu xm5, [tmp1q + xq*2]
    vmovdqu xm6, [tmp2q + xq*2]
    vpunpckhwd xm7, xm5, xm6
    vpunpcklwd xm5, xm5, xm6
    vinserti128 m5, m5, xm7, 1
    vpmaddwd m5, m5, m4
    vpaddd  m3, m3, m5

    add     jq, 2
    lea     tmp1d, [jq + 1]
    cmp     tmp1d, chrFilterSized
    jl      .chr_pair
.chr_odd:
    cmp     jd, chrFilterSized
    jge     .chr_done
    movsx   tmp1d, word [chrFilterq + jq*2]
    vmovd   xm4, tmp1d
    vpbroadcastd m4, xm4
    mov     tmp1q, [chrUSrcq + jq*8]
    vmovdqu xm5, [tmp1q + xq*2]
    vpmovsxwd m5, xm5
    vpmulld m5, m5, m4
    vpaddd  m2, m2, m5
    mov     tmp1q, [chrVSrcq + jq*8]
    vmovdqu xm6, [tmp1q + xq*2]
    vpmovsxwd m6, xm6
    vpmulld m6, m6, m4
    vpaddd  m3, m3, m6
.chr_done:
    vpsrad  m2, m2, 19
    vpsrad  m3, m3, 19
    vpmaxsd m2, m2, m10                     ; U_c = av_clip_uint8(U)
    vpminsd m2, m2, m11
    vpmaxsd m3, m3, m10                     ; V_c = av_clip_uint8(V)
    vpminsd m3, m3, m11

    ; Compute exact 8-pair chroma LUT index offsets: dR->m4, dG->m5, dB->m6
    vpbroadcastd m0, [paramsq + 12]         ; crv
    vpmulld m4, m3, m0
    vpsrad  m4, m4, 16
    vpbroadcastd m1, [paramsq + 16]         ; crv_off
    vpaddd  m4, m4, m1

    vpbroadcastd m0, [paramsq + 20]         ; cbu
    vpmulld m6, m2, m0
    vpsrad  m6, m6, 16
    vpbroadcastd m1, [paramsq + 24]         ; cbu_off
    vpaddd  m6, m6, m1

    vpbroadcastd m0, [paramsq + 28]         ; cgu
    vpmulld m5, m2, m0
    vpsrad  m5, m5, 16
    vpbroadcastd m0, [paramsq + 32]         ; cgv
    vpmulld m3, m3, m0
    vpsrad  m3, m3, 16
    vpaddd  m5, m5, m3
    vpbroadcastd m1, [paramsq + 36]         ; cg_off
    vpaddd  m5, m5, m1

    ; Pre-scale dR/dG/dB and Y[0..15] by cy once (algebraically identical to (Y+d)*cy+baseY)
    vpmulld m4, m4, m12                     ; dR * cy
    vpmulld m5, m5, m12                     ; dG * cy
    vpmulld m6, m6, m12                     ; dB * cy
    vpmulld m8, m8, m12
    vpaddd  m8, m8, m13                     ; Y[0..7] * cy + baseY
    vpmulld m9, m9, m12
    vpaddd  m9, m9, m13                     ; Y[8..15] * cy + baseY

    ; Pixels 0..7 (pairs 0..3 duplicated to 8 pixels)
    vpermq     m0, m4, 0x50
    vpunpckldq m0, m0, m0                   ; dR*cy [0,0,1,1,2,2,3,3]
    vpermq     m1, m5, 0x50
    vpunpckldq m1, m1, m1                   ; dG*cy [0,0,1,1,2,2,3,3]
    vpermq     m2, m6, 0x50
    vpunpckldq m2, m2, m2                   ; dB*cy [0,0,1,1,2,2,3,3]

    vpaddd  m0, m0, m8
    vpsrad  m0, m0, 16
    vpmaxsd m0, m0, m10
    vpminsd m0, m0, m11

    vpaddd  m1, m1, m8
    vpsrad  m1, m1, 16
    vpmaxsd m1, m1, m10
    vpminsd m1, m1, m11

    vpaddd  m2, m2, m8
    vpsrad  m2, m2, 16
    vpmaxsd m2, m2, m10
    vpminsd m2, m2, m11

    PACK_RGB32_FROM_012 %1
    vmovdqu [destq + xq*8], m0

    ; Pixels 8..15 (pairs 4..7 duplicated to 8 pixels)
    vpermq     m0, m4, 0xFA
    vpunpckldq m0, m0, m0                   ; dR*cy [4,4,5,5,6,6,7,7]
    vpermq     m1, m5, 0xFA
    vpunpckldq m1, m1, m1                   ; dG*cy [4,4,5,5,6,6,7,7]
    vpermq     m2, m6, 0xFA
    vpunpckldq m2, m2, m2                   ; dB*cy [4,4,5,5,6,6,7,7]

    vpaddd  m0, m0, m9
    vpsrad  m0, m0, 16
    vpmaxsd m0, m0, m10
    vpminsd m0, m0, m11

    vpaddd  m1, m1, m9
    vpsrad  m1, m1, 16
    vpmaxsd m1, m1, m10
    vpminsd m1, m1, m11

    vpaddd  m2, m2, m9
    vpsrad  m2, m2, 16
    vpmaxsd m2, m2, m10
    vpminsd m2, m2, m11

    PACK_RGB32_FROM_012 %1
    vmovdqu [destq + xq*8 + 32], m0

    add     xq, 8
    cmp     xd, pairsd
    jl      .outer
.ret:
    RET
%endmacro

YUV2PACKED32_HALF_X_FN bgrx
YUV2PACKED32_HALF_X_FN rgbx
YUV2PACKED32_HALF_X_FN xbgr
YUV2PACKED32_HALF_X_FN xrgb
%endif

%endif ; ARCH_X86_64
