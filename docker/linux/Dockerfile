FROM ghcr.io/joshuarli/musl-toolchain@sha256:701a7cf586e604f6aa45f157f1c4686659dff39124ccba0b5de92f9dbc9f648a AS rust
FROM oci.17166969.xyz/fleet/alpine@sha256:2d75a80170d9754876d0afe00242df944d95f78d69098c39b1651fcb5aa789c4 AS base

FROM base AS graphics-headers
WORKDIR /sdk
RUN apk update && apk fetch glib-dev harfbuzz-dev libva-dev && apk extract ./*.apk

FROM base AS build-tools
ADD --checksum=sha256:720a05ea4b6dbac75d19bb8fd9540e5083a429f0023aeb2bb08f19f97a1eb8dd https://mirror.17166969.xyz/current/alpine/keys/stuff-078fd572.rsa.pub /etc/apk/keys/stuff-078fd572.rsa.pub
COPY --from=oci.17166969.xyz/owned-tools@sha256:eec462469e1c37ed397ef3aab7a8e4fbcff940729e31b948ff7efdcc89118ba2 /opt/laputa /opt/laputa
ENV PATH=/opt/laputa/cpython/bin:$PATH:/opt/laputa/bin

RUN apk add --no-cache --repository=https://mirror.17166969.xyz/current/alpine/v3.24/main --repository=https://mirror.17166969.xyz/current/alpine/v3.24/community \
        bash=5.3.9-r1 build-base=0.5-r4 pkgconf=2.5.1-r0 nasm=3.01-r0 \
        linux-headers=7.0.0-r1 curl=8.23.0-r0 xz=5.8.4-r0 bzip2 tar=1.35-r5 perl=5.42.3-r0 patchelf file=5.47-r2 \
        util-linux coreutils=9.11-r0 findutils diffutils time \
        wayland-dev wayland-protocols \
        vulkan-loader-dev vulkan-headers \
        mesa-vulkan-swrast weston weston-backend-headless weston-clients weston-shell-desktop font-dejavu fontconfig \
        libva libdrm-dev mesa-va-gallium libva-utils \
        harfbuzz freetype-dev graphite2-dev pcre2-dev \
        font-noto font-noto-arabic font-noto-hebrew font-noto-devanagari font-noto-thai \
        font-noto-cjk font-noto-emoji

COPY --from=graphics-headers /sdk/usr/lib/pkgconfig/glib-2.0.pc /sdk/usr/lib/pkgconfig/harfbuzz.pc /sdk/usr/lib/pkgconfig/libva.pc /usr/lib/pkgconfig/
COPY --from=graphics-headers /sdk/usr/include/harfbuzz /usr/include/harfbuzz
COPY --from=graphics-headers /sdk/usr/include/va /usr/include/va
RUN ln -s libharfbuzz.so.0 /usr/lib/libharfbuzz.so && ln -s libva.so.2 /usr/lib/libva.so

FROM build-tools AS tools-arm64
RUN apk add --no-cache --repository=https://mirror.17166969.xyz/current/alpine/v3.24/main --repository=https://mirror.17166969.xyz/current/alpine/v3.24/community cmake=4.2.3-r0 ffmpeg=8.1.4-r0

FROM build-tools AS tools-amd64
RUN archive=ffmpeg-fixtures-9.0.2-x86_64-unknown-linux-musl.tar.xz \
 && curl -fsSL --retry 3 "https://github.com/laputa-systems/ffmpeg-build/releases/download/release-ac29c7720327f7dee4ed4677ce8421673fcc3563/$archive" -o "/tmp/$archive" \
 && echo "87e2bab4b54d2454ff34b9ac501cb2a4b53a2c7744538b46b114322db2f273d9  /tmp/$archive" | sha256sum -c - \
 && mkdir -p /opt/ffmpeg-fixtures \
 && tar -xJf "/tmp/$archive" -C /opt/ffmpeg-fixtures --strip-components=1 \
 && rm "/tmp/$archive"

FROM tools-${TARGETARCH}
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/ffmpeg-fixtures/bin:/opt/cargo/bin:$PATH
COPY --from=rust /root/.rustup /opt/rustup
COPY --from=rust /root/.cargo/bin /opt/cargo/bin

COPY rust-toolchain.toml /tmp/rust-toolchain.toml
RUN channel="$(sed -n 's/^channel *= *"\(.*\)"/\1/p' /tmp/rust-toolchain.toml)" \
 && test "$(rustup default | cut -d' ' -f1)" = "$channel-$(rustc --print host-tuple)" \
 && rustup component list --installed | rg -x rust-src \
 && rm /tmp/rust-toolchain.toml

WORKDIR /work
