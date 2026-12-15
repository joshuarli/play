NAME = avformat
DESC = FFmpeg container format library

HEADERS = avformat.h                                                    \
          avio.h                                                        \
          version.h                                                     \
          version_major.h                                               \

OBJS = allformats.o         \
       av1.o                \
       avlanguage.o         \
       avformat.o           \
       avio.o               \
       aviobuf.o            \
       codecstring.o        \
       demux.o              \
       demux_utils.o        \
       dump.o               \
       format.o             \
       id3v1.o              \
       id3v2.o              \
       isom_tags.o          \
       lcevc.o              \
       metadata.o           \
       mux.o                \
       mux_utils.o          \
       nal.o                \
       options.o            \
       os_support.o         \
       packet_list.o        \
       protocols.o          \
       riff.o               \
       seek.o               \
       url.o                \
       urldecode.o          \
       utils.o              \
       version.o            \
       vpcc.o               \

OBJS-$(HAVE_LIBC_MSVCRT)                 += file_open.o

# subsystems
OBJS-$(CONFIG_CBS_APV_LAVF)              += cbs_apv.o cbs.o
OBJS-$(CONFIG_CBS_AV1_LAVF)              += cbs_av1.o cbs.o
OBJS-$(CONFIG_ISO_MEDIA)                 += isom.o
OBJS-$(CONFIG_ISO_WRITER)                += avc.o hevc.o vvc.o
OBJS-$(CONFIG_IAMFDEC)                   += iamf_reader.o iamf_parse.o iamf.o
OBJS-$(CONFIG_IAMFENC)                   += iamf_writer.o iamf.o
OBJS-$(CONFIG_RIFFDEC)                   += riffdec.o
OBJS-$(CONFIG_RIFFENC)                   += riffenc.o
OBJS-$(CONFIG_RTPENC_CHAIN)              += rtpenc_chain.o rtp.o
OBJS-$(CONFIG_SRTP)                      += srtp.o

# muxers/demuxers
OBJS-$(CONFIG_AVI_DEMUXER)               += avidec.o
OBJS-$(CONFIG_FLAC_DEMUXER)              += flacdec.o rawdec.o \
                                            flac_picture.o   \
                                            oggparsevorbis.o \
                                            replaygain.o     \
                                            vorbiscomment.o
OBJS-$(CONFIG_MATROSKA_DEMUXER)          += matroskadec.o matroska.o  \
                                            flac_picture.o rmsipr.o \
                                            oggparsevorbis.o vorbiscomment.o \
                                            qtpalette.o replaygain.o dovi_isom.o
OBJS-$(CONFIG_MOV_DEMUXER)               += mov.o mov_chan.o mov_esds.o \
                                            qtpalette.o replaygain.o dovi_isom.o \
                                            dvdclut.o
OBJS-$(CONFIG_MP3_DEMUXER)               += mp3dec.o replaygain.o
OBJS-$(CONFIG_OGG_DEMUXER)               += oggdec.o         \
                                            oggparseflac.o   \
                                            oggparseogm.o    \
                                            oggparseopus.o   \
                                            oggparseskeleton.o \
                                            oggparsespeex.o  \
                                            oggparsetheora.o \
                                            oggparsevorbis.o \
                                            oggparsevp8.o    \
                                            replaygain.o     \
                                            vorbiscomment.o  \
                                            flac_picture.o
OBJS-$(CONFIG_WAV_DEMUXER)               += wavdec.o pcm.o

# external library muxers/demuxers

# protocols I/O
OBJS-$(CONFIG_FILE_PROTOCOL)             += file.o
OBJS-$(CONFIG_FD_PROTOCOL)               += file.o
OBJS-$(CONFIG_PIPE_PROTOCOL)             += file.o

# external library protocols

# Objects duplicated from other libraries for shared builds
SHLIBOBJS                                += log2_tab.o to_upper4.o \
                                            h2645_parse.o lcevctab.o
SHLIBOBJS-$(CONFIG_ISO_MEDIA)            += mpegaudiotabs.o
SHLIBOBJS-$(CONFIG_ISO_WRITER)           += golomb_tab.o
SHLIBOBJS-$(CONFIG_FLV_MUXER)            += mpeg4audio_sample_rates.o
SHLIBOBJS-$(CONFIG_HLS_DEMUXER)          += ac3_channel_layout_tab.o
SHLIBOBJS-$(CONFIG_IMAGE_JPEGXL_PIPE_DEMUXER)    += jpegxl_parse.o
SHLIBOBJS-$(CONFIG_JNI)                  += ffjni.o
SHLIBOBJS-$(CONFIG_JPEGXL_ANIM_DEMUXER)  += jpegxl_parse.o
SHLIBOBJS-$(CONFIG_MATROSKA_DEMUXER)     += mpeg4audio_sample_rates.o
SHLIBOBJS-$(CONFIG_MATROSKA_MUXER)       += opus_frame_duration_tab.o
SHLIBOBJS-$(CONFIG_MOV_DEMUXER)          += ac3_channel_layout_tab.o
SHLIBOBJS-$(CONFIG_MOV_MUXER)            += mpegaudiotabs.o
SHLIBOBJS-$(CONFIG_MP3_MUXER)            += mpegaudiotabs.o
SHLIBOBJS-$(CONFIG_MXF_MUXER)            += golomb_tab.o \
                                            rangecoder_dec.o
SHLIBOBJS-$(CONFIG_NUT_MUXER)            += mpegaudiotabs.o
SHLIBOBJS-$(CONFIG_RTPDEC)               += jpegtables.o
SHLIBOBJS-$(CONFIG_RTP_MUXER)            += golomb_tab.o jpegtables.o \
                                            mpeg4audio_sample_rates.o
SHLIBOBJS-$(CONFIG_SPDIF_MUXER)          += dca_sample_rate_tab.o
SHLIBOBJS-$(CONFIG_WEBM_MUXER)           += opus_frame_duration_tab.o

# libavdevice dependencies

# Windows resource file
SHLIBOBJS-$(HAVE_GNU_WINDRES)            += avformatres.o

SKIPHEADERS-$(CONFIG_IMF_DEMUXER)        += imf.h
SKIPHEADERS-$(CONFIG_FFRTMPCRYPT_PROTOCOL) += rtmpdh.h

TESTPROGS = id3v2                                                       \
            mkdir                                                       \
            rename                                                      \
            seek                                                        \
            url                                                         \
            seek_utils
TESTPROGS-$(CONFIG_RTPDEC)               += rtpdec
#           async                                                       \

FIFO-MUXER-TESTPROGS-$(CONFIG_NETWORK)   += fifo_muxer
TESTPROGS-$(CONFIG_FIFO_MUXER)           += $(FIFO-MUXER-TESTPROGS-yes)
TESTPROGS-$(CONFIG_FFRTMPCRYPT_PROTOCOL) += rtmpdh
TESTPROGS-$(CONFIG_HLS_DEMUXER)          += hls
TESTPROGS-$(CONFIG_HTTP_PROTOCOL)        += http httpcookie
TESTPROGS-$(CONFIG_NETWORK)              += noproxy
TESTPROGS-$(CONFIG_SRTP)                 += srtp
TESTPROGS-$(CONFIG_IMF_DEMUXER)          += imf
TESTPROGS-$(CONFIG_MP3_MUXER)            += id3v2enc id3v2chap
TESTPROGS-$(CONFIG_AU_MUXER)             += auenc
TESTPROGS-$(CONFIG_OGG_MUXER)            += ogg_pages

TOOLS     = aviocat                                                     \
            ismindex                                                    \
            pktdumper                                                   \
            probetest                                                   \
            seek_print                                                  \
            sidxindex                                                   \
            venc_data_dump
