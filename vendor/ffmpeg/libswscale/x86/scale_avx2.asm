;******************************************************************************
;* x86-optimized horizontal line scaling functions
;* Copyright 2020 Google LLC
;* Copyright (c) 2011 Ronald S. Bultje <rsbultje@gmail.com>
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

swizzle: dd 0, 4, 1, 5, 2, 6, 3, 7
four: times 8 dd 4
pw_4_12: times 8 dw 4, 12
pw_12_4: times 8 dw 12, 4

SECTION .text

;-----------------------------------------------------------------------------
; horizontal line scaling
;
; void hscale8to15_<filterSize>_<opt>
;                   (SwsInternal *c, int16_t *dst,
;                    int dstW, const uint8_t *src,
;                    const int16_t *filter,
;                    const int32_t *filterPos, int filterSize);
;
; Scale one horizontal line. Input is 8-bit width Filter is 14 bits. Output is
; 15 bits (in int16_t). Each output pixel is generated from $filterSize input
; pixels, the position of the first pixel is given in filterPos[nOutputPixel].
;-----------------------------------------------------------------------------

%macro SCALE_FUNC 1
cglobal hscale8to15_%1, 7, 9, 16, pos0, dst, w, srcmem, filter, fltpos, fltsize, count, inner
    pxor m0, m0
    mova m15, [swizzle]
    xor countq, countq
    movsxd wq, wd
%ifidn %1, X4
    mova m14, [four]
    shr fltsized, 2
%endif
    cmp wq, 0x10
    jl .tail_loop
    sub wq, 0x10
.loop:
    movu m1, [fltposq]
    movu m2, [fltposq+32]
%ifidn %1, X4
    pxor m9, m9
    pxor m10, m10
    pxor m11, m11
    pxor m12, m12
    xor innerq, innerq
.innerloop:
%endif
    vpcmpeqd  m13, m13
    vpgatherdd m3,[srcmemq + m1], m13
    vpcmpeqd  m13, m13
    vpgatherdd m4,[srcmemq + m2], m13
    vpunpcklbw m5, m3, m0
    vpunpckhbw m6, m3, m0
    vpunpcklbw m7, m4, m0
    vpunpckhbw m8, m4, m0
    vpmaddwd m5, m5, [filterq]
    vpmaddwd m6, m6, [filterq + 32]
    vpmaddwd m7, m7, [filterq + 64]
    vpmaddwd m8, m8, [filterq + 96]
    add filterq, 0x80
%ifidn %1, X4
    paddd m9, m5
    paddd m10, m6
    paddd m11, m7
    paddd m12, m8
    paddd m1, m14
    paddd m2, m14
    add innerq, 1
    cmp innerq, fltsizeq
    jl .innerloop
    vphaddd m5, m9, m10
    vphaddd m6, m11, m12
%else
    vphaddd m5, m5, m6
    vphaddd m6, m7, m8
%endif
    vpsrad  m5, 7
    vpsrad  m6, 7
    vpackssdw m5, m5, m6
    vpermd m5, m15, m5
    vmovdqu [dstq + countq * 2], m5
    add fltposq, 0x40
    add countq, 0x10
    cmp countq, wq
    jle .loop

    add wq, 0x10
    cmp countq, wq
    jge .end

.tail_loop:
    movu xm1, [fltposq]
%ifidn %1, X4
    pxor xm9, xm9
    pxor xm10, xm10
    xor innerq, innerq
.tail_innerloop:
%endif
    vpcmpeqd  xm13, xm13
    vpgatherdd xm3,[srcmemq + xm1], xm13
    vpunpcklbw xm5, xm3, xm0
    vpunpckhbw xm6, xm3, xm0
    vpmaddwd xm5, xm5, [filterq]
    vpmaddwd xm6, xm6, [filterq + 0x10]
    add filterq, 0x20
%ifidn %1, X4
    paddd xm9, xm5
    paddd xm10, xm6
    paddd xm1, xm14
    add innerq, 1
    cmp innerq, fltsizeq
    jl .tail_innerloop
    vphaddd xm5, xm9, xm10
%else
    vphaddd xm5, xm5, xm6
%endif
    vpsrad  xm5, 7
    vpackssdw xm5, xm5, xm5
    vmovq [dstq + countq * 2], xm5
    add fltposq, 0x10
    add countq, 0x4
    cmp countq, wq
    jl .tail_loop
.end:
RET
%endmacro

%if ARCH_X86_64
%if HAVE_AVX2_EXTERNAL
INIT_YMM avx2
SCALE_FUNC 4
SCALE_FUNC X4

;-----------------------------------------------------------------------------
; High-bit-depth (10/12-bit) horizontal line scaling (AVX2, gather-free)
; Uses the standard unshuffled filter/filterPos layout so zero filter-init
; overhead or SLOW_GATHER penalty is incurred.
;-----------------------------------------------------------------------------
%macro HSCALE_HIGH_4 2 ; %1 = srcBpc (10 or 12), %2 = shift (9 or 11)
cglobal hscale%1to15_4, 6, 9, 8, pos0, dst, w, src, filter, fltpos, pos1, pos2, pos3
    movsxd          wq, wd
    test            wq, wq
    jle .end
    vmovdqa         m7, [swizzle]
    cmp             wq, 16
    jl .tail4

.loop16:
    movsxd       pos0q, dword [fltposq +  0]
    movsxd       pos1q, dword [fltposq +  4]
    movsxd       pos2q, dword [fltposq +  8]
    movsxd       pos3q, dword [fltposq + 12]
    vmovq          xm0, [srcq + pos0q*2]
    vmovhps        xm0, xm0, [srcq + pos1q*2]
    vmovq          xm4, [srcq + pos2q*2]
    vmovhps        xm4, xm4, [srcq + pos3q*2]
    vinserti128     m0, m0, xm4, 1

    movsxd       pos0q, dword [fltposq + 16]
    movsxd       pos1q, dword [fltposq + 20]
    movsxd       pos2q, dword [fltposq + 24]
    movsxd       pos3q, dword [fltposq + 28]
    vmovq          xm1, [srcq + pos0q*2]
    vmovhps        xm1, xm1, [srcq + pos1q*2]
    vmovq          xm5, [srcq + pos2q*2]
    vmovhps        xm5, xm5, [srcq + pos3q*2]
    vinserti128     m1, m1, xm5, 1

    vpmaddwd        m0, m0, [filterq +  0]
    vpmaddwd        m1, m1, [filterq + 32]
    vphaddd         m0, m0, m1

    movsxd       pos0q, dword [fltposq + 32]
    movsxd       pos1q, dword [fltposq + 36]
    movsxd       pos2q, dword [fltposq + 40]
    movsxd       pos3q, dword [fltposq + 44]
    vmovq          xm2, [srcq + pos0q*2]
    vmovhps        xm2, xm2, [srcq + pos1q*2]
    vmovq          xm4, [srcq + pos2q*2]
    vmovhps        xm4, xm4, [srcq + pos3q*2]
    vinserti128     m2, m2, xm4, 1

    movsxd       pos0q, dword [fltposq + 48]
    movsxd       pos1q, dword [fltposq + 52]
    movsxd       pos2q, dword [fltposq + 56]
    movsxd       pos3q, dword [fltposq + 60]
    vmovq          xm3, [srcq + pos0q*2]
    vmovhps        xm3, xm3, [srcq + pos1q*2]
    vmovq          xm5, [srcq + pos2q*2]
    vmovhps        xm5, xm5, [srcq + pos3q*2]
    vinserti128     m3, m3, xm5, 1

    vpmaddwd        m2, m2, [filterq + 64]
    vpmaddwd        m3, m3, [filterq + 96]
    vphaddd         m2, m2, m3

    vpsrad          m0, m0, %2
    vpsrad          m2, m2, %2
    vpackssdw       m0, m0, m2
    vpermd          m0, m7, m0
    vmovdqu     [dstq], m0

    add        filterq, 128
    add        fltposq, 64
    add           dstq, 32
    sub             wq, 16
    cmp             wq, 16
    jge .loop16

.tail4:
    test            wq, wq
    jle .end
.tail4_loop:
    movsxd       pos0q, dword [fltposq +  0]
    movsxd       pos1q, dword [fltposq +  4]
    movsxd       pos2q, dword [fltposq +  8]
    movsxd       pos3q, dword [fltposq + 12]
    vmovq          xm0, [srcq + pos0q*2]
    vmovhps        xm0, xm0, [srcq + pos1q*2]
    vmovq          xm1, [srcq + pos2q*2]
    vmovhps        xm1, xm1, [srcq + pos3q*2]
    vpmaddwd       xm0, xm0, [filterq +  0]
    vpmaddwd       xm1, xm1, [filterq + 16]
    vphaddd        xm0, xm0, xm1
    vpsrad         xm0, xm0, %2
    vpackssdw      xm0, xm0, xm0
    vmovq       [dstq], xm0
    add        filterq, 32
    add        fltposq, 16
    add           dstq, 8
    sub             wq, 4
    jg .tail4_loop
.end:
    RET
%endmacro

%macro HSCALE_HIGH_8 2 ; %1 = srcBpc (10 or 12), %2 = shift (9 or 11)
cglobal hscale%1to15_8, 6, 9, 8, pos0, dst, w, src, filter, fltpos, pos1, pos2, pos3
    movsxd          wq, wd
    test            wq, wq
    jle .end
    vmovdqa         m7, [swizzle]
    cmp             wq, 8
    jl .tail4

.loop8:
    movsxd       pos0q, dword [fltposq +  0]
    movsxd       pos1q, dword [fltposq +  4]
    movsxd       pos2q, dword [fltposq +  8]
    movsxd       pos3q, dword [fltposq + 12]
    vmovdqu        xm0, [srcq + pos0q*2]
    vinserti128     m0, m0, [srcq + pos1q*2], 1
    vmovdqu        xm1, [srcq + pos2q*2]
    vinserti128     m1, m1, [srcq + pos3q*2], 1

    movsxd       pos0q, dword [fltposq + 16]
    movsxd       pos1q, dword [fltposq + 20]
    movsxd       pos2q, dword [fltposq + 24]
    movsxd       pos3q, dword [fltposq + 28]
    vmovdqu        xm2, [srcq + pos0q*2]
    vinserti128     m2, m2, [srcq + pos1q*2], 1
    vmovdqu        xm3, [srcq + pos2q*2]
    vinserti128     m3, m3, [srcq + pos3q*2], 1

    vpmaddwd        m0, m0, [filterq +  0]
    vpmaddwd        m1, m1, [filterq + 32]
    vpmaddwd        m2, m2, [filterq + 64]
    vpmaddwd        m3, m3, [filterq + 96]
    vphaddd         m0, m0, m1
    vphaddd         m2, m2, m3
    vphaddd         m0, m0, m2
    vpsrad          m0, m0, %2
    vpermd          m0, m7, m0
    vpackssdw       m0, m0, m0
    vpermq          m0, m0, 0xD8
    vmovdqu     [dstq], xm0

    add        filterq, 128
    add        fltposq, 32
    add           dstq, 16
    sub             wq, 8
    cmp             wq, 8
    jge .loop8

.tail4:
    test            wq, wq
    jle .end
.tail4_loop:
    movsxd       pos0q, dword [fltposq +  0]
    movsxd       pos1q, dword [fltposq +  4]
    movsxd       pos2q, dword [fltposq +  8]
    movsxd       pos3q, dword [fltposq + 12]
    vmovdqu        xm0, [srcq + pos0q*2]
    vmovdqu        xm1, [srcq + pos1q*2]
    vmovdqu        xm2, [srcq + pos2q*2]
    vmovdqu        xm3, [srcq + pos3q*2]
    vpmaddwd       xm0, xm0, [filterq +  0]
    vpmaddwd       xm1, xm1, [filterq + 16]
    vpmaddwd       xm2, xm2, [filterq + 32]
    vpmaddwd       xm3, xm3, [filterq + 48]
    vphaddd        xm0, xm0, xm1
    vphaddd        xm2, xm2, xm3
    vphaddd        xm0, xm0, xm2
    vpsrad         xm0, xm0, %2
    vpackssdw      xm0, xm0, xm0
    vmovq       [dstq], xm0
    add        filterq, 64
    add        fltposq, 16
    add           dstq, 8
    sub             wq, 4
    jg .tail4_loop
.end:
    RET
%endmacro

HSCALE_HIGH_4 10, 9
HSCALE_HIGH_4 12, 11
HSCALE_HIGH_8 10, 9
HSCALE_HIGH_8 12, 11

;-----------------------------------------------------------------------------
; Specialized 2:1 bilinear 10-bit horizontal downscaler (AVX2 streaming).
; Dispatched only after init verifies filterPos[x] == 2*x - 1 and
; filter[4*x..4*x+3] == {2048, 6144, 6144, 2048} for all interior x in [1, w-2].
; Exact identity: (a*2048 + b*6144 + c*6144 + d*2048) >> 9 == 4*a + 12*b + 12*c + 4*d.
; Border pixels x=0 and trailing pixels [cnt..w-1] use exact filter/filterPos.
;-----------------------------------------------------------------------------
cglobal hscale10to15_4_half, 6, 9, 6, pos0, dst, w, src, filter, fltpos, cnt, end, tmp
    movsxd          wq, wd
    test            wq, wq
    jle .end

    ; Border pixel x = 0 (exact via filterPos[0] & filter[0..3])
    movsxd       pos0q, dword [fltposq]
    vmovq          xm0, [srcq + pos0q*2]
    vmovq          xm1, [filterq]
    vpmaddwd       xm0, xm0, xm1
    vphaddd        xm0, xm0, xm0
    vpsrad         xm0, xm0, 9
    vpackssdw      xm0, xm0, xm0
    vpextrw     [dstq], xm0, 0

    mov           cntq, 1
    lea           endq, [wq - 17]
    cmp           cntq, endq
    jg .tail

    vmovdqa         m4, [pw_4_12]
    vmovdqa         m5, [pw_12_4]
    lea           tmpq, [srcq + 2]       ; &src[2*1 - 1] = &src[1]

.loop16:
    vmovdqu         m0, [tmpq]
    vmovdqu         m1, [tmpq + 4]
    vpmaddwd        m0, m0, m4
    vpmaddwd        m1, m1, m5
    vpaddd          m0, m0, m1

    vmovdqu         m2, [tmpq + 32]
    vmovdqu         m3, [tmpq + 36]
    vpmaddwd        m2, m2, m4
    vpmaddwd        m3, m3, m5
    vpaddd          m2, m2, m3

    vpackssdw       m0, m0, m2
    vpermq          m0, m0, 0xD8
    vmovdqu [dstq + cntq*2], m0

    add           tmpq, 64
    add           cntq, 16
    cmp           cntq, endq
    jle .loop16

.tail:
    cmp           cntq, wq
    jge .end
.tail_loop:
    movsxd       pos0q, dword [fltposq + cntq*4]
    vmovq          xm0, [srcq + pos0q*2]
    vmovq          xm1, [filterq + cntq*8]
    vpmaddwd       xm0, xm0, xm1
    vphaddd        xm0, xm0, xm0
    vpsrad         xm0, xm0, 9
    vpackssdw      xm0, xm0, xm0
    vpextrw [dstq + cntq*2], xm0, 0
    inc           cntq
    cmp           cntq, wq
    jl .tail_loop
.end:
    RET
%endif
%endif
